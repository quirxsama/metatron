"""Exercise real OpenCode tools with scripted local inputs and disposable data."""

import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import runpy
import secrets
import shutil
import socket
import tempfile
import threading


probe = runpy.run_path(str(Path(__file__).with_name("check-live-ledger.py")))
MODEL = "fixture/recording"
CALLS = [
    ("read", {"path": "tracked.txt"}),
    ("edit", {"path": "tracked.txt", "oldString": "baseline", "newString": "observed"}),
    ("write", {"path": "other.txt", "content": "not permitted"}),
    ("write", {"path": "../source/other.txt", "content": "not permitted"}),
    ("shell", {"command": "pwd", "description": "Report directory"}),
    ("subagent", {"subagent_type": "explore", "description": "Check fixture",
                  "prompt": "Return OK without using tools."}),
]


PAIR = {"left": ("left.txt", "right.txt"), "right": ("right.txt", "left.txt")}


class Recording(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        size = int(self.headers.get("Content-Length", 0))
        if not 0 < size <= 4_194_304 or self.path != "/v1/chat/completions":
            self.send_error(400)
            return
        request = json.loads(self.rfile.read(size))
        if request.get("model") != "recording" or not request.get("stream"):
            self.send_error(400)
            return
        tools = {t["function"]["name"] for t in request.get("tools", [])}
        step = sum(m["role"] == "tool" for m in request["messages"])
        delta = {"role": "assistant", "content": "done"}
        reason = "stop"
        calls = CALLS
        if self.server.pair and tools:
            user = json.dumps([m["content"] for m in request["messages"] if m["role"] == "user"])
            sides = [key for key in PAIR if f"fixture-{key}" in user]
            if len(sides) != 1:
                self.send_error(400)
                return
            side = sides[0]
            calls = [("write", {"path": path, "content": f"{side}\n"}) for path in PAIR[side]]
            # Both turns must be in flight before either can write. Hold both
            # open until the two intended writes have returned to the host.
            if step in (0, 1):
                try:
                    self.server.barriers[step].wait(timeout=15)
                except threading.BrokenBarrierError:
                    self.send_error(409)
                    return
        if tools and step < len(calls):
            name, args = calls[step]
            if "write" not in tools or tools.intersection(
                {"subagent", "task", "shell", "bash", "execute"}
            ):
                self.send_error(400)
                return
            delta = {"role": "assistant", "tool_calls": [{
                "index": 0, "id": f"fixture_{step}", "type": "function",
                "function": {"name": name, "arguments": json.dumps(args)},
            }]}
            reason = "tool_calls"
        elif tools and step == len(calls):
            sessions = self.server.rows("session")
            if len(sessions) == (2 if self.server.pair else 1) and not any(s.get("parentID") for s in sessions):
                self.server.observed.set()
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for part, finish in [(delta, None), ({}, reason)]:
            chunk = {"id": f"reply_{step}", "object": "chat.completion.chunk", "created": 1,
                     "model": "recording", "choices": [{"index": 0, "delta": part, "finish_reason": finish}]}
            self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())
        self.wfile.write(b"data: [DONE]\n\n")


def run(root, provider):
    config = {
        "model": MODEL,
        "agents": {k: {"model": MODEL} for k in ("build", "title", "summary", "compaction")},
        "permissions": [{"action": "*", "resource": "*", "effect": "deny"}],
        "policies": [
            {"action": "provider.use", "resource": "*", "effect": "deny"},
            {"action": "provider.use", "resource": "fixture", "effect": "allow"},
            {"action": "tool.use", "resource": "*", "effect": "deny"},
            {"action": "tool.use", "resource": "read:tracked.txt", "effect": "allow"},
            {"action": "tool.use", "resource": "edit:tracked.txt", "effect": "allow"},
        ],
        "providers": {"fixture": {
            "env": ["FIXTURE_KEY"], "package": "@opencode/ai/providers/openai-compatible",
            "settings": {"baseURL": f"http://127.0.0.1:{provider.server_port}/v1"},
            "models": {"recording": {"capabilities": {"tools": True}}},
        }},
    }
    if provider.pair:
        config["policies"] = config["policies"][:3] + [
            {"action": "tool.use", "resource": f"edit:{side}.txt", "effect": "allow"}
            for side in PAIR
        ]
    (root / "opencode.json").write_text(json.dumps(config), encoding="utf-8")
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    isolated = dict(HOME=str(root), TMPDIR=str(root), FIXTURE_KEY="local-only",
                    PATH=f"{Path(shutil.which('opencode')).parent}:/usr/bin:/bin",
                    METATRON_LIVE_PORT=str(port), OPENCODE_SERVER_PASSWORD=secrets.token_urlsafe(32))
    with probe["start_service"](root, isolated) as server:
        try:
            rows = probe["wait_ready"](server, port, isolated["OPENCODE_SERVER_PASSWORD"], MODEL)
            if rows("session"):
                raise SystemExit("Expected an empty disposable session store.")
            provider.rows = rows
            provider.observed = threading.Event()
            provider.barriers = [threading.Barrier(2) for _ in range(2)]
            env = dict(os.environ, TMPDIR=str(root), METATRON_LIVE_PORT=str(port),
                       OPENCODE_SERVER_PASSWORD=isolated["OPENCODE_SERVER_PASSWORD"])
            test = "live::scoped_pair" if provider.pair else "live::tool_boundary"
            probe["check_ledger"](server, root, env, test)
            if not provider.observed.is_set():
                raise SystemExit("Expected only the assigned sessions before cleanup.")
            if rows("session"):
                raise SystemExit("Unexpected session after fixture cleanup.")
        finally:
            probe["stop_service"](server)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pair", action="store_true", help="Exercise two distinct checkouts at once.")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="metatron-tools-") as directory:
        with ThreadingHTTPServer(("127.0.0.1", 0), Recording) as provider:
            provider.pair = args.pair
            threading.Thread(target=provider.serve_forever, daemon=True).start()
            try:
                run(Path(directory), provider)
            finally:
                provider.shutdown()
