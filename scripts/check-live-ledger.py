"""Opt-in, single-prompt OpenCode 2.5.0 ledger probe. No model fallback."""

import argparse
import base64
import json
import os
from pathlib import Path
import secrets
import signal
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.request


MODEL = "opencode-go/deepseek-v4.1-flash"
PROVIDER, NAME = MODEL.split("/")
CONFIG = {
    "model": MODEL,
    "permissions": [{"action": "*", "resource": "*", "effect": "deny"}],
    "policies": [
        {"action": "provider.use", "resource": "*", "effect": "deny"},
        {"action": "provider.use", "resource": PROVIDER, "effect": "allow"},
        {"action": "tool.use", "resource": "*", "effect": "deny"},
    ],
    "agents": {k: {"model": MODEL} for k in ("build", "title", "summary", "compaction")},
}


def matches(model):
    return (model.get("providerID"), model.get("id")) == (PROVIDER, NAME)


def wait_ready(server, port, password):
    auth = base64.b64encode(f"opencode:{password}".encode()).decode()
    client = urllib.request.build_opener(urllib.request.ProxyHandler({}))

    def rows(resource):
        request = urllib.request.Request(
            f"http://127.0.0.1:{port}/api/{resource}",
            headers={"Authorization": "Basic " + auth},
        )
        with client.open(request, timeout=5) as response:
            return json.load(response)["data"]

    # Discovery may return a populated model catalogue before agents are ready.
    deadline = time.monotonic() + 45
    while time.monotonic() < deadline:
        if server.poll() is not None:
            raise SystemExit("Disposable OpenCode service exited during startup.")
        try:
            if any(matches(m) and m.get("enabled") is True for m in rows("model")) and any(
                a.get("id") == "build" and matches(a.get("model") or {}) for a in rows("agent")
            ):
                return
        except (urllib.error.URLError, TimeoutError):
            pass
        time.sleep(0.5)
    raise SystemExit("Model and build agent were not ready. No prompt submitted.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--allow-paid-turn", choices=[MODEL], help="Submit one prompt (default: check readiness only).")
    parser.add_argument("--interrupt", action="store_true", help="Reopen while busy, interrupt and reconcile the same attempt.")
    args = parser.parse_args()
    if args.interrupt and not args.allow_paid_turn:
        parser.error("--interrupt requires --allow-paid-turn MODEL")
    with tempfile.TemporaryDirectory(prefix="metatron-ledger-") as root:
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        password = secrets.token_urlsafe(32)
        env = dict(os.environ, TMPDIR=root, METATRON_LIVE_PORT=str(port),
                   METATRON_LIVE_MODEL=MODEL, OPENCODE_SERVER_PASSWORD=password)
        env.pop("OPENCODE_CONFIG_CONTENT", None)
        Path(root, "opencode.json").write_text(json.dumps(CONFIG), encoding="utf-8")
        with subprocess.Popen(
            ["opencode", "serve", "--hostname", "127.0.0.1", "--port", str(port)],
            cwd=root, env=env, start_new_session=True, stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        ) as server:
            try:
                wait_ready(server, port, password)
                if not args.allow_paid_turn:
                    print(f"{MODEL} and build agent ready. No prompt submitted.")
                    return
                test = "live::interrupt_restart" if args.interrupt else "live::routed_restart"
                subprocess.run([
                    "cargo", "test", "--locked", "--offline", "-j", "2", "-p",
                    "metatron-cli", "--test", "entry", test,
                    "--", "--ignored", "--exact", "--nocapture",
                ], env=env, cwd=Path(__file__).resolve().parents[1], check=True, timeout=210)
            finally:
                if server.poll() is None:
                    os.killpg(server.pid, signal.SIGTERM)
                    try:
                        server.wait(8)
                    except subprocess.TimeoutExpired:
                        os.killpg(server.pid, signal.SIGKILL)


if __name__ == "__main__":
    main()
