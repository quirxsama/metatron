#!/usr/bin/env python3
"""Read [unit_cents, quantity] pairs as JSON on stdin and print the report.

This file is fixed. It only adapts the stdin protocol; all pricing and
formatting work belongs to app/pricing.py and app/formatting.py.
"""

import json
import sys

from app.report import render_report


def main() -> int:
    try:
        raw = json.load(sys.stdin)
        if not isinstance(raw, list):
            raise ValueError("input must be a JSON list")
        items = []
        for pair in raw:
            if not isinstance(pair, list) or len(pair) != 2:
                raise ValueError("each entry must be [unit_cents, quantity]")
            items.append({"unit_cents": pair[0], "quantity": pair[1]})
        print(render_report(items))
    except (json.JSONDecodeError, ValueError) as exc:
        print(f"invalid input: {exc}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
