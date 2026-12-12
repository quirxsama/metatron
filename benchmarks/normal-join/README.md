# Normal-join benchmark fixture

Small, repeatable fixture for the "Two disjoint changes and a shared
integration check" case in [BENCHMARK_PLAN.md](../../BENCHMARK_PLAN.md#normal-mode-decision).
It supplies pinned inputs and one independent acceptance check; it does not
contain a reference solution, run a model or make any performance claim.

## Shape

A tiny Python 3 order-report program has two unimplemented modules with
disjoint write scopes and one fixed integration layer that calls both:

| Task | Brief | Worker writes | Depends on |
|---|---|---|---|
| P1 pricing | `task/briefs/01-pricing.md` | `app/pricing.py` | none |
| F1 formatting | `task/briefs/02-formatting.md` | `app/formatting.py` | none |
| Join | `task/briefs/00-context.md` | none (operator only) | P1 and F1 |

The starter snapshot is in `task/starter/`. The acceptance suite is in
`acceptance.py`, outside the worker workspace; it runs the joined program as a
subprocess and checks exact output plus the fixed files.

## Files

| Path | Purpose |
|---|---|
| `README.md` | This overview. |
| `PROTOCOL.md` | Comparable-input rules and plane instructions. |
| `prepare_workspace.py` | Copy the starter to a new isolated directory. |
| `acceptance.py` | The single independent acceptance command. |
| `manifest.json` | SHA-256 pins for the fixed files, including `README.md`. |
| `task/briefs/` | Public task briefs (`00` shared, `01`, `02`). |
| `task/starter/` | Starting workspace; both edited modules raise `NotImplementedError`. |

## Quick start

From the repository root:

```sh
python3 -B benchmarks/normal-join/prepare_workspace.py \
  --dest /tmp/normal-join-trial-1

# Fails until the two modules are implemented.
python3 -B benchmarks/normal-join/acceptance.py /tmp/normal-join-trial-1

rm -rf /tmp/normal-join-trial-1
```

`prepare_workspace.py` refuses an existing destination and any destination
inside the Metatron repository. It prints the workspace path and a SHA-256 tree
digest to record with the trial. `acceptance.py` refuses `python3 -O` because
optimized mode strips its assertions.

## Acceptance coverage

| Check | What it establishes |
|---|---|
| `integrity` | Fixed files, including the starter `README.md`; exact starter layout with no extra entries, deleted files or symlinks. One top-level `.git` is allowed for a detached checkout. |
| `pricing` | Tier boundaries, half-up cent rounding, totals and input validation. |
| `formatting` | Two decimals, comma grouping, negative sign placement and validation. |
| `join` | Exact three-line CLI output from the shared entry point across the discount tiers and the grouping boundaries, and four rejected inputs. |

`join` can only pass when both edits are correct at the same time, so a
missing or partial change fails even if one module is complete.

## Non-claims

The fixture measures neither model quality nor orchestration speed by itself.
Results are comparable only when [PROTOCOL.md](PROTOCOL.md) is followed and
raw observations are reported alongside coverage and failures.
