# Order report starter

Pinned starting point for the normal-join fixture. Nothing here is a solution:
both `app/pricing.py` and `app/formatting.py` raise `NotImplementedError`.

Run the command-line entry point from this directory:

```sh
printf '[]' | python3 -B run_report.py
```

Input is a JSON list of `[unit_cents, quantity]` pairs. The program prints
three lines: subtotal, discount and total. Use `python3 -B` so probing does not
leave a `__pycache__` directory in the workspace; extra entries are a scope
violation.

## File ownership

| Path | Change allowed |
|---|---|
| `app/pricing.py` | Yes, only for the pricing task |
| `app/formatting.py` | Yes, only for the formatting task |
| `app/report.py` | No |
| `app/__init__.py` | No |
| `run_report.py` | No |

The complete behavior is specified in the task briefs. Do not add files,
tests or dependencies to this workspace.
