#!/usr/bin/env python3
"""Exercise the compiled Community observer on a Linux pseudo-terminal."""

import os
from pathlib import Path
import pty
import select
import subprocess
import sys
import tempfile
import termios
import time


def until(fd, text):
    deadline = time.monotonic() + 8
    data = b""
    while text not in data:
        left = deadline - time.monotonic()
        if left <= 0 or not select.select([fd], [], [], left)[0]:
            raise RuntimeError(f"expected {text!r}, received {data[-256:]!r}")
        data += os.read(fd, 8192)


def check(binary, root):
    source = root / "source"
    assigned = root / "assigned"
    state = root / "state"
    state.mkdir(mode=0o700)
    subprocess.run(["git", "init", "-q", source], check=True)

    def git(*args):
        return subprocess.check_output(["git", *args], cwd=source, text=True).strip()

    git("-c", "user.name=Test", "-c", "user.email=test@example.invalid",
        "commit", "--allow-empty", "-qm", "base")
    git("worktree", "add", "-q", "--detach", assigned, "HEAD")
    flags = ["--source", source, "--repo", assigned, "--baseline", git("rev-parse", "HEAD"),
             "--state", state, "--run-id", "terminal-test"]
    plan = Path(__file__).resolve().parents[1] / "metatron/examples/feature.json"
    subprocess.check_output([binary, "init", plan, *flags])
    checkpoint = state / "checkpoint.json"
    before = checkpoint.read_bytes()
    master, slave = pty.openpty()
    try:
        saved = termios.tcgetattr(slave)
        termios.tcsetwinsize(slave, (20, 80))
        proc = subprocess.Popen([binary, "tui", *flags], stdin=slave, stdout=slave)
        try:
            until(master, b"Needs: []")
            os.write(master, b"j")
            until(master, b'Needs: ["R1"]')
            termios.tcsetwinsize(slave, (3, 22))
            until(master, b"q quit")
            termios.tcsetwinsize(slave, (10, 80))
            until(master, b'Needs: ["R1"]')
            os.write(master, b"k")
            until(master, b"Needs: []")
            os.write(master, b"r")
            until(master, b"METATRON")
            os.write(master, b"jkq")
            if proc.wait(timeout=5) != 0:
                raise RuntimeError("terminal did not exit cleanly")
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
        if saved != termios.tcgetattr(slave) or before != checkpoint.read_bytes():
            raise RuntimeError("observer changed terminal settings or ledger bytes")
    finally:
        os.close(master)
        os.close(slave)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        os.environ.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL="/dev/null")
        check(Path(sys.argv[1]).resolve(), Path(tmp))
    print("ok: navigation, resize, reload, quit, terminal restoration and unchanged ledger")
