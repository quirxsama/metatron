#!/usr/bin/env python3
"""Independent acceptance check for the normal-join fixture.

Usage:
    python3 acceptance.py WORKSPACE [--verbose] [--json]

The workspace is a copy of task/starter after the trial. Exit status is 0 only
when every check passes. This file is held outside the worker workspace and is
run by the trial operator, not by a worker. Run it with assertions enabled:
``python3 -O`` is refused.

The workspace tree is scanned before any workspace module is imported and again
afterwards. The checks run with the workspace as the working directory, so a
relative path written by workspace code lands inside the workspace where the
second scan reports it, and the caller's working directory is restored before
the result is printed.
"""

import argparse
import contextlib
import hashlib
import importlib
import json
import os
import subprocess
import sys
import traceback
from pathlib import Path


# Importing the workspace must not leave __pycache__ inside it.
sys.dont_write_bytecode = True

ROOT = Path(__file__).resolve().parent
MANIFEST = ROOT / "manifest.json"
EXPECTED_FILES = frozenset({
    "README.md",
    "run_report.py",
    "app/__init__.py",
    "app/formatting.py",
    "app/pricing.py",
    "app/report.py",
})
EXPECTED_DIRS = frozenset({"app"})


class Workspace:
    def __init__(self, root):
        self.root = root
        self.modules = {}
        sys.path.insert(0, str(root))

    def module(self, name):
        if name not in self.modules:
            self.modules[name] = importlib.import_module(name)
        return self.modules[name]


@contextlib.contextmanager
def workspace_cwd(root):
    """Use the same working directory for imports as for the CLI checks."""
    previous = os.getcwd()
    os.chdir(root)
    try:
        yield
    finally:
        os.chdir(previous)


def sha256_file(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def scan_tree(root):
    """Yield (relative path, kind) for every entry without following symlinks.

    A top-level ``.git`` directory or file is reported as ``git`` and is not
    descended into; it is the only entry allowed outside the starter layout.
    """
    stack = [("", root)]
    while stack:
        rel_dir, directory = stack.pop()
        with os.scandir(directory) as entries:
            for entry in entries:
                rel = f"{rel_dir}/{entry.name}" if rel_dir else entry.name
                if entry.is_symlink():
                    yield rel, "symlink"
                elif not rel_dir and rel == ".git":
                    if entry.is_dir(follow_symlinks=False):
                        yield rel, "git"
                    elif entry.is_file(follow_symlinks=False):
                        yield rel, "git"
                    else:
                        yield rel, "other"
                elif entry.is_dir(follow_symlinks=False):
                    yield rel, "dir"
                    stack.append((rel, Path(entry.path)))
                elif entry.is_file(follow_symlinks=False):
                    yield rel, "file"
                else:
                    yield rel, "other"


def check_integrity(root):
    """Return scope violations for the workspace tree; never import its code."""
    manifest = json.loads(MANIFEST.read_text(encoding="utf-8"))
    fixed = manifest["files"]
    violations = []
    files = set()

    for rel, kind in scan_tree(root):
        if kind == "git":
            continue
        if kind == "symlink":
            violations.append(f"symlink not allowed: {rel}")
        elif kind == "dir":
            if rel not in EXPECTED_DIRS:
                violations.append(f"unexpected workspace entry: {rel}/")
        elif kind == "file":
            files.add(rel)
            if rel not in EXPECTED_FILES:
                violations.append(f"unexpected workspace file: {rel}")
        else:
            violations.append(f"unexpected workspace entry: {rel}")

    for rel in sorted(EXPECTED_FILES - files):
        violations.append(f"missing workspace file: {rel}")

    for rel, digest in fixed.items():
        path = root / rel
        if rel not in files:
            continue  # never open files beneath a skipped directory
        if sha256_file(path) != digest:
            violations.append(f"fixed file was modified: {rel}")

    return violations


def expect_value_error(call, label):
    try:
        call()
    except ValueError:
        return
    except Exception as exc:
        raise AssertionError(
            f"{label}: expected ValueError, got {type(exc).__name__}: {exc}"
        ) from exc
    raise AssertionError(f"{label}: expected ValueError, but no error was raised")


def check_pricing(ctx):
    pricing = ctx.module("app.pricing")
    discount = pricing.discount_percent

    for subtotal, percent in [
        (0, 0), (1, 0), (9_999, 0), (10_000, 5), (49_999, 5), (50_000, 10),
        (99_999, 10), (1_000_000, 10),
    ]:
        actual = discount(subtotal)
        assert type(actual) is int, (
            f"discount_percent({subtotal}) returned {type(actual).__name__}, not int"
        )
        assert actual == percent, (
            f"discount_percent({subtotal}) is {actual}, expected {percent}"
        )

    order_total = pricing.order_total
    for items, expected in [
        ([], {"subtotal_cents": 0, "discount_cents": 0, "total_cents": 0}),
        ([{"unit_cents": 0, "quantity": 7}],
         {"subtotal_cents": 0, "discount_cents": 0, "total_cents": 0}),
        ([{"unit_cents": 1250, "quantity": 3}],
         {"subtotal_cents": 3750, "discount_cents": 0, "total_cents": 3750}),
        ([{"unit_cents": 10010, "quantity": 1}],
         {"subtotal_cents": 10010, "discount_cents": 501, "total_cents": 9509}),
        ([{"unit_cents": 49999, "quantity": 1}],
         {"subtotal_cents": 49999, "discount_cents": 2500, "total_cents": 47499}),
        ([{"unit_cents": 50000, "quantity": 1}],
         {"subtotal_cents": 50000, "discount_cents": 5000, "total_cents": 45000}),
        ([{"unit_cents": 50005, "quantity": 1}],
         {"subtotal_cents": 50005, "discount_cents": 5001, "total_cents": 45004}),
        ([{"unit_cents": 1250, "quantity": 3}, {"unit_cents": 9900, "quantity": 5}],
         {"subtotal_cents": 53250, "discount_cents": 5325, "total_cents": 47925}),
    ]:
        actual = order_total(items)
        assert isinstance(actual, dict), (
            f"order_total({items!r}) returned {type(actual).__name__}, not dict"
        )
        assert set(actual) == set(expected), (
            f"order_total({items!r}) keys are {sorted(actual)}, "
            f"expected {sorted(expected)}"
        )
        for value in actual.values():
            assert type(value) is int, (
                f"order_total({items!r}) contains {type(value).__name__}, not int"
            )
        assert actual == expected, (
            f"order_total({items!r}) is {actual}, expected {expected}"
        )

    for bad in [-1, True, False, 1.5, "100", None]:
        expect_value_error(lambda bad=bad: discount(bad),
                           f"discount_percent({bad!r})")
    for bad in [
        None, 5, "x", {}, (1, 2), [None], ["x"], [{}],
        [{"unit_cents": 1}], [{"quantity": 1}],
        [{"unit_cents": 1, "quantity": 1, "extra": 2}],
        [{"unit_cents": -1, "quantity": 1}],
        [{"unit_cents": 1, "quantity": -1}],
        [{"unit_cents": True, "quantity": 1}],
        [{"unit_cents": 1, "quantity": False}],
        [{"unit_cents": 1.0, "quantity": 1}],
        [{"unit_cents": 1, "quantity": 1.0}],
        [{"unit_cents": "1", "quantity": 1}],
        [{"unit_cents": 1, "quantity": "1"}],
        [{"unit_cents": 1, "quantity": 1}, {"unit_cents": -1, "quantity": 1}],
    ]:
        expect_value_error(lambda bad=bad: order_total(bad),
                           f"order_total({bad!r})")


def check_formatting(ctx):
    formatting = ctx.module("app.formatting")
    format_money = formatting.format_money

    for cents, expected in [
        (0, "$0.00"),
        (5, "$0.05"),
        (99, "$0.99"),
        (100, "$1.00"),
        (999, "$9.99"),
        (1000, "$10.00"),
        (123456, "$1,234.56"),
        (1234567, "$12,345.67"),
        (123456789, "$1,234,567.89"),
        (1000000, "$10,000.00"),
        (-5, "-$0.05"),
        (-100, "-$1.00"),
        (-123456, "-$1,234.56"),
    ]:
        actual = format_money(cents)
        assert type(actual) is str, (
            f"format_money({cents}) returned {type(actual).__name__}, not str"
        )
        assert actual == expected, (
            f"format_money({cents}) is {actual!r}, expected {expected!r}"
        )

    for bad in [None, 1.0, "100", True, False, [100]]:
        expect_value_error(lambda bad=bad: format_money(bad),
                           f"format_money({bad!r})")


def run_cli(ctx, stdin_text):
    return subprocess.run(
        [sys.executable, "-B", "run_report.py"],
        cwd=ctx.root,
        input=stdin_text,
        capture_output=True,
        text=True,
        timeout=30,
        check=False,
        env=dict(os.environ, PYTHONDONTWRITEBYTECODE="1"),
    )


def check_join(ctx):
    for stdin_text, expected in [
        ("[]",
         "Subtotal: $0.00\nDiscount (0%): $0.00\nTotal: $0.00\n"),
        ("[[9999, 1]]",
         "Subtotal: $99.99\nDiscount (0%): $0.00\nTotal: $99.99\n"),
        ("[[10000, 1]]",
         "Subtotal: $100.00\nDiscount (5%): $5.00\nTotal: $95.00\n"),
        ("[[10010, 1]]",
         "Subtotal: $100.10\nDiscount (5%): $5.01\nTotal: $95.09\n"),
        ("[[1250, 3], [9900, 5]]",
         "Subtotal: $532.50\nDiscount (10%): $53.25\nTotal: $479.25\n"),
        ("[[49999, 1]]",
         "Subtotal: $499.99\nDiscount (5%): $25.00\nTotal: $474.99\n"),
        ("[[50000, 1]]",
         "Subtotal: $500.00\nDiscount (10%): $50.00\nTotal: $450.00\n"),
        ("[[50005, 1]]",
         "Subtotal: $500.05\nDiscount (10%): $50.01\nTotal: $450.04\n"),
        ("[[99999, 1]]",
         "Subtotal: $999.99\nDiscount (10%): $100.00\nTotal: $899.99\n"),
        ("[[1000000, 1]]",
         "Subtotal: $10,000.00\nDiscount (10%): $1,000.00\nTotal: $9,000.00\n"),
    ]:
        result = run_cli(ctx, stdin_text)
        assert result.returncode == 0, (
            f"input {stdin_text!r} exited {result.returncode}; "
            f"stderr: {result.stderr.strip()}"
        )
        assert result.stdout == expected, (
            f"input {stdin_text!r} printed {result.stdout!r}, expected {expected!r}"
        )
        assert result.stderr == "", (
            f"input {stdin_text!r} wrote to stderr: {result.stderr!r}"
        )

    for stdin_text in ["[[-1, 1]]", "[[1, -1]]", "not json", '{"unit_cents": 1}']:
        result = run_cli(ctx, stdin_text)
        assert result.returncode == 2, (
            f"invalid input {stdin_text!r} exited {result.returncode}, expected 2"
        )
        assert result.stdout == "", (
            f"invalid input {stdin_text!r} printed to stdout: {result.stdout!r}"
        )
        assert result.stderr.strip(), (
            f"invalid input {stdin_text!r} produced no stderr message"
        )


CHECKS = (
    ("pricing", check_pricing),
    ("formatting", check_formatting),
    ("join", check_join),
)


def emit(args, root, records, scope_violations):
    failed = [record for record in records if record["status"] == "failed"]
    if args.json:
        print(json.dumps({
            "workspace": str(root),
            "ok": not failed,
            "checks": records,
            "scope_violations": scope_violations,
        }, indent=2))
    else:
        for record in records:
            if record["status"] == "passed":
                print(f"PASS {record['check']}")
            elif record["status"] == "failed":
                print(f"FAIL {record['check']}: {record['detail']}")
            else:
                print(f"SKIP {record['check']}: {record['detail']}")
        if scope_violations:
            print("scope violations:")
            for violation in scope_violations:
                print(f"  - {violation}")
        passed = sum(record["status"] == "passed" for record in records)
        print(f"{passed}/{len(records)} checks passed")
    return 1 if failed else 0


def refuse(args, message):
    if args.json:
        print(json.dumps({
            "ok": False,
            "error": message,
            "checks": [],
            "scope_violations": [],
        }, indent=2))
    else:
        print(message, file=sys.stderr)
    return 2


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("workspace", type=Path)
    parser.add_argument("--verbose", action="store_true",
                        help="print a traceback for each failed check")
    parser.add_argument("--json", action="store_true",
                        help="print one JSON result object instead of lines")
    args = parser.parse_args(argv)

    if sys.flags.optimize or not __debug__:
        return refuse(args, "assertions are disabled; run without -O")

    root = args.workspace.expanduser().resolve()
    if not root.is_dir():
        return refuse(args, f"workspace is not a directory: {root}")
    if not MANIFEST.is_file():
        return refuse(args, f"missing fixture manifest: {MANIFEST}")

    # Scope and the fixed integration files are checked before any workspace
    # module is imported. A failed check skips the remaining checks.
    violations = check_integrity(root)
    if violations:
        records = [{"check": "integrity", "status": "failed",
                    "detail": "; ".join(violations)}]
        records.extend(
            {"check": name, "status": "skipped", "detail": "integrity failed"}
            for name, _ in CHECKS
        )
        return emit(args, root, records, violations)

    records = [{"check": "integrity", "status": "passed", "detail": ""}]
    with workspace_cwd(root):
        ctx = Workspace(root)
        for name, check in CHECKS:
            try:
                check(ctx)
            except Exception as exc:
                records.append({"check": name, "status": "failed",
                                "detail": f"{type(exc).__name__}: {exc}"})
                if args.verbose:
                    traceback.print_exc()
            else:
                records.append({"check": name, "status": "passed", "detail": ""})
        violations = check_integrity(root)
    if violations:
        records[0].update(status="failed", detail="; ".join(violations))
    return emit(args, root, records, violations)


if __name__ == "__main__":
    raise SystemExit(main())
