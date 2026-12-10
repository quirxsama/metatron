# Routing preset compiler and Model Intelligence Router

Status: proposed design (P4D), with a P4–P6 kickoff update against Community 4.1.0.
The [kickoff update](#15-p4p6-kickoff-against-community-410) supersedes the
original checkpoint-version proposal. Design approval and implementation are pending.

Reviewed inputs: `ARCHITECTURE.md`, `FEATURE_MATRIX.md`, `THREAT_MODEL.md`, `ROADMAP.md`,
`CURRENT_STATE.md`, `metatron-core` plan/lifecycle/runtime/store sources, plan v2 schema.
Implementation is gated on P1R and on the approval items in §14.

The design is additive. The plan v2 wire schema, role/codename mapping, lifecycle task
states, checkpoint store semantics and host adapter trust model remain intact.

---

## 1. Requirements and non-goals

### 1.1 Requirements

1. Community compiles a manual routing preset before orchestration into a deterministic
   execution policy. Role and task class map to primary, fallback and escalation model
   refs under explicit capability and spending constraints.
2. Routine routing performs no LLM call. Selection at dispatch is a bounded table lookup.
   Recompilation is event-driven and only happens when a material input changes.
3. Pro adds discovery and a Model Intelligence Router: a provenance-marked capability
   registry, observed performance, an approved pool, `Locked` / `Preferred` / `Adaptive`
   policy, budget accounting and a conductor-change approval gate.
4. Unknown model capabilities are never invented. Missing data stays unknown; it is not
   `false`, not zero, and not filled from a model name or family.
5. Actual, estimated and unknown usage/cost remain distinct. Approved ceilings are frozen.
6. Routing cannot relax scopes, approvals, permissions, verification, reviewer independence
   or edition boundaries. A routing failure may only stop or narrow work.
7. Existing runs without a routing policy behave exactly as today. Routing events are
   additive; no lifecycle rewrite.
8. Community builds and runs without Pro code or private dependencies. Pro consumes a
   pinned public core revision.

### 1.2 Non-goals

- No LLM-based task classification, routing decision, model ranking or evaluation at
  dispatch. Adaptive scoring is deterministic arithmetic over recorded metrics.
- No per-task provider probe or network call from the scheduler. Discovery belongs to the
  adapter/Pro MIR at explicit, event-driven boundaries.
- No model fields in plan v2 tasks. Task class and complexity are derived; overrides live
  in the routing preset, not in the plan.
- No automatic model download, provider sign-in, credential handling or pricing scrape.
- No mid-attempt model switch. An attempt settles before a different route can be selected.
- No mid-run budget increase, no mid-run removal of routing back to host defaults, no
  unapproved model. Raising a ceiling or dropping routing requires a new run.
- No model-level "independence" claim when the family or author model is unknown. The
  existing actor/identity separation remains the mandatory baseline.
- No cross-project sharing of observed performance by default.
- No Pro source, URL or optional dependency in the Community graph.
- No public MCP/worker authority over routes, models, overrides, budgets or approvals.

---

## 2. Terms and deterministic classification

| Term | Meaning |
|---|---|
| Model ref | Opaque `{provider, model}` host identifiers. Never parsed for capability. |
| Preset | Operator-authored Community configuration. Strict JSON, compiled once per material change. |
| Execution policy | Immutable compiled artifact with per-task decisions, constraints and provenance digests. |
| Decision | A task's primary/fallback/escalation chain, independence rule and optional estimate. |
| Selection | Pure lookup of the active policy for one attempt. No I/O, no LLM, no scoring. |
| Activation | Durable event that makes a policy digest authoritative for future reservations. |
| Routing halt | Run-level dispatch freeze. In-flight attempts continue; new reservations are refused. |
| Snapshot | Host-reported capability/availability observation with a content digest and time. |
| Registry | Pro capability history: host observations, operator declarations, observed outcomes. |

### 2.1 Model ref validation

- `provider` and `model`: 1–128 UTF-8 bytes each, nonblank, no ASCII control characters,
  no leading/trailing whitespace. Bytewise, case-sensitive comparison. No alias resolution
  is invented; canonicalization is a host-probe question (§13).
- IDs are display data, never instructions. Output rendering must escape them.
- Policy/preset/registry IDs: 1–64 ASCII bytes, `[A-Za-z0-9._-]`.
- Digests: lowercase SHA-256, 64 hex characters.

### 2.2 Task class (classifier v1)

Closed vocabulary; currently a pure projection of the plan role. No free-form labels.

| Role | Task class |
|---|---|
| `SCOUT` | `research` |
| `VISIONARY` | `design` |
| `ARCHITECT` | `architecture` |
| `FORGE` | `implementation` |
| `ORACLE` | `rendered_review` |
| `SENTINEL` | `technical_review` |

A future plan version may add an explicit class. Until then, a preset route that names both
role and class must name the matching pair or compilation is refused.

### 2.3 Complexity tier (classifier v1)

Deterministic, no model call. Fixed inputs from the validated plan:

```text
score = 0
risk:    medium +1, high +3, critical +5, low +0
writes:  > 2 +1, > 8 +2 (maximum 2, not 3)
reads:   > 6 +1
deps:    > 4 +1
checks:  > 4 +1

tier = score <= 1 ? low : score <= 4 ? moderate : high
```

Decision records store the tier and applicable basis codes in this order:
`risk_medium` / `risk_high` / `risk_critical`, `writes_gt_2` / `writes_gt_8`,
`reads_gt_6`, `deps_gt_4`, `checks_gt_4`. Absent or low risk contributes no code.
Use only `writes_gt_8` when both write thresholds match. The classifier version
is part of the policy digest. These thresholds are policy heuristics, not model facts.

---

## 3. Community: deterministic preset compiler

### 3.1 Preset schema v1

Exact shape:

```json
{
  "preset_version": 1,
  "preset_id": "community-default",
  "description": "optional operator note",
  "selection_mode": "preferred",
  "unknown_capability_policy": "require_known",
  "freshness": {
    "capability_ttl_s": 86400,
    "availability_ttl_s": 300
  },
  "models": [
    {
      "id": "m-standard",
      "provider": "opencode",
      "model": "host-model-id",
      "cost_tier": "standard",
      "family": { "value": "family-a", "source": "operator_declared" }
    },
    {
      "id": "m-economy",
      "provider": "opencode",
      "model": "host-economy-id",
      "cost_tier": "economy",
      "family": null
    },
    {
      "id": "m-premium",
      "provider": "opencode",
      "model": "host-premium-id",
      "cost_tier": "premium",
      "family": { "value": "family-b", "source": "operator_declared" }
    }
  ],
  "routes": [
    {
      "route_id": "forge-default",
      "role": "FORGE",
      "class": "implementation",
      "complexity": ["low", "moderate", "high"],
      "primary": "m-standard",
      "fallbacks": ["m-economy"],
      "escalation": "m-premium",
      "requires": ["tool_calling", "structured_output"],
      "min_context_tokens": 128000,
      "min_max_output_tokens": 8192,
      "independence": "identity_only"
    }
  ],
  "fallback": {
    "on_route_failure": "next_fallback",
    "on_attempt_failure": "retry_same",
    "max_fallbacks": 2,
    "max_escalations": 1
  },
  "spend": {
    "max_dispatches": 12,
    "max_cost_tier": "premium"
  },
  "conductor": null,
  "overrides": [
    {
      "scope": "task",
      "target": "T3",
      "pin_primary": "m-premium",
      "disable": [],
      "reason": "operator accepted higher reasoning cost for this interface task",
      "actor": "operator:cli"
    }
  ]
}
```

Constraints:

| Field | Rule |
|---|---|
| `preset_version` | Exactly `1`; other values refused (`routing.preset.unsupported_version`). |
| `description` | Optional operator note, ≤ 512 bytes; display only, never scored. |
| `freshness` | Optional; `capability_ttl_s` default 86400, `availability_ttl_s` default 300; positive integers. Used only to derive policy `valid_until_unix_s`. |
| `selection_mode` | `locked` or `preferred` in Community. `adaptive` is refused in Community (`routing.policy.incompatible_edition`). |
| `unknown_capability_policy` | `require_known` (default, conservative) or `allow_unknown`. |
| `models` | 0–128 entries; unique `id`; `id` resolves to one provider/model pair; `cost_tier` is `economy`, `standard`, or `premium`; `family` is operator-declared only. |
| `routes` | 0–64 entries; unique `route_id`; at least one of `role`/`class`; both must be consistent; `complexity` absent = any, otherwise 1–3 unique tiers; 0–3 fallbacks; chain refs resolve to distinct models; escalation optional. |
| `requires` | Closed vocabulary v1: `tool_calling`, `structured_output`, `streaming`, `vision_input`. Unknown keys refused (`routing.preset.invalid`). |
| numeric minimums | `min_context_tokens`, `min_max_output_tokens`: positive integers or absent. |
| `independence` | `identity_only` default; `distinct_model`/`distinct_family` allowed only when every relevant community model has a declared family for `distinct_family`. |
| `fallback` | `on_route_failure` is `next_fallback` or `halt`; `on_attempt_failure` is `retry_same`, `escalate_once`, or `halt`; caps: `max_fallbacks` ≤ 3, `max_escalations` ≤ 1. |
| `spend.max_dispatches` | 1..min(plan ceiling, mode ceiling) or null; may only lower the effective dispatch budget. |
| `spend.max_cost_tier` | Optional categorical ceiling; every chain entry must be at or below it. |
| `conductor` | Model id or null. Null means “no conductor claim”; host default is reported, not controlled. |
| `overrides` | 0–64; see §3.7. |
| size | Preset file ≤ 256 KiB; strict parse, unknown fields refused. |

The preset is archived in the run directory with its digest. It is configuration data, not a
source of truth about model capabilities.

### 3.2 Capability requirements

Requirements are positive minimums. A model satisfies a requirement only when the host
snapshot reports it.

- `requires` booleans: snapshot `true` = satisfied; `false` = known unsatisfied;
  absent = unknown.
- Numeric minimums: snapshot value ≥ minimum = satisfied; smaller = unsatisfied;
  absent = unknown.
- No requirement means no capability claim is needed. This is the only case that compiles
  without a host snapshot.
- Capability vocabulary v2 additions require a new `snapshot_version` and a documented
  adapter probe. Metatron never adds a key because a model name suggests it.

### 3.3 Compile step

Inputs: validated plan, preset, optional host snapshot, edition. Output: one canonical
execution policy or a refusal report; never a partial artifact.

1. Parse preset strictly; enforce size, version, uniqueness, refs and vocabulary.
2. Parse and validate the plan with the existing `ValidatedPlan`; derive class and
   complexity per task.
3. Validate the snapshot version and digest if present. Community never discovers. A
   host-feature-only snapshot (empty provider list, `explicit_model_selection=true`) is
   sufficient for a preset with no capability requirements only under `allow_unknown`, or
   when the snapshot declares `catalog_complete=true` and lists the selected models as
   available; otherwise the default `require_known` refuses an unknown availability. A full
   snapshot is required to evaluate requirements.
4. Resolve one route per task with precedence:
   task override → class override → role override → route(class + complexity) →
   route(role + complexity) → route(class) → route(role).
   Duplicate routes at the same precedence or no match refuse compilation.
5. Apply overrides (§3.7). Detect conflicts and forbidden expansion.
6. Evaluate each chain entry against the snapshot:
   - known unsatisfied: remove the entry; if it was the primary or a required escalation,
     refuse (`routing.capability.unsatisfied`);
   - unknown with `require_known`: remove the entry; primary/escalation refusal as above;
   - unknown with `allow_unknown`: keep, mark `unknown_allowed`, record an unknown entry;
   - missing snapshot with any `requires`/minimum: refuse under `require_known`
     (`routing.capability.snapshot_missing`); under `allow_unknown`, mark all unknown;
   - availability/auth: known `unavailable` or `missing` removes the entry exactly like an
     unsatisfied capability. If `catalog_complete=true`, an absent model ref is known
     unavailable; otherwise absence is unknown. Under `require_known`, unknown availability
     removes the entry; under `allow_unknown`, it stays and is recorded.
   If removal leaves no fallback while `on_route_failure=next_fallback` was requested, the
   compiled policy records effective `on_route_failure=halt` plus a diagnostic; the status
   displays it. The behavior is never silently changed without that diagnostic.
7. Validate chain shape for the mode: `locked` = exactly one primary, no fallbacks, no
   escalation, `on_route_failure=halt`; `preferred` may carry an ordered chain.
8. Validate independence: compute dependency-closure author refs from decisions. For
   `distinct_model`, every chain ref of each author task is excluded from this task's chain.
   For `distinct_family`, at least one author family must be known for every excluded
   author; otherwise refuse. If no eligible reviewer model remains, refuse.
9. Validate spend: dispatch cap does not exceed the plan/mode ceiling; cost tiers do not
   exceed the ceiling; chain entries stay in the declared model set.
10. Compute `valid_until_unix_s` as the minimum of `snapshot.observed_at + ttl` for the TTL
    classes used (capability and availability). No snapshot = null. Never read the wall
    clock during compile.
11. Emit canonical decisions in plan order, diagnostics, unknowns, digests and archive refs.
    Refusals return all diagnostics with stable codes.

### 3.4 Execution policy artifact v1

Exact shape (one decision shown):

```json
{
  "policy_version": 1,
  "policy_digest": "sha256-hex",
  "origin": "community_preset",
  "preset_id": "community-default",
  "preset_digest": "sha256-hex",
  "override_digest": null,
  "compiler": { "name": "metatron-core", "version": "4.0.0" },
  "classifier_version": 1,
  "selection_mode": "preferred",
  "plan_digest": "sha256-hex",
  "capability_snapshot_digest": "sha256-hex-or-null",
  "approved_models_digest": "sha256-hex",
  "registry_digest": null,
  "price_book_digest": null,
  "valid_until_unix_s": 1735689600,
  "conductor": null,
  "constraints": {
    "unknown_capability_policy": "require_known",
    "fallback": {
      "on_route_failure": "next_fallback",
      "on_attempt_failure": "retry_same",
      "max_fallbacks": 2,
      "max_escalations": 1
    },
    "spend": {
      "max_dispatches": 12,
      "max_cost_tier": "standard",
      "monetary_ceiling_micros": null,
      "currency": null,
      "max_unknown_cost_attempts": 0
    }
  },
  "decisions": [
    {
      "task": "T1",
      "role": "FORGE",
      "class": "implementation",
      "complexity": { "tier": "moderate", "basis": ["writes_gt_2"] },
      "requirements": {
        "requires": ["tool_calling", "structured_output"],
        "min_context_tokens": 128000,
        "min_max_output_tokens": 8192
      },
      "primary": {
        "ref": { "provider": "opencode", "model": "host-model-id" },
        "capability": "satisfied",
        "cost_tier": "standard",
        "family": { "value": "family-a", "source": "operator_declared" }
      },
      "fallbacks": [
        {
          "ref": { "provider": "opencode", "model": "economy-id" },
          "capability": "satisfied",
          "cost_tier": "economy",
          "family": null
        }
      ],
      "escalation": null,
      "independence": { "mode": "identity_only", "excluded_refs": [] },
      "estimate": null,
      "reason": "route:forge-default",
      "evidence": []
    }
  ],
  "unknowns": [],
  "diagnostics": []
}
```

`unknowns[]` entries are exactly:
`{ "task", "intent": "primary|fallback|escalation", "ref", "requirement", "status":
"unknown_allowed" }`, where `requirement` is a capability key or `availability`/`auth`;
`diagnostics[]` entries are exactly
`{ "code", "severity": "info|warning|refusal", "task": null|string, "message" }` with
bounded strings. Neither array may contain executable instructions or free-form secrets.

Rules:

- `policy_digest` is not part of its own hash. Compute
  `sha256("metatron/routing/v1/policy\0" || canonical_bytes(policy_without_digest))`.
- `preset_id` is the Community preset identifier, or null for a MIR policy.
- `preset_digest` is the digest of the archived preset (null for MIR); it binds route and
  override provenance to the policy. `override_digest` is the digest of the override input
  when overrides are supplied separately (null when absent). `price_book_digest` is non-null
  for Pro estimates and null in Community.
- `plan_digest` is `sha256("metatron/routing/v1/plan\0" || canonical_bytes(plan))`; it must
  equal the run plan at activation.
- `approved_models_digest` covers the preset model set, or the Pro pool digest.
- `valid_until_unix_s` is derived only from input observation times and TTLs. Compile never
  reads a clock. Activation and reservation reject a policy at/past its validity
  (`routing.policy.expired`); a null value means no freshness expiry.
- File size ≤ 1 MiB. Serialization is canonical (see §3.9).
- The policy contains no raw prompt, transcript, credential, price secret or host-specific
  type. Provider/model IDs are opaque strings.

A Pro decision’s `estimate` is either null or:

```json
{
  "input_tokens": 12000,
  "output_tokens": 4000,
  "cost_micros": 960000,
  "currency": "USD",
  "basis": "history_p90",
  "samples": 12,
  "confidence": "medium"
}
```

`basis` = `history_p90|history_median|operator_declared`; `samples` is 0 for an
operator-declared estimate; no field is fabricated. A Community decision always has
`estimate: null`. `requirements` is the closed-vocabulary requirement set copied from the
matched route/class; absent means no capability requirement. It is recorded for audit and is
not re-evaluated at dispatch. A chain entry’s `capability` is `satisfied`,
`unknown_allowed`, or `not_required`.

### 3.5 Selection at dispatch

`ExecutionPolicy::select(task, context)` is pure:

1. Look up the task decision by ID. Missing decision = refusal.
2. Verify the policy digest matches the active activation (runtime, not selection).
3. Determine intent from route history:
   - primary: first attempt, or `retry_same` after an attempt failure;
   - fallback: previous attempt has an attributable route failure
     (`model_unavailable`, `model_rejected`, `served_model_mismatch`) and a fallback remains;
   - escalation: previous attempt ended `Failed` (a verification failure is handled by the
     existing recheck path and does not create an attempt), policy allows `escalate_once`,
     escalation exists and has not been used;
   - `host_error` route failure does not consume a fallback; retry the same intent;
   - if the prior failure is an attributable route failure, a remaining fallback takes
     precedence; escalation is never used for a transport failure;
   - no remaining eligible intent = `routing.route.fallback_exhausted` / halt.
4. Return `{ref, intent, chain_index, policy_digest}`.
5. No I/O, no clock, no scoring, no model call. Complexity/class are already frozen in the
   decision.

Route failure and escalation history are derived from sequenced events, never from a worker
claim. A worker cannot request a model, fallback or escalation.

### 3.6 Recompile triggers

A recompile produces a candidate policy; activation only occurs between reservations.

| ID | Material change | Source | If the candidate cannot be produced |
|---|---|---|---|
| T1 | Host snapshot digest changes (availability, auth, catalog, capability, reported quota) | Adapter event or bounded pre-check at a dispatch boundary | Keep current policy if still valid; otherwise halt |
| T2 | Policy `valid_until` reached | Runtime clock guard at reserve | Halt; re-probe/compile; never use expired data |
| T3 | Operator override set changes | CLI only | Refuse activation |
| T4 | Mode/execution-profile or verification-requirement change | Existing lifecycle mode event; plan checks are immutable | Recompile; policy may lower but not raise frozen caps |
| T5 | Pro registry/pool/price book digest changes | Pro MIR | Keep last accepted policy; halt if unsafe |
| T6 | Adaptive observed-performance threshold reached and candidate ordering changes | Pro MIR after settled outcomes | Keep current policy; no churn |
| T7 | Conductor observed mismatch | Adapter/driver | Halt; approval required, no silent swap |
| T8 | Policy evidence artifact missing/corrupt | Resume validation | Halt |
| T9 | Budget approval tightened | Operator | Recompile/activate if decisions must narrow; freeze immediate |
| T10 | Recovery | Runtime | Revalidate policy/evidence before redispatch |

Idempotence: identical canonical inputs produce byte-identical policy bytes and the same
digest; activation of the already-active digest is a no-op with no new event. Any trigger
without a semantic change does not create an event. `MAX_ROUTING_ACTIVATIONS` = 32 per run;
at the cap, further activations are refused and reported. If the active policy is still
valid, dispatch continues; if it has expired or become unsafe, the run halts.

No polling loop. A “pre-check at a dispatch boundary” is one local digest comparison when a
batch is about to reserve, not a background timer.

### 3.7 Manual overrides

Overrides are compile-time, operator-only, recorded and bounded.

```json
{
  "scope": "task",
  "target": "T3",
  "pin_primary": "m-premium",
  "disable": ["m-economy"],
  "reason": "accepted higher cost for this task",
  "actor": "operator:cli"
}
```

- Precedence: task override > class override > role override. Two overrides at the same
  level for the same target conflict and refuse compilation.
- `pin_primary` must resolve to a model already in the preset/pool, satisfy all
  requirements, cost tier and independence. It cannot introduce a new model. To add a model,
  edit the preset/pool and recompile.
- `disable` removes refs from every chain for that scope. Disabling the last eligible
  primary/fallback for a task refuses compilation.
- An override cannot relax requirements, verification, reviewer independence, scopes,
  approvals or spend caps; cannot raise `max_dispatches`; cannot target an unknown task;
  cannot apply to an in-flight attempt.
- Changing the conductor is not an override. It uses the conductor approval gate (§4.5).
- Identical override sets produce the same policy digest and no activation.
- Overrides are reflected in `decisions[].reason` and archived with the preset/override
  input artifact; history never changes retroactively. The policy does not carry a separate
  override list.

There is no mid-run “use host default” override. Removing routing requires a new run; this
prevents a silent downgrade after an unresolved routing failure.

Pro uses the same compile-time override rules. An override may name only pool models, cannot
change the mode, budget or conductor, and is recorded as part of the MIR proposal before
core validation. Adaptive mode never interprets an override as permission to skip a hard
filter.

### 3.8 Determinism and canonicalization

- Canonical JSON v1: UTF-8, compact separators, integers only, no floating point, no
  timestamps outside explicit inputs, no locale. Objects are key-sorted bytewise, so
  canonical bytes never depend on struct declaration order; a field order that carries
  meaning belongs in an array, not in an object. Arrays keep semantic order (§3.8 below).
- Arrays: plan order for decisions; declared order for chains and models; sorted order for
  unknown/diagnostic lists where order has no semantic meaning.
- No wall clock in compile. `valid_until` is a function of observation times and TTLs.
- Digests use domain separation and the exact canonical bytes: for artifact domain `<d>`,
  the preimage is `b"metatron/routing/v1/" + d + b"\0"` followed by the canonical bytes,
  digested with SHA-256 and rendered as lowercase hex. Domains are the closed set
  `preset`, `plan`, `snapshot`, `registry`, `pool`, `price_book`, `override`, `policy`,
  `approved_models`. The prefix is part of the on-disk contract and is versioned,
  never tuned: changing it changes every stored digest. Preset, snapshot, registry, pool and
  price-book digests use the same construction with their own domain; arrays with no
  semantic order are sorted.
- Same preset + plan + snapshot + options compile to identical bytes on every platform and
  every invocation; selection is a lookup and is identical for the same policy + history.
- All IDs compare bytewise; no Unicode normalization is applied.
- All integer arithmetic (cost micros, token counts, TTL addition, digest sizes) is checked;
  overflow or underflow is a typed refusal, never a saturating value.

### 3.9 CLI surface (minimal)

The exact CLI shape belongs to P3B; the core contract is:

```text
metatron routing compile --preset <file> --plan <file> [--snapshot <file>]
                         [--overrides <file>] [--out <file>] [--check]
metatron routing preview --policy <file> --plan <file>
metatron routing status --run-dir <dir>
```

Exit codes: `0` success/no-op; `2` invalid preset/plan; `3` capability/spend refusal;
`4` host probe unavailable; `5` unsupported edition/version. Errors are structured JSON on
stderr with stable codes. Compile makes no network/model call.

---

## 4. Pro: Model Intelligence Router

MIR does discovery, registry management, scoring, pool/budget planning and policy proposal.
It does not bypass the core compiler or runtime. Its output is a policy artifact of the
same schema, validated by core and marked `origin: "mir"`.

### 4.1 Discovery

- Discovery is performed by the OpenCode adapter; MIR never contacts a provider and never
  receives credentials. The adapter returns a `HostCapabilitySnapshot` (§5.1), with only
  observed data.
- Triggers: run start, explicit operator refresh, adapter availability/auth event, policy
  expiry at a dispatch boundary, recovery. No polling.
- Failed/stale discovery leaves registry entries stale or unknown. Adaptive selection
  refuses to use them under `require_known`; a manual Community preset may remain the
  fallback only if it is separately configured and activated.
- Discovery results are stored with provenance and observation time. `generated_at` is
  envelope metadata and is excluded from the registry content digest.

### 4.2 Capability registry schema v1

One entry per model; per-field provenance. Absent value = unknown. `false` is a real
host-reported statement only when present.

```json
{
  "registry_version": 1,
  "host": { "adapter": "opencode", "host_version": "2.5.0", "probe_contract": "metatron-host-probe/1" },
  "entries": [
    {
      "ref": { "provider": "opencode", "model": "host-model-id" },
      "catalog": {
        "format_version": 1,
        "values": {
          "context_tokens": 200000,
          "max_output_tokens": 8192,
          "tool_calling": true,
          "structured_output": true,
          "streaming": true,
          "vision_input": false
        },
        "provenance": {
          "context_tokens": { "source": "host_probe", "observed_at_unix_s": 1735600000, "confidence": "high" },
          "max_output_tokens": { "source": "host_probe", "observed_at_unix_s": 1735600000, "confidence": "high" },
          "tool_calling": { "source": "host_probe", "observed_at_unix_s": 1735600000, "confidence": "high" },
          "structured_output": { "source": "host_probe", "observed_at_unix_s": 1735600000, "confidence": "high" },
          "streaming": { "source": "host_probe", "observed_at_unix_s": 1735600000, "confidence": "high" },
          "vision_input": { "source": "host_probe", "observed_at_unix_s": 1735600000, "confidence": "high" }
        },
        "unknown_fields": []
      },
      "family": {
        "value": "family-a",
        "source": "operator_declared",
        "confidence": "medium"
      },
      "availability": {
        "state": "available",
        "source": "host_probe",
        "observed_at_unix_s": 1735600000,
        "confidence": "high"
      },
      "pricing": {
        "currency": "USD",
        "input_micros_per_million": 3000000,
        "output_micros_per_million": 15000000,
        "source": "operator_declared",
        "observed_at_unix_s": 1735500000,
        "confidence": "medium"
      },
      "operator_notes": {
        "strengths": ["operator-declared strength"],
        "weaknesses": ["operator-declared weakness"],
        "source": "operator_declared",
        "recorded_at_unix_s": 1735500000,
        "confidence": "low"
      },
      "performance": [
        {
          "class": "implementation",
          "verified_samples": 18,
          "failed_samples": 3,
          "retried_samples": 2,
          "max_samples": 50,
          "last_observed_at_unix_s": 1735600000,
          "latency_ms": { "p50": 42000, "p90": 91000 },
          "tokens": { "input_p50": 13000, "output_p50": 4200 },
          "cost": {
            "currency": "USD",
            "reported_samples": 10,
            "unknown_samples": 8,
            "actual_micros_p50": 950000
          },
          "source": "run_observed",
          "confidence": "medium"
        }
      ]
    }
  ]
}
```

Confidence and provenance:

| Source | Capability confidence | Pricing confidence | Performance confidence |
|---|---|---|---|
| `host_probe` | high for present fields; absent is unknown | high only if the host explicitly reports pricing | n/a |
| `operator_declared` | medium; never treated as host-verified | medium | n/a |
| `run_observed` | never changes a capability value | never changes price | sample-based: <5 low, 5–19 medium, ≥20 high |
| missing | unknown | unknown | no record |

Rules:

- A capability is never inferred from another field, a model name, a family, a price, a
  benchmark or an observed success. A successful run with a 32k prompt does not prove a
  larger context.
- Freshness: each field has `observed_at_unix_s`; TTLs come from the MIR profile
  (`capability_ttl_s`, `availability_ttl_s`, `pricing_ttl_s`). A stale field is ineligible
  when the policy requires a known value. The compiled policy’s `valid_until_unix_s` is the
  minimum expiry among the fields actually used by its decisions; it is deterministic from
  the registry snapshot and TTLs.
- Observed outcomes are deduplicated by attempt ID and attributed to the **served** model
  (or marked unknown), never to the requested model when the host served a different one.
  A recheck or later terminal observation replaces the attempt’s outcome; it is never counted
  twice.
- Performance windows use the last `max_samples` (default 50), not a wall-clock window, to
  keep compilation deterministic. `last_observed_at` is display/audit only.
- Actual cost statistics include only host-reported values. Estimated and unknown samples
  are counted separately and never averaged into “actual”.
- Per-project isolation: host catalog data may be shared as host metadata, but observed
  performance and cost are project-scoped by default. No cross-project export without the
  owner's explicit action.
- `pricing` in the registry is a provenance-preserving copy of the approved price book
  (§4.3), not an independent source. If it diverges, the price book wins and the policy is
  not activated until the registry copy is regenerated.
- `operator_notes.strengths/weaknesses` are display-only, operator-declared and low
  confidence. They never enter scoring and never become capability values.
- Registry size ≤ 4 MiB; `operator_notes` arrays ≤ 16 entries each; each note ≤ 256 bytes.
- Pro persistence contract: the registry snapshot is stored in the project SQLite database as
  a versioned JSON body keyed by `(project_id, digest)`; observed outcomes are an append-only
  table keyed by `(project_id, attempt_id)`, with served model, class, outcome, token/cost
  provenance and observation time. Queries are scoped by project ID; no cross-project join or
  export without an explicit owner command. The SQLite migration is versioned with the Pro
  project-memory schema.

### 4.3 Approved model pool and price book

The pool is the only set MIR may select from. Discovery finding a model does not approve it.

```json
{
  "pool_version": 1,
  "pool_id": "operator-approved",
  "models": [
    {
      "ref": { "provider": "opencode", "model": "host-model-id" },
      "allowed_roles": ["FORGE", "SENTINEL"],
      "max_cost_tier": "premium",
      "family": { "value": "family-a", "source": "operator_declared" },
      "approval": { "source": "operator", "evidence": "config:v1" }
    }
  ],
  "unknown_cost": "allow_with_cap",
  "max_unknown_cost_attempts": 3
}
```

Pool constraints: `models` ≤ 128 and unique; `allowed_roles` is a nonempty list of plan roles
(no wildcard); `max_cost_tier` is a categorical ceiling; `family` is optional
operator-declared metadata; `approval.evidence` is bounded and never a credential. A model
found by discovery but absent here is never selectable.

Price book (separate, operator-owned; no scrape, no inference):

```json
{
  "price_book_version": 1,
  "currency": "USD",
  "entries": [
    {
      "ref": { "provider": "opencode", "model": "host-model-id" },
      "input_micros_per_million": 3000000,
      "output_micros_per_million": 15000000,
      "source": "operator_declared",
      "observed_at_unix_s": 1735500000
    }
  ]
}
```

Integer micros only. No currency conversion; a host-reported currency that differs from the
approved budget makes that cost unknown and is surfaced, not converted. The price book is
the single authoritative price source; the registry's `pricing` field is a derived copy
carrying provenance. Missing price entries stay unknown; they are never estimated from a
model name or a family.

### 4.4 Assignment algorithm inputs and policy modes

Hard filters, in order:

1. Approved pool membership and role allowance.
2. Freshness/availability/auth; unknown where the policy requires known.
3. Capability requirements for the class (same closed vocabulary as §3.2).
4. Reviewer independence for `rendered_review` / `technical_review`:
   exclude all chain refs of author tasks in the dependency closure. `distinct_family`
   additionally requires known families; unknown family = refusal for that mode.
5. Budget/unknown-cost eligibility (remaining projected budget, unknown-attempt cap).
6. Operator overrides and conductor lock.
7. Mode-specific ordering.

Family and cost-tier values are operator assertions, not host-verified facts. They may affect
preference and independence checks, but they never satisfy a capability requirement or relax
one. A wrong family declaration can weaken a model-level independence check; the mandatory
actor/identity separation remains the security baseline. Integration is not a plan task; if
its model is not host-attributed, model-level independence cannot include it, and the
existing actor separation still applies.

`Locked`:

- One primary, no fallbacks, no escalation.
- If it is ineligible or fails, halt. No automatic substitute.
- Any change requires a new policy and, for the conductor, approval.

`Preferred`:

- Use the operator's ordered primary/fallbacks exactly. History does not reorder it.
- Fallback advances only on an attributable route failure; escalation only after an attempt
  failure; caps from the policy.

`Adaptive`:

- Primary and fallback order are chosen by a versioned, deterministic score at compile time.
  The runtime still performs only a table lookup. An escalation is operator-declared when
  present; otherwise Adaptive may choose the highest-scoring eligible model not already in
  the primary/fallback chain, and only when the policy allows escalation. The choice is
  frozen in the policy.
- Score formula v1 (weights are nonnegative integers, sum > 0):

```text
eligible = hard filters above
samples(m, class)  = verified_samples + failed_samples
perf(m, class)     = (verified_samples - failed_samples) / samples      if samples >= min_samples
cost_score(m)      = 1 - (estimate_m - min_estimate) / (max_estimate - min_estimate)
latency_score(m)   = 1 - (p90_m - min_p90) / (max_p90 - min_p90)

score(m) = (w_perf * perf + w_cost * cost_score + w_latency * latency_score)
           / sum(weights of terms available for m)
```

- A cost or latency term is available only when at least two eligible candidates have that
  metric and the range is nonzero; otherwise the term is excluded. A single-candidate
  comparison is decided by the hard filters and policy order. `retried_samples` is shown in
  the registry but does not double-count an attempt in `samples`.

- Missing metrics are excluded from the numerator and denominator, not imputed. If no
  weighted term is available, score is 0 and policy order is the tie-break.
- `min_samples` default 5 (configured); below it, the performance term is absent and the
  model cannot claim a performance advantage.
- Tie-break order: higher score → higher sample confidence → lower estimated cost → policy
  order → lexicographic `(provider, model)`.
- History is keyed by task class in v1. Complexity selects the estimate basis and is
  recorded for audit; it is not a separate performance bucket. High complexity does not
  invent a capability or a model strength. A future classifier version may add tiered
  history only with a new algorithm version.
- Observed performance may change ordering only at a recompile boundary and only when the
  resulting decision bytes differ. A recompile never changes an open attempt.
- An optional advisory compile (`--check`/preview) emits recommendations without activation.

Assignment outputs `ProposedDecision`s. Core’s `compile_decisions` validates all constraints
and emits the final policy; Pro cannot write an unchecked policy into the run:

```rust
pub fn compile_decisions(
    plan: &ValidatedPlan,
    proposed: &[ProposedDecision],
    constraints: &PolicyConstraints,   // mode, fallback caps, spend, conductor, requirements
    snapshot: Option<&HostCapabilitySnapshot>,
    context: &CompileContext,          // approved pool digest, registry/pool/price digests
) -> Result<ExecutionPolicy, CompileReport>;
```

`CompileReport` is all-or-nothing: a refusal carries diagnostics, never a partial policy.
Core re-evaluates requirements, independence, chain shape, spend caps and edition; Pro
scoring cannot bypass any of them.

### 4.5 Fallback, escalation and conductor approval

- Fallback is for transport/model failure. Escalation is for an attempt failure. They are
  not interchangeable; a transport failure never consumes the escalation budget and an
  attempt failure never silently switches to a cheaper fallback.
- `max_fallbacks` and `max_escalations` are policy caps; escalation is at most once per task.
- A failed fallback still leaves escalation available if the policy allows it.
- After the chain is exhausted, routing halts; no host default is substituted.
- The conductor model is frozen at first activation and, when explicit, must be in the
  approved pool. A later activation that changes it is refused unless a `ConductorApproved`
  event exists for exactly that `from → to` transition, recorded by an operator with
  nonblank actor/evidence. The approval is not a plan approval label; it is a dedicated
  routing event so a plan is not forced to pre-declare a change.
- A host-observed conductor that differs from the pinned policy is a `conductor_mismatch`
  halt. It is never treated as a fallback.

### 4.6 Budget model and freeze

`BudgetApproval` is recorded before policy activation when a monetary or token ceiling is
used (and always before the first routed reservation):

```json
{
  "currency": "USD",
  "max_cost_micros": 20000000,
  "max_input_tokens": 5000000,
  "max_output_tokens": 1000000,
  "max_unknown_cost_attempts": 3,
  "actor": "operator:cli",
  "evidence": "operator-approved-run-budget"
}
```

- The first approval freezes the ceiling. Later approvals may only tighten (≤ every field);
  a currency change is refused. No event, mode change, retry, escalation, policy recompile
  or conductor change may raise any ceiling. Raising requires a new run.
- Estimated cost is `token_estimate × price_book` with integer micros. `token_estimate`
  comes from observed samples at/above the sample threshold or an operator-declared default;
  if neither exists, the estimate is unknown. Token ceilings (`max_input_tokens`,
  `max_output_tokens`) are checked against reported actuals plus outstanding estimates in
  the same way as monetary ceilings; missing usage counts as unknown, never as zero.
- `Reservation` projection:
  `ceiling - actual_reported - outstanding_estimates - next_estimate >= 0`.
  An outstanding estimate is counted only for an attempt with no usable actual report for
  that dimension; a reported actual replaces its estimate, never adds to it. If the
  projection fails, refuse the reservation. This is a projection, not a claim about actual
  spend.
- The effective unknown-cost cap is the minimum of the pool cap, the budget-approval cap and
  any policy cap. Unknown estimates do not count as zero. They are permitted only when all
  three allow unknown cost; at the cap, new unknown-cost reservations are refused.
- If host-reported actual spend reaches/exceeds the ceiling, routing freezes immediately:
  no new reservations; in-flight attempts continue unless cancelled. The status reports
  `actual_known_spend` separately.
- If the conductor's usage is host-reported and attributable, it counts as actual; if it is
  unavailable, the total is displayed as “at least” the known amount and the limitation is
  explicit. No estimate is presented as actual.
- A budget-triggered Adaptive reorder to cheaper eligible models is allowed only when the
  MIR profile enables `allow_budget_reroute`; it is still a recorded activation, must satisfy
  every requirement and independence rule, and cannot raise a ceiling. Default is false:
  halt instead of silently downgrading.

### 4.7 Usage ledger: actual vs estimated vs unknown

| Category | Source | Accounting rule |
|---|---|---|
| Actual | Adapter-attested `UsageObservation` from the host | Latest cumulative observation per `(attempt, provenance)` replaces earlier ones; never sum repeated polls. The served model is metadata on that observation. Only host-reported cost is “actual”. |
| Estimated | Policy decision estimate | Frozen per reservation; used for projection only; never displayed as actual. |
| Unknown | Missing estimate or missing host report | Never zero; attempt-capped; total labeled `>=` where relevant. |
| Worker claim | Existing `WorkerReport.usage` | Claim only; never used for budget or performance attribution. |

Additional rules:

- At most 8 usage observations per attempt; exceeding the cap records no extra event and
  leaves the extra data unknown. This bounds the checkpoint and prevents polling growth.
- Cost currency mismatch = unknown cost, not conversion. A cost value without an explicit
  currency is also unknown; token actuals may still be counted.
- Served-model mismatch attributes usage/performance to the served model if reported, else
  to `unknown`; requested-model credit is never assumed.
- Actual and estimated totals are separate fields in status and never summed into one
  “spend” number.

---

## 5. Boundary with the OpenCode SDK adapter

### 5.1 What the host must report

The adapter converts host data into this core type; it is the only producer.

```json
{
  "snapshot_version": 1,
  "host": {
    "adapter": "opencode",
    "host_version": "2.5.0",
    "probe_contract": "metatron-host-probe/1",
    "features": {
      "explicit_model_selection": true,
      "conductor_model_control": "unknown",
      "per_model_permissions": "unknown",
      "usage_cost": "unknown",
      "availability_events": "unknown",
      "quota_reporting": "unknown",
      "catalog_complete": "unknown"
    }
  },
  "observed_at_unix_s": 1735600000,
  "providers": [
    {
      "provider_id": "opencode",
      "auth_status": "ready",
      "quota": {
        "state": "unknown",
        "remaining_requests": null,
        "reset_at_unix_s": null,
        "source": "host_probe",
        "observed_at_unix_s": 1735600000
      },
      "models": [
        {
          "model_id": "host-model-id",
          "availability": "available",
          "capabilities": {
            "context_tokens": 200000,
            "max_output_tokens": 8192,
            "tool_calling": true,
            "structured_output": true,
            "streaming": true,
            "vision_input": false
          }
        }
      ]
    }
  ]
}
```

Required semantics:

- Omit any field the host did not observe. Do not use `false`, `0` or a default as a stand-in
  for unknown; an explicitly host-reported `false` is meaningful.
- `observed_at_unix_s` is the probe time in Unix seconds; the adapter normalizes host clock
  data. No wall-clock text formats enter core.
- `auth_status`: `ready|missing|unknown`; no credential material.
- `availability`: `available|degraded|unavailable|unknown`.
- `explicit_model_selection` must be `true` before any routing policy may activate. Unknown
  or false means routing is unavailable; the run uses manual host configuration if the
  operator chose that path.
- `per_model_permissions`: `proven_constant|varies|unknown`. Only `proven_constant` allows
  routing activation; `varies` or `unknown` disables routing until a probe proves that model
  selection cannot change effective tool permissions. Routing may never relax permissions.
- `usage_cost`: `reported|unavailable|unknown`. Only `reported` may populate actual cost.
- `quota_reporting`: `reported|unavailable|unknown`. `provider.quota` is present only when
  reported; null/absent fields are unknown. Metatron never probes a provider quota itself.
  A reported quota change is part of the T1 host snapshot trigger; an unreported quota is
  not invented and cannot justify a routing claim.
- `catalog_complete`: `true|false|unknown`. Only `true` lets absence from the provider list
  count as known unavailable. Otherwise absence is unknown, not “unsupported”. This prevents
  a partial probe from silently pruning a valid chain.
- `conductor_model_control`: `settable|observable_only|unknown`. If not `settable`, a
  conductor change requires a new host session/run; it is not silently attempted.
- Exact provider/model IDs as served. Alias canonicalization is a probe question; until it is
  proven, a different observed ID is a mismatch, not the same model.
- The adapter must report the served model of a created child and the effective model of the
  parent/conductor when observable. It must not infer either.

| Report | Required for routing activation | Unknown means |
|---|---|---|
| Provider/model IDs and catalog | Yes | No route to that provider/model |
| `explicit_model_selection` | Yes, must be proven `true` | Routing unavailable |
| Served child model | Yes, when a child is created | Attribution/verification may be unknown; mismatch handling applies |
| Parent/conductor model | Required if the policy pins one | Conductor mismatch/unknown; halt or manual mode |
| Availability/auth | Yes for the selected chain | Unknown; `require_known` refuses |
| Capability fields used by requirements | Yes for each required field | Unknown; policy decides require/allow |
| Usage (tokens/cost) | Optional | Actual stays unknown; never estimated |
| Quota | Optional | Unknown; no quota claim |
| Effective permission surface | Yes if model selection can affect permissions | Routing disabled until proven invariant |

Every “Yes” is a gate: the adapter reports it, the core validates it; the host never decides
policy.

### 5.2 What Metatron owns

Metatron owns: the requirement vocabulary, compile/validation, allowed model set/pool,
capability provenance interpretation, policy activation and digest, per-attempt selection,
fallback/escalation state, budget/freeze, conductor approval, override semantics, refusal
codes, event recording and status projection. The host owns provider auth, model serving,
session lifecycle, event streaming, cancellation and whatever telemetry it actually exposes.

The core consumes only the capability contract. No OpenCode type, SDK error or enum crosses
the adapter boundary. A missing/partial probe degrades to unknown; it is never filled by the
core.

### 5.3 Failure and degradation matrix

| Condition | Community | Pro | Dispatch effect |
|---|---|---|---|
| No routing configured | Manual host configuration; no routing events/claims | Same | Normal legacy behavior |
| Adapter cannot select a model | Policy activation refused (`routing.host.selection_unsupported`) | MIR unavailable; optional manual preset; else halt | No routed dispatch |
| Probe unavailable at compile | Compiles only with no requirements or `allow_unknown`; policy marked degraded | MIR refuses adaptive; last valid policy may run only until its validity | Degraded/halt, never invented data |
| Capability unknown and required | Refusal under `require_known`; explicit degraded policy under `allow_unknown` | Same core rule | Refusal/halt |
| Snapshot digest differs from active policy | Recompile candidate; if unavailable, halt | Same | No silent swap |
| Policy file missing/corrupt at resume | Halt (`routing.policy.evidence_missing`) | Same | No new reservation |
| Policy expired | Halt until re-probe/recompile/activate | Same | No expired-data dispatch |
| Selected model unavailable at spawn | Record `RouteFailed(model_unavailable)`; next fallback or halt | Same | Attempt settles; no verification credit |
| Host serves a different model | `served_model_mismatch`; settle attempt; fallback/halt; attribute usage to served model | Same | Attempt cannot satisfy verification |
| Usage unavailable | Unknown; no estimate promoted | Unknown counted; cap applies | Budget may be “at least”; status explicit |
| Budget exhausted | Dispatch ceiling only | Monetary/token freeze; in-flight continues | No new reservation |
| Conductor mismatch | Halt | Halt + approval required | No silent conductor swap |
| Host event stream disconnects | Existing reconciliation; usage unknown | Same | No replay of submission |

### 5.4 Adapter probe status

Until the P2A compatibility probe passes, the adapter remains experimental/probe-only and
routing effects stay disabled. A passing probe must demonstrate, against the pinned host
version: model listing, explicit child model selection, served-model observation, parent
model observation, usage/cost fields, cancellation semantics, effective permissions and
availability/auth signaling. A documented field is not a tested field.

---

## 6. Integration with plan, lifecycle, runtime and persistence

### 6.1 Plan

No plan schema change. Task class, complexity and plan digest are derived. Overrides are
routing configuration keyed by task ID; unknown task IDs are refused at compile. This keeps
plans portable and prevents model policy from becoming a second source of task truth.

### 6.2 Lifecycle additions (proposed exact types)

Add one event family; do not widen `TrustedAction`, so routing events cannot be smuggled
through the public attestation path.

```rust
pub enum EventKind {
    Reserved(Reservation),
    Trusted(TrustedAction),
    WorkerReported(WorkerReport),
    RecoveryStarted,
    Routing(RoutingEvent),
}

pub enum RoutingEvent {
    Activated(RoutingActivation),
    Selected(RouteSelected),
    Failed(RouteFailure),
    Usage(UsageObservation),
    BudgetApproved(BudgetApproval),
    ConductorApproved(ConductorApproval),
    Halted(RoutingHalt),
    Resumed(RoutingResume),
}

pub struct RoutingActivation {
    pub policy_digest: String,          // 64 lowercase hex
    pub policy_version: u32,            // 1
    pub origin: RoutingOrigin,          // CommunityPreset | Mir
    pub selection_mode: SelectionMode,  // Locked | Preferred | Adaptive
    pub plan_digest: String,
    pub capability_snapshot_digest: Option<String>,
    pub approved_models_digest: String,
    pub registry_digest: Option<String>,
    pub valid_until_unix_s: Option<u64>,
    pub conductor: Option<ModelRef>,
    pub conductor_approval_sequence: Option<u64>,
    pub activation: ActivationKind,     // Initial | Recompile | OperatorOverride
    pub trigger: RecompileTrigger,
    pub actor: String,                  // operator/conductor, nonblank
    pub evidence: String,               // <= 512 bytes, no secrets
}

pub struct RouteSelected {
    pub attempt: AttemptId,
    pub policy_digest: String,
    pub intent: RouteIntent,            // Primary | Fallback | Escalation
    pub chain_index: u8,
    pub selected: ModelRef,
    pub reason: String,                 // bounded, stable code/route id
}

pub struct RouteFailure {
    pub attempt: AttemptId,
    pub policy_digest: String,
    pub intent: RouteIntent,
    pub cause: RouteFailureCause,       // ModelUnavailable | ModelRejected | ServedModelMismatch | HostError
    pub served_model: Option<ModelRef>,
    pub evidence: String,
}

pub struct UsageObservation {
    pub attempt: AttemptId,
    pub served_model: Option<ModelRef>,
    pub provenance: UsageProvenance,    // HostReported only in v1
    pub cumulative: bool,               // must be true in v1
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cost_micros: Option<u64>,
    pub currency: Option<String>,
    pub evidence: String,
}

pub struct BudgetApproval { /* fields in §4.6 */ }
pub struct ConductorApproval { pub from: Option<ModelRef>, pub to: ModelRef, pub actor: String, pub evidence: String }
pub struct RoutingHalt { pub reason: RoutingHaltReason, pub task: Option<String>, pub detail: String }
pub struct RoutingResume { pub policy_digest: String, pub actor: String, pub evidence: String }

pub struct ActivationMeta {
    pub activation: ActivationKind,     // Initial | Recompile | OperatorOverride
    pub trigger: RecompileTrigger,      // table §3.6
    pub actor: String,                  // operator:cli or conductor
    pub evidence: String,               // <= 512 bytes
}

// RecompileTrigger = Initial | HostCapability | PolicyExpiry | OperatorOverride |
//                    ExecutionProfile | Registry | Performance | ConductorMismatch |
//                    Evidence | Budget | Recovery

pub struct ModelRef { pub provider: String, pub model: String } // 1..=128 bytes each, opaque

pub enum RoutingHaltReason {
    PolicyMissing, PolicyDigestMismatch, PolicyExpired, PolicyEvidenceMissing,
    HostSelectionUnsupported, HostProbeUnavailable, CapabilityConflict,
    ConductorMismatch, NoEligibleRoute, FallbackExhausted, BudgetExhausted,
    UnknownCostCap, ActivationLimit, Operator,
}
```

Validation rules:

- `Activated`: plan digest equals the run plan digest; initial activation requires zero
  dispatches and sets the conductor baseline; later conductor changes require a matching
  `ConductorApproved`; a monetary/token ceiling requires a `BudgetApproved` that covers it;
  activation count < 32; edition validation happened before the call. Activation never clears
  a halt by itself.
- `Selected`: attempt exists, not terminal, policy digest equals the latest activation,
  intent/chain index structurally valid, selected ref nonblank/bounded. One per attempt.
- `Failed`: one per attempt, after `Selected`, after the reservation persistence
  acknowledgement; cause enum; does not by itself change task state (settlement remains the
  existing path).
- `Usage`: one of at most 8 per attempt, after the reservation persistence acknowledgement;
  `cumulative=true`; latest per key replaces earlier.
- `BudgetApproved`: initial or tightening only; refused after a higher ceiling; at most 16
  such events per run.
- `ConductorApproved`: `from` equals the current conductor or `None`, `to` differs, actor
  nonblank; at most 8 such events per run.
- `Halted`: an activation exists, the run is not cancelled, and it is not already halted;
  record reason and close the dispatch gate. `Resumed`: halted state, not cancelled,
  matching latest policy digest and evidence; opens the gate. Resume does not bypass
  reconciliation.
- Replay derives all routing state from events. No routing state is stored in a checkpoint
  root field.
- Worker/MCP transports cannot append `RoutingEvent`; only operator/CLI and the trusted
  driver/runtime paths can.

`Run::can_dispatch` additionally requires: routing not halted, and if routing was activated,
an activation exists. `Run::ready` therefore returns empty during a halt. Time-based policy
expiry is enforced by the runtime at reservation, not by pure lifecycle replay. Task states
are unchanged; routing halt is run-level like pause, not a new task state.

Bounds: `MAX_ROUTING_ACTIVATIONS=32`, `MAX_USAGE_OBSERVATIONS_PER_ATTEMPT=8`,
`MAX_ROUTE_FAILURES_PER_ATTEMPT=1`, `MAX_BUDGET_APPROVALS=16`,
`MAX_CONDUCTOR_APPROVALS=8` per run. A request beyond a bound is refused; it never truncates
the journal.

### 6.3 Runtime API additions

```rust
impl Runtime {
    pub fn activate_routing(
        &mut self, expected: Revision, policy: &ExecutionPolicy, meta: ActivationMeta,
        now_unix_s: u64,
    ) -> Result<Committed<()>>;

    pub fn reserve_routed(
        &mut self, expected: Revision, policy: &ExecutionPolicy, task: &str, now_unix_s: u64,
    ) -> Result<Committed<Reservation>>;

    pub fn record_route_failure(&mut self, expected: Revision, failure: RouteFailure)
        -> Result<Committed<()>>;
    pub fn record_usage(&mut self, expected: Revision, usage: UsageObservation)
        -> Result<Committed<()>>;
    pub fn approve_budget(&mut self, expected: Revision, approval: BudgetApproval)
        -> Result<Committed<()>>;
    pub fn approve_conductor_change(&mut self, expected: Revision, approval: ConductorApproval)
        -> Result<Committed<()>>;
    pub fn halt_routing(&mut self, expected: Revision, halt: RoutingHalt)
        -> Result<Committed<()>>;
    pub fn resume_routing(&mut self, expected: Revision, policy: &ExecutionPolicy,
        resume: RoutingResume, now_unix_s: u64) -> Result<Committed<()>>;
}
```

Semantics:

- `activate_routing` verifies `policy.validate_for_edition`, plan digest, budget/conductor
  gates, digest and current validity; it appends exactly one event or returns a typed
  refusal. The initial activation requires zero dispatches; a run must not mix legacy and
  routed attempts. Later recompiles may occur after dispatch. Identical active digest
  returns `AlreadyActive` with no event. The caller must compare the current adapter
  snapshot digest with `capability_snapshot_digest`; a mismatch requires recompile (T1),
  not activation of a stale policy.
- `reserve_routed` requires the supplied policy digest to equal the active activation. It
  computes the route inside the checkpoint transaction using a pure `SelectionContext`
  derived from events, then appends `Reserved`, `Routing(Selected)`, and
  `ReservationPersisted` atomically. A crash leaves all three or none. No host I/O under the
  store lock.
- Plain `reserve` is refused with `routing.required` once any routing activation exists.
  This closes the bypass path.
- Run creation stays `Runtime::create`; activation is a separate transaction before the first
  reservation. A crash after creation but before activation leaves a non-dispatching run.
- `resume_routing` checks digest equality and current validity; the caller has already
  verified the artifact. The runtime also rechecks expiry at `reserve_routed`.
- Route failure/usage methods are trusted adapter observations. They are not reachable from
  the public MCP/worker surface.

### 6.4 Checkpoint and artifact persistence

- **Version:** recommend bumping `CHECKPOINT_VERSION` from 1 to 2 when routing lands.
  `Run::replay` accepts 1 and 2; a v1 checkpoint has no routing events and is upgraded in
  memory; all new writes are v2. This fails old binaries explicitly rather than relying on
  an unknown enum decode. No checkpoint struct field is added.
- **Policy artifacts** live under `<run-dir>/routing/`:
  `preset-<digest>.json`, `policy-<digest>.json`, `overrides-<digest>.json` when supplied,
  `snapshot-<digest>.json` when a host snapshot was used, and for Pro
  `registry-<digest>.json`, `pool-<digest>.json`, `price-book-<digest>.json`.
  Content-addressed, created with temp + flush + sync + atomic no-clobber link/rename +
  parent-directory sync where supported. Never overwrite; orphan files are safe. Compile may
  write to an operator staging path; activation copies and verifies the artifacts into the
  run directory before committing the event.
- **Ordering:** write and verify artifacts first, then commit the activation event. The
  event references digests. Activation event durable + artifact missing on resume = halt;
  artifact present + no event = orphan, never authoritative.
- **Resume:** read checkpoint, replay routing events, verify the active policy artifact
  digest, verify cited preset/override/snapshot/registry/pool/price-book artifacts, check
  `valid_until`, then allow dispatch. Missing/mismatched evidence →
  `routing.policy.evidence_missing` halt; read-only status/export remains available.
- **Store:** no change to `CheckpointStore`; the lock covers checkpoint reads/writes only.
  Artifact I/O happens before or after the lock, never inside it.
- **Checkpoint capacity:** routing state adds events, not a large root object. Add reserved
  bytes for `RouteSelected`, `RouteFailure`, up to 8 `UsageObservation`s per open attempt,
  plus control headroom for 32 activations and halt/resume/approval events. Derive constants
  with `json_size` on maximum-shaped fixtures; do not guess. `check_capacity` must reserve
  them before a reservation is durable, so a full checkpoint refuses dispatch rather than
  truncating the journal. A max-plan fixture must stay under 1 MiB with all reserved work.
- **Events are product data:** no raw prompt, transcript, secret or provider credential.
  `detail`/`evidence` are bounded and redacted by the producer.

### 6.5 Status, CLI and MCP

Status projection must expose: routing mode/status (`manual`, `active`, `halted`, `expired`,
`unsupported`), active policy digest/short ID, per-attempt intent and served model,
fallback/escalation usage, unknown capability list, actual reported spend/tokens, estimated
projected spend, unknown counts and budget status. Actual/estimated/unknown are separate
fields; the UI must not collapse them.

The conductor MCP channel may read status and continue bounded lifecycle mutations. It may
not activate a policy, choose a model, approve a conductor change, approve a budget or set an
override in v1. Those are operator CLI actions. Worker channels have no routing authority.

### 6.6 Recovery sequences

1. **Resume without routing:** existing behavior, no routing events.
2. **Resume with routing:** replay → verify policy/evidence → check validity → if valid,
   reconcile existing attempts and resume; if not, halt until recompile/activation.
3. **Crash after reserve before spawn:** `Reserved` + `Selected` are durable; the existing
   ambiguous-spawn path reconciles and no redispatch occurs. Route intent remains recorded.
4. **Lost submission acknowledgement:** unchanged; never replay submission. The selected
   route is already bound to the attempt.
5. **Policy file tampered/missing:** digest failure → halt; no fallback to host default.
6. **Host catalog changed while running:** T1 candidate; open attempts keep their recorded
   route; future reservations use the new activation only after it commits.
7. **Budget reported late:** usage replaces/creates the latest observation; if it pushes
   actual over the ceiling, freeze immediately; in-flight continues.

---

## 7. Core vs Pro split and edition isolation

| Concern | Community (`metatron-core`, MIT) | Pro (`metatron-pro`, private) |
|---|---|---|
| Preset schema/parse | Owns | Reuses pinned core |
| Task class/complexity | Owns | Reuses |
| Host snapshot contract | Owns types; adapter populates | Reuses |
| Compile/validate/select | Owns pure implementation | Calls `compile_decisions`; cannot bypass validation |
| Lifecycle events, gates, capacity | Owns | Reuses |
| Policy artifacts, activation, halt/resume | Owns | Reuses |
| Discovery orchestration | Not present | Owns (through adapter) |
| Capability registry/history | Not present | Owns; per-project SQLite |
| Adaptive scoring/pool/price book | Not present | Owns; emits `ProposedDecision`s |
| Cost/token budgets/analytics | Dispatch ceiling only | Owns monetary/token budget and reports |
| Mission Control views | Not present | Consumes shared typed events |

Edition enforcement is a core method, not a private dependency:

```rust
pub fn validate_for_edition(&self, edition: Edition) -> Result<(), RoutingError>;
// Community rejects origin=mir, selection_mode=adaptive, non-null registry_digest,
// non-null price_book_digest and nonzero monetary ceilings. approved_models_digest is
// allowed in both editions (it covers the Community model set or the Pro pool). Pro
// accepts both editions.
```

The Community binary always calls with `Edition::Community`; Pro binaries call with
`Edition::Pro`. Synthetic “Pro-shaped” policy fixtures live in public tests to prove
Community rejection without private source. Pro-generated policy is just data to core; core
does not trust it. Community may replay/read/export a Pro run for inspection, but cannot
activate or reserve against a Pro policy; downgrade requires an explicit conversion or a new
run per the migration plan.

Crate plan: no new public crate in the first cut. Add `metatron-core::routing` with modules
`preset`, `capability`, `compile`, `policy`, `select`, `errors`; the Pro repo adds
`metatron-pro-mir` and consumes a pinned core revision. Split `metatron-routing` out only if
a separately built consumer needs it; a single core pin keeps the boundary simpler.

---

## 8. Security, privacy and abuse mapping

| Threat-model risk | Control in this design |
|---|---|
| Routing misassignment / silent downgrade | Requirements checked; known-unsatisfied refused; unknown refused or explicitly degraded; fallback only on attributable failure; served-model mismatch is a failure; policy digest and per-attempt route records; no host default substitution. |
| Model spending bypass | Budget approval first, ceilings only tighten, projections before reserve, actual/estimated/unknown separate, unknown-attempt cap, mode/override cannot raise spend. |
| Conductor change without permission | Frozen conductor baseline; dedicated operator approval event; host mismatch halts. |
| Worker/MCP model or budget tampering | No routing events on public transports; overrides/activation/budget/conductor are operator CLI; workers cannot name models. |
| Fabricated usage/performance | Only adapter-attested cumulative usage; worker usage is a claim; served-model attribution; dedup by attempt; no estimate as actual. |
| Prompt injection via model names/metadata | Snapshot/registry parsed as strict data; IDs bounded/escaped; never executed or used as instructions. |
| Registry/privacy leakage | No credentials; per-project outcomes; no cross-project export by default; bounded fields; no raw transcripts. |
| Edition leakage | Community rejects Pro origin/adaptive/monetary fields; no private dependency/URL; archive/manifest checks remain release gates. |
| DoS via giant policy/registry/event log | Size/array/count caps, activation cap, usage cap, canonical parse, capacity headroom. |
| Same-account local tampering | Out of scope as in the existing threat model; digest checks detect accidental/active file mismatch, not a privileged attacker. |
| Reviewer self-approval | Existing lifecycle actor/integrator/reviewer separation remains mandatory; model-level independence is additional and refuses when families/models are unknown under strict mode. |

No routing decision may change plan scopes, approvals, permissions, verification checks,
reviewer role, mode ceilings or budget upward. Those are enforced outside the routing
artifact. Preset/override/registry/pool/price-book inputs and policy artifacts are parsed as
strict, size-bounded data from regular files; they are never executed, imported as code or
used to construct host commands. Symlink/alias checks follow the existing project-binding
rules where a path is project-relative.

---

## 9. Test list

### 9.1 Community determinism and compilation

- **C1** Same preset/plan/snapshot compiled 100 times → byte-identical policy and digest;
  no clock/network calls.
- **C2** JSON object insertion order and map iteration order changes → identical digest.
- **C3** Different snapshot content → different digest; policy decisions/validity change
  only as specified.
- **C4** Unknown preset field, duplicate model id, duplicate route precedence, unresolved
  model ref, unknown task override → `routing.preset.invalid`, exit 2, no artifact.
- **C5** Uncovered task class, duplicate same-precedence routes → `route_uncovered` /
  `route_ambiguous`; no partial artifact.
- **C6** Known-unsatisfied primary → refusal; known-unsatisfied fallback is dropped with a
  diagnostic and policy still compiles; unsatisfied escalation under `escalate_once` →
  refusal.
- **C7** `require_known` with missing capability/snapshot → `routing.capability.unknown` /
  `snapshot_missing`; `allow_unknown` compiles, lists every unknown, marks degraded.
- **C8** Locked policy with fallback/escalation declared → refusal; locked route failure
  halts and never substitutes.
- **C9** Override precedence task > class > role; conflicting same-level overrides refused;
  override to an undeclared/unapproved model refused; override that violates a requirement,
  cost tier or independence refused; override cannot raise dispatch cap.
- **C10** Identical override set → same policy digest; no activation event on reactivation.
- **C11** `max_dispatches` lowered is accepted; raised above the plan/mode ceiling or first
  activation value → refused.
- **C12** Policy with `origin=mir`, `adaptive`, a non-null registry/price-book digest or a
  monetary ceiling is refused by `Edition::Community`
  (`routing.policy.incompatible_edition`).

### 9.2 Selection, lifecycle and safety

- **L1** After activation, plain `reserve` returns `routing.required` and performs no host
  effect.
- **L2** `reserve_routed` appends `Reserved` → `Selected` → `ReservationPersisted` in one
  commit; a fault between phases leaves none or all; replay yields the same state.
- **L3** Same policy + task + history → identical selected ref/intent; no policy compile or
  model call during reserve (instrumented counters).
- **L4** Route failure `model_unavailable` advances fallback once; `host_error` retries the
  same intent; exhausted chain halts rather than using a host default.
- **L5** An attempt failure does not consume fallback; escalation is refused without prior
  failure, allowed once after failure, refused on reuse.
- **L6** Worker report/MCP attempt cannot append `RouteSelected`, choose a model, set an
  override, approve a budget or approve a conductor change.
- **L7** Resume with missing/mismatched policy artifact → halt and no reservation; status
  reports the exact reason; read-only export still works.
- **L8** Expired policy at reserve → halt; recompile/activate/resume restores dispatch only
  after a new valid activation.
- **L9** Conductor change without approval refused; with a matching operator approval
  accepted and recorded; `from` mismatch refused; repeated activation with the same conductor
  does not need a new approval.
- **L10** Recompile while an attempt is open does not alter that attempt; the next attempt
  uses the new digest; history remains immutable.
- **L11** Activation cap 32: further activation refused/halt; journal remains bounded.
- **L12** Existing v1 checkpoint fixture replays with no routing events and behaves exactly
  as before; v2 marker/upgrade is explicit.
- **L13** Activation with a policy `plan_digest` that differs from the run plan is refused;
  a policy artifact whose digest does not match its body is refused before any event.
- **L14** Activation with a policy snapshot digest that differs from the current adapter
  snapshot is refused (T1 recompile required); the stale policy never dispatches.

### 9.3 Capacity and persistence

- **K1** Max plan (40 tasks, max scopes/fields) + max open attempts + 8 usage events each +
  route failures + control headroom stays under 1 MiB; no truncation.
- **K2** A reserve that cannot fit its routing events fails with `TooLarge` before any host
  effect; prior checkpoint remains readable.
- **K3** Artifact write/activation crash points: before write, after write before event,
  after event before dir sync; resume halts or proceeds with no ambiguity; orphan policy
  never becomes authoritative.
- **K4** Two concurrent activations: one commit wins; the other conflicts or becomes a
  no-op; no interleaved policy/event digest.

### 9.4 Pro registry and algorithm

- **P1** Host-observed capability, unknown field and explicit false are distinct; absent is
  never treated as false or zero.
- **P2** Observed success cannot upgrade a capability; operator-declared family remains
  medium confidence; unknown family refuses `distinct_family`.
- **P3** Stale availability/capability/pricing entries are ineligible under `require_known`;
  policy validity expires exactly at the computed time.
- **P4** Locked: ineligible primary halts; no fallback. Preferred: eligible primary is used
  even when history favors another; fallback only after route failure.
- **P5** Adaptive: fixed registry/history produces a fixed order; unknown metrics are
  excluded, not imputed; tie-breaks are stable; below `min_samples` no performance
  advantage is claimed.
- **P6** Model outside the approved pool is never selected, even if discovery lists it;
  unapproved model is visible but ineligible.
- **P7** Reviewer independence filters all author chain refs; no eligible reviewer under a
  strict mode → compile refusal; `identity_only` is the only mode that can compile without
  model refs, and it never claims model independence.
- **P8** Budget: first approval freezes; higher later approval refused; mode/override/
  recompile cannot raise; projected exhaustion refuses reservation; actual overspend
  freezes immediately; in-flight attempts continue.
- **P9** Actual/estimated/unknown are never summed; repeated cumulative polls replace, not
  add; 9th usage event is not recorded; unknown-cost attempt cap enforced; currency mismatch
  becomes unknown.
- **P10** Host-reported cost is attributed to the served model; a mismatch never credits the
  requested model; worker-reported tokens are ignored for budget.
- **P11** Discovery failure does not invent providers or prices; MIR refuses adaptive, and a
  configured manual preset can only be used through a separate activation.
- **P12** Advisory compile emits recommendations without activation; no run event changes.
- **P13** Missing/unreported quota is not synthesized; a reported quota change triggers T1
  and a new policy only if decisions are materially affected.

### 9.5 Adapter boundary

- **A1** Minimal snapshot with no capability fields produces all-unknown; no defaults.
- **A2** Host served a different model → `served_model_mismatch`, attempt cannot verify,
  fallback/halt, usage attributed to served model.
- **A3** `explicit_model_selection` false/unknown → activation refused; the run reports
  `manual`/unsupported instead of claiming routing.
- **A4** Per-model permission difference (`per_model_permissions` is `varies` or `unknown`) →
  routing disabled; no policy can relax permissions.
- **A5** Usage/cost unavailable → unknown stays unknown; no estimate is promoted; budget
  status displays “at least”.
- **A6** Adapter error during spawn after reserve → existing ambiguous recovery; selected
  route remains auditable; no resubmission.

### 9.6 Cross-cutting

- **X1** Community builds and tests with no Pro code/private URL; Pro-shaped fixtures are
  rejected in Community.
- **X2** Pro runs all Community routing tests against the same core pin.
- **X3** No routing event or artifact contains a secret/credential-shaped value; redaction
  tests cover failure/debug paths.
- **X4** Selection/compile overhead is measured separately from worker latency and asserted
  in the benchmark suite; no mandatory gate is removed by a routing optimization.

---

## 10. Implementation slices and write scopes

Proposed for P4 after P4D acceptance; one owner per slice, disjoint scopes.

| Slice | Depends | Suggested owner | Write scope / deliverable |
|---|---|---|---|
| P4.1 Core routing types/compile/select | P1R, P4D | MICHAEL | `crates/metatron-core/src/routing/**`, `crates/metatron-core/Cargo.toml` (sha2), `crates/metatron-core/tests/routing_compile.rs`, `tests/fixtures/routing/**`; pure library, no store/host |
| P4.2 Lifecycle/runtime/capacity | P4.1 | MICHAEL | `crates/metatron-core/src/lifecycle.rs`, `runtime.rs`, `lib.rs`, `tests/routing_lifecycle.rs`, `tests/routing_capacity.rs` |
| P4.3 CLI/status integration | P4.2, P3B | MICHAEL | CLI crate or P3B-owned files; compile/status/preview only; no routing authority over MCP |
| P4.4 Pro MIR | P4.1/P4.2 pinned | MICHAEL in private repo | `metatron-pro-mir`: discovery driver, registry/SQLite, pool/price book, adaptive scoring, policy proposal; no Community dependency |
| P4.5 Independent verification | P4.1–P4.4 | RAPHAEL | Test evidence review, threat/edition/capacity audit; no fixes in reviewed code |

No slice may edit another owner's files. Integration is serial at P4.2/P4.4. The existing
plan/store/lifecycle tests remain untouched except for the checkpoint version migration
fixture.

Dependency addition for approval: `sha2` (RustCrypto, expected MIT/Apache-2.0) for SHA-256.
License/resolved-graph/MSRV review is required before P4.1; no other new runtime dependency
is proposed.

---

## 11. Acceptance mapping

| Release gate | Evidence this design supplies |
|---|---|
| Routing | C1–C12, L1–L14, P1–P13 prove deterministic compile, no per-task routing call, unknown-capability refusal, policies, fallback/escalation, frozen spend and conductor approval. |
| Shared performance | Pure table selection, compile only on triggers, C1/C3/L3/X4; no routine model call; overhead measured separately. |
| Threat model | §8 controls; L4/L7/L8/L9, P2/P6/P8/P9/P10, A1–A6. |
| Pro superset / edition | §7, C12, X1/X2; Pro runs Community contracts; Community rejects Pro artifacts. |
| Runtime/recovery | L2/L7/L8/L12, K1–K4; no ambiguous dispatch, no truncation. |
| Distribution | No private dependency/URL in Community; P4.4 stays in the private repo. |

The release still requires real-host probe evidence, benchmark runs with an approved budget,
and independent review. This document is not release evidence.

---

## 12. Alternatives rejected

1. **Per-task LLM routing call.** Violates the performance contract, is nondeterministic and
   impossible to audit. Rejected.
2. **LLM task classification.** Complexity/class are deterministic projections; a model call
   would add cost, latency and variance for no required benefit. Rejected.
3. **Model fields in plan v2 tasks.** Breaks the strict schema, couples plans to host
   catalogs, and duplicates policy. Overrides live in routing config. Rejected.
4. **Policy bytes inside the checkpoint.** Competes with the 1 MiB journal headroom and
   forces a large root object. Content-addressed external artifacts with digest references
   are smaller and auditable. Rejected.
5. **A core extension trait that lets Pro select at runtime.** Could bypass determinism and
   ceiling enforcement. Pro proposes decisions; core validates and freezes them. Rejected.
6. **Host alias fallback / silent default model.** Threat model calls this silent downgrade.
   A served-model mismatch is a failure, not a fallback. Rejected.
7. **Name/family/price heuristics for capabilities.** Invents facts. Unknown stays unknown.
   Rejected.
8. **Promoting estimates or worker claims to actual usage.** Corrupts cost history. Actual
   requires an adapter-attributed report; estimates stay estimates. Rejected.
9. **Mid-run budget increases or routing deactivation.** Weakens the freeze and enables a
   silent capability downgrade. A new run is required. Rejected.
10. **Community discovery/adaptive behavior.** Edition boundary and feature matrix keep
    manual deterministic presets in Community. Rejected.
11. **Cross-project performance sharing by default.** Violates project memory isolation.
    Rejected; explicit export only.
12. **A single mutable “current model” setting in the host.** No per-attempt proof, no
   digest, no audit. Policy activation and per-attempt events are required.

---

## 13. Unknowns requiring host probes

Until probed against a pinned OpenCode version, these remain unknown and are not assumed:

1. Exact provider/model listing API and whether it includes context, tool, vision,
   structured-output, streaming and pricing metadata.
2. Whether a child session accepts an explicit model and how a rejected model is reported
   before model work starts.
3. Whether the parent/conductor model can be set per session; if only observable, a conductor
   change requires a new session/run.
4. Whether the host canonicalizes model aliases to stable IDs, and how to detect a served
   model distinct from the requested one.
5. Whether usage events are cumulative, what fields exist (input/output tokens, cost,
   currency) and how attribution to a child/served model works.
6. Whether availability/auth/quota changes are pushed, queryable, or only discoverable on a
   failed call; this determines T1 latency and fallback behavior.
7. Whether model selection changes effective tool permissions, sandbox behavior or other
   security properties.
8. Whether cancellation proves the model stopped consuming tokens; existing stop-proof
   unknowns still apply.
9. Whether concurrent sessions share a model quota or can exhaust it invisibly.
10. Whether the host exposes a stable model family or only opaque IDs; `distinct_family`
    remains unusable without an operator mapping.
11. Whether the host reports cost in micros or another unit and whether currency is explicit.
12. Whether tool support is enforced by the host or merely advertised; capability values are
    only trusted at the level the probe proves.
13. Cross-platform clock/atomic-rename behavior for policy artifacts (release must test
    Linux, Windows, macOS; filesystem semantics are already store-gated). Policy validity
    trusts the local clock used for `valid_until`; host clock skew and multi-process clock
    disagreement are not yet characterized.
14. Whether a host default model can change externally mid-run; if observable, it is a
    conductor/capability trigger, not a silent swap.

The adapter probe gate (P2A) must answer these before routing effects are enabled. “Unknown”
is never converted to a permissive default.

---

## 14. Approval blockers and decisions required

1. Approve `sha2` as the only new core dependency for policy/plan digests, subject to
   license/resolved-graph/MSRV review.
2. Approve the checkpoint version bump to 2 (read v1, write v2) and the additive routing
   event family; no root checkpoint field.
3. Approve default `unknown_capability_policy = require_known` and default reviewer
   independence `identity_only` (strict family mode is opt-in because family data is
   operator-declared).
4. Approve operator-only routing authority (activation, overrides, budget, conductor) and
   no routing mutations over MCP in v1.
5. Approve the no-mid-run-increase / no-mid-run-deactivation rule (new run required).
6. Approve bounds: 32 activations/run, 8 usage observations/attempt, 1 route failure/attempt,
   16 budget approvals, 8 conductor approvals, 3 fallbacks, 1 escalation,
   preset/policy/registry sizes in §3.1/§4.2.
7. Approve storing content-addressed policy/evidence artifacts under `<run-dir>/routing/`
   with the stated crash ordering.
8. Approve Pro registry/outcome storage in the project SQLite database with per-project
   isolation and no cross-project export by default.
9. Confirm the OpenCode adapter must prove explicit model selection and served-model
   observation before any routing effect; until then the adapter stays experimental.
10. Confirm that budget-triggered Adaptive rerouting defaults to halt (`allow_budget_reroute
    = false`); enabling it is an explicit MIR profile choice.

## 15. P4–P6 kickoff against Community 4.1.0

The released core writes checkpoint v3 and checks for that exact version on live
and archived replay (`crates/metatron-core/src/lifecycle.rs`). The v1-to-v2
migration in §6, its L12 test, and §14 item 2 describe an older baseline. Do not
apply them to 4.1.0. Plan schema v2 is separate and stays unchanged.

### P4: compile first, activate separately

1. Start with the Community manual preset compiler: validated plan, explicit preset
   and explicit capability snapshot in; deterministic policy artifact out. It can
   be exercised offline without a checkpoint write or provider call. Verify stable
   bytes and digests, scope and cap preservation, and refusal when a required
   capability is unknown.
2. Treat activation and replay as a separate deliverable. If routing events are
   persisted, the proposed path is to write v4 for routing-enabled runs while
   retaining v3 live and archived replay under the existing v3 validation rules.
   Keep unrouted runs on v3. Gate routing events on the checkpoint version; never
   reinterpret a v3 journal as v4. Verify old-run resume and Pro memory import,
   v4 replay, and rejection of unsupported versions and routing events in v3.
   This compatibility contract replaces the approval proposed in §14 item 2.
3. Build Pro registry and MIR on the same compiler contract. Reuse the existing
   Pro budget journal and project isolation. The first budget approval already
   freezes the ceiling; the tightening language in §4.6 does not authorize a
   second mechanism. Live routing stays gated on proof of explicit requested
   and observed served model identity (§13), with unknowns reported as such.
   Current state: `dispatch_routed_wave` sends the frozen route on the create
   request and records the host's answer as `Resolved` or `Unreported`. The probe
   in `docs/probes/opencode-sdk-1.19.3.md` found no field that distinguishes the
   requested model from the served one, so §13 item 4 stays open and no routed
   run may be described as having served its route.

### P5: Hermes and Michael Swarm

Community can reserve work for multiple roles in parallel when dependencies and
write scopes allow. The MCP conductor exposes reservation and lifecycle controls;
neither it nor the CLI launches agents. The OpenCode adapter can contact the host,
but a dispatch loop must still connect it to the ledger. Keep bounded multi-role
execution as the normal path in that loop. Run required mechanical
checks against the integrated artifact and reuse evidence only when its binding
is still valid. Avoid separate reviewer dispatches for each small edit; retain
independent review where the task or its risk requires it.

The first execution slice needs P4, the OpenCode and Git integration gates
(P2A/P2B), and the shared-core performance governor (P1P). Benchmark a normal
run and each candidate profile on the same workload with the same verification
gates. Record actual wall time and measured usage when available; leave missing
usage unknown. Add swarm execution only where the task graph allows independent
work with disjoint write scopes and reserved verification capacity.

### P6: Mission Control

Design the first read-only run view against the observer contract. Verify the
integrated view on real P4/P5 run events before claiming live support. Keep any
operator controls behind the loopback session, origin and CSRF gates; test those
gates independently of rendered browser behavior. Verify that the view reflects
event order, stale connections and reconnects rather than substituting demo data.

The current MCP `status` response is a snapshot, not an event feed. Use
`metatron_core::runtime::Snapshot::events()` as the source for the feed: it
exposes only persisted events, excluding projected recovery fences. Resume by
persisted revision within the bound run. If the run binding changes or the
client cursor is ahead of the persisted revision, require a fresh snapshot.
Project an explicit set of display fields rather than exposing raw journal
payloads to the browser.
