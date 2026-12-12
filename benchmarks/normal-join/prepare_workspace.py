#!/usr/bin/env python3
"""Create one isolated workspace from the pinned starter snapshot.

Usage:
    python3 prepare_workspace.py --dest /tmp/normal-join-trial-1

The destination must not exist and must be outside the Metatron repository.
The printed tree digest identifies the exact starting snapshot for the trial.
"""

import argparse
import hashlib
import json
import shutil
import sys
from pathlib import Path


FIXTURE = Path(__file__).resolve().parent
STARTER = FIXTURE / "task" / "starter"
REPO = FIXTURE.parents[1]
IGNORE = ("__pycache__", "*.pyc")


def tree_digest(root):
    digest = hashlib.sha256()
    files = sorted(
        path for path in root.rglob("*")
        if path.is_file() and "__pycache__" not in path.parts
        and path.suffix != ".pyc"
    )
    for path in files:
        rel = path.relative_to(root).as_posix()
        digest.update(rel.encode("utf-8"))
        digest.update(b"\0")
        digest.update(path.read_bytes())
        digest.update(b"\0")
    return digest.hexdigest(), len(files)


def is_within(path, parent):
    try:
        path.relative_to(parent)
    except ValueError:
        return False
    return True


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dest", required=True, type=Path)
    args = parser.parse_args(argv)

    dest = args.dest.expanduser().resolve()
    if dest.exists():
        print(f"destination already exists: {dest}", file=sys.stderr)
        return 1
    if is_within(dest, REPO):
        print(f"destination must be outside the Metatron repository: {dest}",
              file=sys.stderr)
        return 1
    if not STARTER.is_dir():
        print(f"missing starter snapshot: {STARTER}", file=sys.stderr)
        return 1

    shutil.copytree(STARTER, dest, ignore=shutil.ignore_patterns(*IGNORE))
    digest, count = tree_digest(dest)
    print(json.dumps({
        "workspace": str(dest),
        "tree_sha256": digest,
        "files": count,
    }, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
