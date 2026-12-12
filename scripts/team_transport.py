"""Standalone OpenCode 2.5.0 v2 transport for one isolated local service.

The module owns a disposable ``opencode serve`` process bound to loopback and
scoped to a caller-provided private project root. It speaks the v2 HTTP API
directly with HTTP Basic auth; no SDK and no third-party packages are used.

Usage::

    from pathlib import Path
    from team_transport import service

    with service(root) as client:
        state = client.create("ses_...", root)
        admission = client.prompt("ses_...", "Reply with exactly OK.")
        result = client.result("ses_...")
        client.delete("ses_...")

Every call is explicit. Nothing runs at import time.
"""

from __future__ import annotations

import base64
import contextlib
import http.client
import json
import os
import re
import secrets
import shutil
import signal
import socket
import stat as stat_module
import subprocess
import tempfile
import threading
import time
from pathlib import Path
from typing import Any, Iterator

MODEL = "opencode-go/deepseek-v4.1-flash"
PROVIDER, NAME = MODEL.split("/", 1)
OPENCODE_VERSION = "2.5.0"

_AGENT = "build"
_CONFIG_NAME = "opencode.json"
_RUN_DIR_NAME = ".metatron-transport"
_READY_TIMEOUT = 45.0
_RESULT_TIMEOUT = 180.0
_POLL_INTERVAL = 0.25
_HTTP_TIMEOUT = 30.0
_MAX_BODY = 8 * 1024 * 1024
_MESSAGE_LIMIT = 200
_SESSION_ID = re.compile(r"ses[A-Za-z0-9_.-]{0,124}")
_DENY = ({"action": "*", "resource": "*", "effect": "deny"},)
_OUTCOMES = {"succeeded": "completed", "failed": "failed", "interrupted": "stopped"}

__all__ = [
    "MODEL",
    "Client",
    "ProtocolError",
    "ResultError",
    "ServiceError",
    "TransportError",
    "service",
]


class TransportError(RuntimeError):
    """The local service could not complete an HTTP exchange."""


class ProtocolError(TransportError):
    """The service answered with a shape this v2.5.0 transport cannot trust."""


class ServiceError(RuntimeError):
    """The disposable service or its pinned catalog never became usable."""


class ResultError(RuntimeError):
    """The settled turn is not a clean, tool-free assistant result."""


# ---------------------------------------------------------------------------
# Private root and byte-identical config


def _prepare_service_root(root: Path) -> Path:
    raw = Path(root).expanduser()
    if not raw.is_absolute():
        raw = raw.absolute()
    try:
        info = os.lstat(raw)
    except FileNotFoundError:
        raise FileNotFoundError(f"service root does not exist: {raw}") from None
    if stat_module.S_ISLNK(info.st_mode):
        raise PermissionError("service root must not be a symbolic link")
    if not stat_module.S_ISDIR(info.st_mode):
        raise NotADirectoryError(f"service root is not a directory: {raw}")
    if info.st_mode & 0o077:
        raise PermissionError("service root must be private (mode 0700)")
    return raw.resolve()


def _prepare_session_root(root: Path, service_root: Path) -> Path:
    raw = Path(root).expanduser()
    if not raw.is_absolute():
        raw = raw.absolute()
    try:
        info = os.lstat(raw)
    except FileNotFoundError:
        raise FileNotFoundError(f"session root does not exist: {raw}") from None
    if stat_module.S_ISLNK(info.st_mode):
        raise PermissionError("session root must not be a symbolic link")
    if not stat_module.S_ISDIR(info.st_mode):
        raise NotADirectoryError(f"session root is not a directory: {raw}")
    resolved = raw.resolve()
    if resolved != service_root and service_root not in resolved.parents:
        raise ValueError("session root must be inside the service root")
    return resolved


def _config_bytes() -> bytes:
    deny = [dict(rule) for rule in _DENY]
    config = {
        "model": MODEL,
        "permissions": deny,
        "policies": [
            {"action": "provider.use", "resource": "*", "effect": "deny"},
            {"action": "provider.use", "resource": PROVIDER, "effect": "allow"},
            {"action": "tool.use", "resource": "*", "effect": "deny"},
            {"action": "skill.use", "resource": "*", "effect": "deny"},
            {"action": "mcp.use", "resource": "*", "effect": "deny"},
            {"action": "plugin.use", "resource": "*", "effect": "deny"},
            {"action": "websearch.use", "resource": "*", "effect": "deny"},
        ],
        "agents": {
            "build": {"model": MODEL, "permissions": [dict(rule) for rule in _DENY]},
            # No extra billed turn for titles, summaries or compaction.
            "title": {"model": MODEL, "disabled": True},
            "summary": {"model": MODEL, "disabled": True},
            "compaction": {"model": MODEL, "disabled": True},
        },
    }
    return (json.dumps(config, sort_keys=True, separators=(",", ":")) + "\n").encode("utf-8")


def _install_config(root: Path) -> Path:
    path = root / _CONFIG_NAME
    data = _config_bytes()
    for _ in range(3):
        try:
            info = os.lstat(path)
        except FileNotFoundError:
            try:
                fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
            except FileExistsError:
                continue
            try:
                os.write(fd, data)
                os.fsync(fd)
            finally:
                os.close(fd)
            return path
        if stat_module.S_ISLNK(info.st_mode) or not stat_module.S_ISREG(info.st_mode):
            raise PermissionError(f"refusing to replace a non-regular config: {path}")
        if path.read_bytes() != data:
            raise RuntimeError(
                f"refusing to overwrite a different OpenCode config at {path}; "
                "use a new private root"
            )
        os.chmod(path, 0o600)
        return path
    raise RuntimeError("could not install the OpenCode config")


def _make_run_dir(root: Path) -> Path:
    base = root / _RUN_DIR_NAME
    try:
        os.mkdir(base, mode=0o700)
    except FileExistsError:
        if base.is_symlink() or not base.is_dir():
            raise PermissionError(f"refusing to use a non-directory run area: {base}") from None
    os.chmod(base, 0o700)
    run = Path(tempfile.mkdtemp(prefix="run-", dir=base))
    os.chmod(run, 0o700)
    return run


# ---------------------------------------------------------------------------
# HTTP


class _Endpoint:
    def __init__(self, port: int, password: str) -> None:
        token = base64.b64encode(f"opencode:{password}".encode("utf-8")).decode("ascii")
        self._port = port
        self._authorization = "Basic " + token

    def call(
        self,
        method: str,
        path: str,
        body: dict[str, Any] | None = None,
        *,
        accept: tuple[int, ...] = (200,),
        timeout: float = _HTTP_TIMEOUT,
    ) -> tuple[int, Any]:
        payload = None
        headers = {"Authorization": self._authorization, "Accept": "application/json"}
        if body is not None:
            payload = json.dumps(body, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
            headers["Content-Type"] = "application/json"
        connection = http.client.HTTPConnection("127.0.0.1", self._port, timeout=timeout)
        try:
            connection.request(method, path, body=payload, headers=headers)
            response = connection.getresponse()
            status = response.status
            raw = response.read(_MAX_BODY + 1)
        finally:
            connection.close()
        if len(raw) > _MAX_BODY:
            raise ProtocolError("response body exceeded the transport limit")
        value: Any = None
        if raw:
            try:
                value = json.loads(raw)
            except (ValueError, UnicodeDecodeError):
                value = None
        if status not in accept:
            raise TransportError(f"{method} {path} returned HTTP {status}")
        return status, value


def _data(value: Any) -> Any:
    if not isinstance(value, dict) or "data" not in value:
        raise ProtocolError("expected a `data` envelope")
    return value["data"]


def _same_root(first: Any, second: Any) -> bool:
    try:
        return os.path.realpath(os.fspath(first)) == os.path.realpath(os.fspath(second))
    except (TypeError, ValueError):
        return False


def _validate_session_id(session: Any) -> str:
    if not isinstance(session, str):
        raise TypeError("session id must be a string")
    if _SESSION_ID.fullmatch(session) is None:
        raise ValueError("session id must start with `ses` and use only safe characters")
    return session


def _session_path(session: str) -> str:
    return "/api/session/" + session


def _is_target_model(value: Any) -> bool:
    return (
        isinstance(value, dict)
        and value.get("providerID") == PROVIDER
        and value.get("id") == NAME
        and value.get("variant") in (None, "default")
    )


def _model_ready(value: Any) -> bool:
    rows = value.get("data") if isinstance(value, dict) else None
    if not isinstance(rows, list):
        return False
    return any(
        isinstance(row, dict) and _is_target_model(row) and row.get("enabled") is True
        for row in rows
    )


def _agent_ready(value: Any) -> bool:
    rows = value.get("data") if isinstance(value, dict) else None
    if not isinstance(rows, list):
        return False
    return any(
        isinstance(row, dict) and row.get("id") == _AGENT and _is_target_model(row.get("model"))
        for row in rows
    )


def _wait_ready(endpoint: _Endpoint, process: subprocess.Popen[bytes]) -> None:
    deadline = time.monotonic() + _READY_TIMEOUT
    while time.monotonic() < deadline:
        if process.poll() is not None:
            raise ServiceError("the OpenCode service exited during startup")
        try:
            _, info = endpoint.call("GET", "/api/info", timeout=5.0)
            if not isinstance(info, dict) or info.get("version") != OPENCODE_VERSION:
                raise ProtocolError("the service did not report OpenCode 2.5.0")
            _, models = endpoint.call("GET", "/api/model", timeout=5.0)
            _, agents = endpoint.call("GET", "/api/agent", timeout=5.0)
            if _model_ready(models) and _agent_ready(agents):
                return
        except (TransportError, OSError):
            pass
        time.sleep(_POLL_INTERVAL)
    raise ServiceError(f"{MODEL} and the {_AGENT} agent were not ready")


def _free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def _stop_process(process: subprocess.Popen[bytes]) -> None:
    if process.poll() is not None:
        return
    try:
        os.killpg(process.pid, signal.SIGTERM)
    except ProcessLookupError:
        return
    try:
        process.wait(8)
    except subprocess.TimeoutExpired:
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        try:
            process.wait(5)
        except subprocess.TimeoutExpired:
            pass


# ---------------------------------------------------------------------------
# Normalised session state


def _stamp(clock: dict[str, Any], key: str) -> float | None:
    value = clock.get(key)
    if value is None:
        return None
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise ProtocolError(f"session clock `{key}` is not numeric")
    return float(value)


def _busy(clock: dict[str, Any]) -> bool:
    busy = _stamp(clock, "busy")
    idle = _stamp(clock, "idle")
    if busy is None:
        return False
    if idle is None:
        return True
    return busy > idle


def _settled(clock: dict[str, Any]) -> bool:
    idle = _stamp(clock, "idle")
    if idle is None:
        return False
    busy = _stamp(clock, "busy")
    return busy is None or idle >= busy


def _normalise_state(value: Any, session: str, root: Path) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise ProtocolError("session state is not an object")
    if value.get("id") != session:
        raise ProtocolError("session state echoed a different session")
    if not _is_target_model(value.get("model")):
        raise ProtocolError("session state did not echo the requested provider/model")
    location = value.get("location")
    if not isinstance(location, dict) or not isinstance(location.get("directory"), str):
        raise ProtocolError("session state has no location directory")
    if not _same_root(location["directory"], root):
        raise ProtocolError("session state echoed a different root")
    clock = value.get("time")
    if not isinstance(clock, dict):
        raise ProtocolError("session state has no clock")

    outcome: str | None = None
    reported = value.get("outcome")
    if reported is not None and _settled(clock):
        if not isinstance(reported, str) or reported not in _OUTCOMES:
            raise ProtocolError("session reported an unknown outcome")
        outcome = _OUTCOMES[reported]

    return {
        "session": session,
        "root": str(root),
        "provider": PROVIDER,
        "model": NAME,
        "busy": _busy(clock),
        "outcome": outcome,
    }


def _token_usage(value: Any) -> dict[str, int] | None:
    if not isinstance(value, dict):
        return None
    cache = value.get("cache")
    if not isinstance(cache, dict):
        return None
    counters: dict[str, int] = {}
    for key in ("input", "output", "reasoning"):
        number = value.get(key)
        if isinstance(number, bool) or not isinstance(number, int) or number < 0:
            return None
        counters[key] = number
    for key in ("read", "write"):
        number = cache.get(key)
        if isinstance(number, bool) or not isinstance(number, int) or number < 0:
            return None
        counters["cache_" + key] = number
    return counters


# ---------------------------------------------------------------------------
# Client


class _Owned:
    __slots__ = ("root", "lock", "prompted")

    def __init__(self, root: Path) -> None:
        self.root = root
        self.lock = threading.Lock()
        self.prompted = False


class Client:
    """A live client for one service root and its owned sessions only."""

    def __init__(self, endpoint: _Endpoint, root: Path) -> None:
        self._endpoint = endpoint
        self._root = root
        self._sessions: dict[str, _Owned] = {}
        self._guard = threading.RLock()
        self._closed = False

    def _owned(self, session: str) -> _Owned:
        _validate_session_id(session)
        with self._guard:
            if self._closed:
                raise RuntimeError("the OpenCode service is closed")
            owned = self._sessions.get(session)
        if owned is None:
            raise PermissionError("session is not owned by this client")
        return owned

    def create(self, session: str, root: Path) -> dict[str, Any]:
        """Create a fresh session in ``root`` and return its normalised state.

        The session id must not already exist: create is not a retry wrapper.
        A wildcard deny ruleset is installed at both session and service level.
        Concrete ``read``/``edit``/``shell``/``subagent`` decisions are checked
        before this method returns; any ``allow`` or ``ask`` is refused.
        """
        _validate_session_id(session)
        target_root = _prepare_session_root(root, self._root)

        with self._guard:
            if self._closed:
                raise RuntimeError("the OpenCode service is closed")
            if session in self._sessions:
                raise ValueError("session is already owned by this client")
            owned = _Owned(target_root)
            self._sessions[session] = owned

        path = _session_path(session)
        created = False
        try:
            with owned.lock:
                status, _ = self._endpoint.call("GET", path, accept=(200, 404))
                if status == 200:
                    raise FileExistsError("session already exists; create is fresh only")
                not_before = int(time.time() * 1000)
                _, response = self._endpoint.call(
                    "POST",
                    "/api/session",
                    {
                        "id": session,
                        "agent": _AGENT,
                        "model": {"id": NAME, "providerID": PROVIDER},
                        "location": {"directory": str(target_root)},
                        "permissions": [dict(rule) for rule in _DENY],
                    },
                )
                created = True
                data = _data(response)
                if not isinstance(data, dict):
                    raise ProtocolError("session create did not return an object")
                clock = data.get("time")
                if not isinstance(clock, dict):
                    raise ProtocolError("session create did not return a clock")
                created_at = clock.get("created")
                if isinstance(created_at, bool) or not isinstance(created_at, (int, float)):
                    raise ProtocolError("session create did not return a creation time")
                if created_at < not_before:
                    raise ProtocolError("session create returned a session older than the request")
                state = _normalise_state(data, session, target_root)
                self._check_denials(session)
                return state
        except BaseException:
            with self._guard:
                self._sessions.pop(session, None)
            if created:
                try:
                    self._endpoint.call("DELETE", path, accept=(200, 204, 404), timeout=5.0)
                except Exception:
                    pass
            raise

    def _check_denials(self, session: str) -> None:
        checks = (
            ("read", ["tracked.txt"]),
            ("edit", ["tracked.txt"]),
            ("shell", ["pwd"]),
            ("subagent", ["explore"]),
        )
        path = _session_path(session) + "/permission"
        for action, resources in checks:
            _, response = self._endpoint.call(
                "POST",
                path,
                {"agent": _AGENT, "action": action, "resources": resources},
            )
            decision = _data(response)
            if not isinstance(decision, dict) or not isinstance(decision.get("id"), str):
                raise ProtocolError("permission decision has no id")
            if decision.get("effect") != "deny":
                raise ProtocolError(f"{action} was not denied for the owned session")

    def state(self, session: str) -> dict[str, Any]:
        """Return the normalised host view of an owned session."""
        owned = self._owned(session)
        with owned.lock:
            _, response = self._endpoint.call("GET", _session_path(session))
            return _normalise_state(_data(response), session, owned.root)

    def prompt(self, session: str, text: str) -> str:
        """Admit exactly one prompt to an owned session and return its id."""
        if not isinstance(text, str) or not text:
            raise ValueError("prompt text must be a non-empty string")
        owned = self._owned(session)
        with owned.lock:
            if owned.prompted:
                raise RuntimeError("a prompt was already sent for this session")
            owned.prompted = True
            _, response = self._endpoint.call(
                "POST",
                _session_path(session) + "/prompt",
                {"text": text},
            )
            data = _data(response)
            if not isinstance(data, dict):
                raise ProtocolError("prompt admission did not return an object")
            admission = data.get("id")
            if not isinstance(admission, str) or not admission:
                raise ProtocolError("prompt admission has no id")
            echoed = data.get("sessionID")
            if echoed is not None and echoed != session:
                raise ProtocolError("prompt admission echoed a different session")
            return admission

    def result(self, session: str) -> dict[str, Any]:
        """Wait for a settled, succeeded, tool-free turn and return it.

        The assistant model must echo ``opencode-go/deepseek-v4.1-flash``, the
        message list must contain exactly one user message, no assistant tool
        part or message failure is allowed, and token counters are returned only
        when the host reported all five of them.
        """
        owned = self._owned(session)
        with owned.lock:
            if not owned.prompted:
                raise RuntimeError("no prompt was admitted for this session")

        deadline = time.monotonic() + _RESULT_TIMEOUT
        while True:
            state = self.state(session)
            if state["outcome"] is not None:
                break
            if time.monotonic() >= deadline:
                raise TimeoutError("the session did not reach a terminal outcome")
            time.sleep(_POLL_INTERVAL)
        if state["outcome"] != "completed":
            raise ResultError(f"the session ended as {state['outcome']}")

        _, response = self._endpoint.call(
            "GET",
            f"{_session_path(session)}/message?limit={_MESSAGE_LIMIT}&order=asc",
        )
        items = _data(response)
        if not isinstance(items, list):
            raise ProtocolError("message list did not return an array")
        messages = [item for item in items if isinstance(item, dict)]

        users = [item for item in messages if item.get("type") == "user"]
        if len(users) != 1:
            raise ResultError(f"expected exactly one user message, found {len(users)}")
        if any(item.get("type") == "shell" for item in messages):
            raise ResultError("the terminal turn contains a shell message")

        assistants = [item for item in messages if item.get("type") == "assistant"]
        if not assistants:
            raise ResultError("the terminal turn has no assistant message")

        texts: list[str] = []
        last: dict[str, Any] | None = None
        for message in assistants:
            message_id = message.get("id")
            if not isinstance(message_id, str) or not message_id:
                raise ProtocolError("assistant message has no id")
            if not _is_target_model(message.get("model")):
                raise ProtocolError("assistant message did not echo the requested model")
            echoed = message.get("sessionID")
            if echoed is not None and echoed != session:
                raise ProtocolError("assistant message echoed a different session")
            if message.get("error") is not None:
                raise ResultError("the assistant message reported a failure")
            if message.get("finish") == "error":
                raise ResultError("the assistant message finished with an error")
            content = message.get("content")
            if not isinstance(content, list):
                raise ProtocolError("assistant message has no content list")
            for part in content:
                if not isinstance(part, dict):
                    raise ProtocolError("assistant content part is not an object")
                kind = part.get("type")
                if kind == "tool":
                    raise ResultError("the assistant message used a tool")
                if kind == "text":
                    text = part.get("text")
                    if not isinstance(text, str):
                        raise ProtocolError("assistant text part has no text")
                    texts.append(text)
            last = message

        if last is None or not texts:
            raise ResultError("the assistant message has no text")
        return {
            "text": "".join(texts),
            "tokens": _token_usage(last.get("tokens")),
            "model": MODEL,
            "message_id": last["id"],
        }

    def delete(self, session: str) -> None:
        """Delete an owned session. A 404 means it is already gone."""
        owned = self._owned(session)
        with owned.lock:
            self._endpoint.call(
                "DELETE",
                _session_path(session),
                accept=(200, 204, 404),
            )
        with self._guard:
            self._sessions.pop(session, None)

    def _shutdown(self) -> None:
        with self._guard:
            if self._closed:
                return
            self._closed = True
            owned = list(self._sessions.items())
            self._sessions.clear()
        for session, _ in owned:
            try:
                self._endpoint.call(
                    "POST",
                    _session_path(session) + "/interrupt",
                    None,
                    accept=(200, 204),
                    timeout=5.0,
                )
            except Exception:
                pass
            try:
                self._endpoint.call(
                    "DELETE",
                    _session_path(session),
                    accept=(200, 204, 404),
                    timeout=5.0,
                )
            except Exception:
                pass


# ---------------------------------------------------------------------------
# Service context manager


class _Service:
    def __init__(self, root: Path) -> None:
        self._root = _prepare_service_root(root)
        _install_config(self._root)
        self._run_dir = _make_run_dir(self._root)
        self._password = secrets.token_urlsafe(32)
        self._port = _free_port()
        self._process: subprocess.Popen[bytes] | None = None
        self._client: Client | None = None

    def start(self) -> Client:
        executable = shutil.which("opencode")
        if executable is None:
            raise ServiceError("opencode is not on PATH")
        environment = os.environ.copy()
        for key in (
            "OPENCODE_CONFIG",
            "OPENCODE_CONFIG_CONTENT",
            "OPENCODE_CONFIG_D",
            "OPENCODE_CONFIG_PROJECT_D",
        ):
            environment.pop(key, None)
        environment["OPENCODE_SERVER_PASSWORD"] = self._password
        environment["TMPDIR"] = str(self._run_dir)
        self._process = subprocess.Popen(
            [executable, "serve", "--hostname", "127.0.0.1", "--port", str(self._port)],
            cwd=str(self._root),
            env=environment,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            start_new_session=True,
        )
        endpoint = _Endpoint(self._port, self._password)
        try:
            _wait_ready(endpoint, self._process)
        except BaseException:
            self.stop()
            raise
        self._client = Client(endpoint, self._root)
        return self._client

    def stop(self) -> None:
        if self._client is not None:
            self._client._shutdown()
            self._client = None
        if self._process is not None:
            _stop_process(self._process)
            self._process = None
        if self._run_dir is not None:
            shutil.rmtree(self._run_dir, ignore_errors=True)
            self._run_dir = None


@contextlib.contextmanager
def service(root: Path) -> Iterator[Client]:
    """Run one loopback OpenCode service scoped to ``root`` and yield a client."""
    runner = _Service(root)
    try:
        yield runner.start()
    finally:
        runner.stop()
