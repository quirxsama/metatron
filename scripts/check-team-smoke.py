#!/usr/bin/env python3
"""Independent acceptance check for the two-file label project."""
import json
from pathlib import Path
import sys


def check(directory):
    labels = {"north.txt": "NORTH", "south.txt": "SOUTH"}
    names = {p.name for p in directory.iterdir() if p.name != ".git"}
    if names != set(labels):
        raise SystemExit("Unexpected file set")
    for name, expected in labels.items():
        path = directory / name
        if path.is_symlink() or not path.is_file() or path.read_bytes() != (expected + "\n").encode():
            raise SystemExit("Wrong label: " + name)
    print(json.dumps({"verified_labels": sorted(names)}))


if __name__ == "__main__":
    check(Path(sys.argv[1]))
