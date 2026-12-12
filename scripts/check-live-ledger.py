"""Opt-in OpenCode 2.5.0 ledger probes. No model fallback."""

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


def wait_ready(server, port, password, target=MODEL):
    def matches(model):
        return (model.get("providerID"), model.get("id")) == tuple(target.split("/"))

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
                return rows
        except (urllib.error.URLError, TimeoutError):
            pass
        time.sleep(0.5)
    raise SystemExit("Model and build agent were not ready. No prompt submitted.")


def stop_service(server):
    if server.poll() is None:
        os.killpg(server.pid, signal.SIGTERM)
        try:
            server.wait(8)
        except subprocess.TimeoutExpired:
            os.killpg(server.pid, signal.SIGKILL)
            server.wait(5)


def start_service(root, env):
    return subprocess.Popen(
        ["opencode", "serve", "--hostname", "127.0.0.1", "--port", env["METATRON_LIVE_PORT"]],
        cwd=root, env=env, start_new_session=True, stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )


def check_ledger(server, root, env, test):
    command = [
        "cargo", "test", "--locked", "--offline", "-j", "2", "-p",
        "metatron-cli", "--test", "entry", test,
        "--", "--ignored", "--exact", "--nocapture",
    ]
    repo = Path(__file__).resolve().parents[1]
    crash = test == "live::service_loss"
    if not crash and test != "live::session_loss":
        subprocess.run(command, env=env, cwd=repo, check=True, timeout=210)
        return
    control = Path(root, "control")
    control.mkdir(mode=0o700)
    env["METATRON_LOSS_CONTROL"] = str(control)
    with subprocess.Popen(command, cwd=repo, env=env, start_new_session=True) as child:
        deadline = time.monotonic() + 210
        def wait_for(request):
            while not (control / request).exists():
                if child.poll() is not None or time.monotonic() >= deadline:
                    raise SystemExit(f"Loss probe did not reach the service {request} request.")
                time.sleep(0.02)

        restarted = None
        try:
            wait_for("stop")
            if crash:
                if server.poll() is not None:
                    raise SystemExit("The disposable service already exited.")
                os.killpg(server.pid, signal.SIGKILL)
                server.wait(5)
            else:
                stop_service(server)
            (control / "stopped").touch()
            if crash:
                wait_for("restart")
                restarted = start_service(root, env)
                wait_ready(restarted, int(env["METATRON_LIVE_PORT"]), env["OPENCODE_SERVER_PASSWORD"])
                (control / "ready").touch()
            if child.wait(30) != 0:
                raise SystemExit("Loss probe failed after service shutdown.")
        finally:
            if child.poll() is None:
                os.killpg(child.pid, signal.SIGKILL)
            if restarted is not None:
                stop_service(restarted)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--allow-paid-turn", choices=[MODEL], help="Submit one prompt (default: check readiness only).")
    mode.add_argument("--allow-paid-pair", choices=[MODEL], help="Submit one prompt in each of two linked worktrees.")
    mode.add_argument("--session-loss", action="store_true", help="Delete an idle session and stop its service without prompting.")
    mode.add_argument("--permissions", action="store_true", help="Evaluate concrete session decisions without submitting a prompt.")
    disruption = parser.add_mutually_exclusive_group()
    disruption.add_argument("--interrupt", action="store_true", help="Reopen while busy, interrupt and reconcile the same attempt.")
    disruption.add_argument("--service-loss", action="store_true", help="Stop the disposable service while busy, check the offline ledger and restart it.")
    args = parser.parse_args()
    if args.interrupt and not args.allow_paid_turn:
        parser.error("--interrupt requires --allow-paid-turn MODEL")
    if args.service_loss and not args.allow_paid_turn:
        parser.error("--service-loss requires --allow-paid-turn MODEL")
    with tempfile.TemporaryDirectory(prefix="metatron-ledger-") as root:
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        password = secrets.token_urlsafe(32)
        env = dict(os.environ, TMPDIR=root, METATRON_LIVE_PORT=str(port),
                   OPENCODE_SERVER_PASSWORD=password)
        env.pop("METATRON_LIVE_MODEL", None)
        env.pop("METATRON_LIVE_PAIR", None)
        env.pop("OPENCODE_CONFIG_CONTENT", None)
        config = dict(CONFIG)
        if args.permissions:
            # The transport probes intentionally hard-deny even permitted tools.
            config["policies"] = [
                *CONFIG["policies"],
                {"action": "tool.use", "resource": "read:tracked.txt", "effect": "allow"},
                {"action": "tool.use", "resource": "edit:tracked.txt", "effect": "allow"},
            ]
        Path(root, "opencode.json").write_text(json.dumps(config), encoding="utf-8")
        with start_service(root, env) as server:
            try:
                wait_ready(server, port, password)
                if args.session_loss:
                    check_ledger(server, root, env, "live::session_loss")
                    return
                if args.permissions:
                    check_ledger(server, root, env, "live::permission_matrix")
                    return
                if args.allow_paid_pair:
                    env["METATRON_LIVE_MODEL"] = MODEL
                    env["METATRON_LIVE_PAIR"] = MODEL
                    check_ledger(server, root, env, "live::overlapping_workers")
                    return
                if not args.allow_paid_turn:
                    print(f"{MODEL} and build agent ready. No prompt submitted.")
                    return
                test = "live::interrupt_restart" if args.interrupt else "live::routed_restart"
                if args.service_loss:
                    test = "live::service_loss"
                env["METATRON_LIVE_MODEL"] = MODEL
                check_ledger(server, root, env, test)
            finally:
                stop_service(server)


if __name__ == "__main__":
    main()
