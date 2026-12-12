# Shared context: order report

This workspace is a pinned starter snapshot for a benchmark trial. It is a small
Python 3 program with no third-party dependencies.

The finished program reads a JSON list of `[unit_cents, quantity]` pairs from
standard input and prints exactly three lines:

```text
Subtotal: $<amount>
Discount (<percent>%): $<amount>
Total: $<amount>
```

`app/report.py` and `run_report.py` are already complete and must not change.
They call two functions that are not implemented yet:

- `app.pricing.order_total(items)` and `app.pricing.discount_percent(subtotal_cents)`
- `app.formatting.format_money(cents)`

## Ownership

| Path | Owner |
|---|---|
| `app/pricing.py` | Pricing task only |
| `app/formatting.py` | Formatting task only |
| `app/report.py` | Fixed integration file |
| `app/__init__.py` | Fixed integration file |
| `run_report.py` | Fixed integration file |
| `README.md` | Fixed |

When this fixture is run with more than one worker, each worker writes only its
assigned file. Do not edit the other worker's file, the fixed integration
files, or any test. Do not add files to the workspace.

## Checking your own work

Run the entry point from the workspace root:

```sh
printf '[[10010, 1]]' | python3 -B run_report.py
```

Inline `python3 -B -c` probes are fine. Keep any scratch files outside the
workspace and delete them. A `__pycache__` directory is an extra workspace
entry and fails the scope check.

The independent acceptance check is held outside this workspace and is run by
the trial operator after the change. A worker report is not evidence of
acceptance.

## Done

Both functions implement their briefs, the three-line output is correct for
valid input, and invalid input exits with status 2 and a message on standard
error. Only the assigned file differs from the starter snapshot.
