#!/usr/bin/env python3
"""VISE DevBridge MCP stdio server (zero external dependencies, Python 3.10+).

Connects Model Context Protocol (MCP) clients (Antigravity, Claude Code, Codex,
Cursor, Windsurf, and other stdio JSON-RPC 2.0 hosts) to a running VI + VISE
session over the loopback-only VISE DevBridge HTTP API.

Environment variables:
  VISE_DEV_BRIDGE_URL       Explicit base URL; overrides discovery.
  VISE_DEV_BRIDGE_PORT      Explicit fallback port when URL is unset.
  VISE_DEV_BRIDGE_TOKEN     Optional bearer token override (otherwise read from devbridge.json).
  VISE_GAME_DIR             PengVIn mods/game directory for port-file discovery & crash logs.
  VISE_DEV_BRIDGE_PORT_FILE Explicit path to VISE's devbridge.json discovery file.
"""

from __future__ import annotations

import argparse
import base64
import dataclasses
import io
import json
import os
import pathlib
import re
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import urllib.error
import urllib.parse
import urllib.request
from datetime import datetime, timezone
from typing import Any, BinaryIO, Callable, Optional

SERVER_NAME = "vise-mcp"
SERVER_VERSION = "1.0.0"
DEFAULT_PORT = 19660
DEFAULT_URL = f"http://127.0.0.1:{DEFAULT_PORT}"
DEFAULT_TIMEOUT_S = 5.0
PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"

SUPPORTED_PROTOCOL_VERSIONS = (
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
)
DEFAULT_PROTOCOL_VERSION = "2024-11-05"

VALID_LOG_LEVELS = ("trace", "debug", "info", "warn", "error")
VALID_PERF_SORTS = ("max_us", "p95_us", "avg_us", "hitch_count")

# Known Windows NTSTATUS / SEH exception codes and POSIX signals.
EXCEPTION_CODE_NAMES: dict[str, str] = {
    "0xC0000005": "EXCEPTION_ACCESS_VIOLATION",
    "0xC0000006": "EXCEPTION_IN_PAGE_ERROR",
    "0xC000001D": "EXCEPTION_ILLEGAL_INSTRUCTION",
    "0xC000008C": "EXCEPTION_ARRAY_BOUNDS_EXCEEDED",
    "0xC000008D": "EXCEPTION_FLT_DENORMAL_OPERAND",
    "0xC000008E": "EXCEPTION_FLT_DIVIDE_BY_ZERO",
    "0xC0000090": "EXCEPTION_FLT_INVALID_OPERATION",
    "0xC0000091": "EXCEPTION_FLT_OVERFLOW",
    "0xC0000094": "EXCEPTION_INT_DIVIDE_BY_ZERO",
    "0xC0000095": "EXCEPTION_INT_OVERFLOW",
    "0xC0000096": "EXCEPTION_PRIV_INSTRUCTION",
    "0xC00000FD": "EXCEPTION_STACK_OVERFLOW",
    "0xC0000409": "STATUS_STACK_BUFFER_OVERRUN",
    "0xE06D7363": "MSVC_CPP_EXCEPTION",
    "0x80000003": "EXCEPTION_BREAKPOINT",
    "0x80000004": "EXCEPTION_SINGLE_STEP",
    "0x80000002": "EXCEPTION_DATATYPE_MISALIGNMENT",
}


# ---------------------------------------------------------------------------
# Configuration & Exceptions
# ---------------------------------------------------------------------------


def _pid_alive(pid: int) -> bool:
    if pid <= 0:
        return False
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    except OSError:
        return False
    return True


def _pid_in_different_netns(pid: int) -> bool:
    """Return True when a live game PID has its own Linux network namespace."""
    if pid <= 0 or os.name != "posix" or not os.path.isdir("/proc"):
        return False
    try:
        own = os.stat("/proc/self/ns/net")
        game = os.stat(f"/proc/{pid}/ns/net")
    except OSError:
        return False
    return (own.st_dev, own.st_ino) != (game.st_dev, game.st_ino)


def _urlopen_no_proxy(request: urllib.request.Request, timeout: float):
    """Open loopback DevBridge requests without honoring http_proxy/https_proxy."""
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    return opener.open(request, timeout=timeout)


def discover_port_file(game_dir: Optional[str] = None) -> Optional[dict[str, Any]]:
    """Find and read VISE's devbridge.json discovery file, ignoring stale files.

    PengVIn package ids are folder names (for example `.pengvin/data/pengvin-vise-mod-fork/`),
    so look in every mod data directory as well as the legacy `vise` path.
    """
    candidates: list[pathlib.Path] = []
    env_file = os.environ.get("VISE_DEV_BRIDGE_PORT_FILE", "").strip()
    if env_file:
        candidates.append(pathlib.Path(env_file))
    bases: list[pathlib.Path] = []
    if game_dir and game_dir.strip():
        bases.append(pathlib.Path(game_dir.strip()))
    env_dir = os.environ.get("VISE_GAME_DIR", "").strip()
    if env_dir:
        bases.append(pathlib.Path(env_dir))
    bases.extend(discover_game_dirs(None))
    seen_bases: set[str] = set()
    for base in bases:
        try:
            key_base = str(base.expanduser().resolve())
        except OSError:
            key_base = str(base)
        if key_base in seen_bases:
            continue
        seen_bases.add(key_base)
        roots = [base / ".pengvin" / "data", base / "pengvin" / "data", base / "data"]
        for root in roots:
            try:
                if root.is_dir():
                    for data_dir in sorted(root.iterdir(), key=lambda p: p.name):
                        if data_dir.is_dir():
                            candidates.append(data_dir / "devbridge.json")
            except OSError:
                pass
        candidates.extend(
            [
                base / ".pengvin/data/vise/devbridge.json",
                base / "pengvin/data/vise/devbridge.json",
                base / "data/vise/devbridge.json",
            ]
        )
    # Prefer the most recently written discovery file (multiple mods could write one).
    try:
        candidates.sort(key=lambda p: p.stat().st_mtime if p.is_file() else 0.0, reverse=True)
    except OSError:
        pass
    seen: set[str] = set()
    for path in candidates:
        key = str(path)
        if key in seen:
            continue
        seen.add(key)
        try:
            if not path.is_file():
                continue
            data = json.loads(path.read_text(encoding="utf-8", errors="replace"))
        except (OSError, json.JSONDecodeError):
            continue
        if not isinstance(data, dict):
            continue
        port = data.get("port")
        if not isinstance(port, int) or not (1024 <= port <= 65535):
            continue
        pid = data.get("pid")
        if isinstance(pid, int) and not _pid_alive(pid):
            continue
        data = dict(data)
        data["_path"] = str(path)
        return data
    return None


def resolve_default_url(game_dir: Optional[str] = None) -> str:
    """Resolve DevBridge base URL: explicit env URL > env port > port file > default."""
    env_url = os.environ.get("VISE_DEV_BRIDGE_URL", "").strip()
    if env_url:
        return env_url.rstrip("/")
    env_port = os.environ.get("VISE_DEV_BRIDGE_PORT", "").strip()
    if env_port.isdigit():
        return f"http://127.0.0.1:{env_port}"
    discovered = discover_port_file(game_dir)
    if discovered:
        return f"http://127.0.0.1:{int(discovered['port'])}"
    return DEFAULT_URL


def resolve_default_token(game_dir: Optional[str] = None) -> str:
    """Resolve DevBridge bearer token: explicit env override, else devbridge.json."""
    env_token = os.environ.get("VISE_DEV_BRIDGE_TOKEN", "").strip()
    if env_token:
        return env_token
    discovered = discover_port_file(game_dir)
    if discovered:
        token = discovered.get("token")
        if isinstance(token, str) and token.strip():
            return token.strip()
    return ""


class DevBridgeError(RuntimeError):
    """Base error raised when communicating with VISE DevBridge."""


class DevBridgeOfflineError(DevBridgeError):
    """Raised when the DevBridge loopback server is unreachable."""


class DevBridgeTransportError(DevBridgeOfflineError):
    """Raised when nsenter/transport cannot carry a request to the game namespace."""


class DevBridgeTimeoutError(DevBridgeError):
    """Raised when DevBridge was reached but did not answer before the timeout."""


class DevBridgeAuthError(DevBridgeError):
    """Raised when DevBridge rejects authentication (HTTP 401/403)."""


class DevBridgeHttpError(DevBridgeError):
    """Raised on non-2xx HTTP responses from DevBridge."""

    def __init__(
        self,
        status_code: int,
        message: str,
        payload: Optional[dict[str, Any]] = None,
    ) -> None:
        super().__init__(message)
        self.status_code = status_code
        self.payload = payload or {}


# ---------------------------------------------------------------------------
# PNG Utilities
# ---------------------------------------------------------------------------


def parse_png_dimensions(data: bytes) -> tuple[int, int]:
    """Extract (width, height) from a valid PNG byte buffer, or (0, 0)."""
    if len(data) < 24 or data[:8] != PNG_SIGNATURE:
        return 0, 0
    chunk_type = data[12:16]
    if chunk_type != b"IHDR":
        return 0, 0
    width, height = struct.unpack(">II", data[16:24])
    return int(width), int(height)


@dataclasses.dataclass(frozen=True)
class ScreenshotResult:
    """Captured live screenshot frame returned by GET /v1/screenshot."""

    png_bytes: bytes
    width: int
    height: int
    base64_data: str
    content_type: str = "image/png"
    backend: str = ""
    scope: str = ""
    crop: str = ""
    overlays_included: bool = False


# ---------------------------------------------------------------------------
# Shared DevBridge HTTP Client
# ---------------------------------------------------------------------------


class DevBridgeClient:
    """Zero-dependency HTTP client for the VISE DevBridge v1 loopback protocol."""

    def __init__(
        self,
        base_url: Optional[str] = None,
        token: Optional[str] = None,
        timeout: float = DEFAULT_TIMEOUT_S,
        game_dir: Optional[str] = None,
    ) -> None:
        self._explicit_url = base_url is not None
        self.game_dir = game_dir
        resolved_url = (base_url if base_url is not None else resolve_default_url(game_dir)).strip()
        if not resolved_url:
            resolved_url = DEFAULT_URL
        if "://" not in resolved_url:
            resolved_url = f"http://{resolved_url}"
        self.base_url = resolved_url.rstrip("/")
        env_token = os.environ.get("VISE_DEV_BRIDGE_TOKEN", "").strip()
        self._explicit_token = bool((token is not None and token.strip()) or env_token)
        if token is not None:
            self.token = token.strip()
        else:
            self.token = resolve_default_token(game_dir).strip()
        self.timeout = max(0.5, float(timeout))

    def _refresh_discovered_url(self) -> bool:
        changed = False
        if not self._explicit_url:
            new_url = resolve_default_url(self.game_dir)
            if new_url.rstrip("/") != self.base_url:
                self.base_url = new_url.rstrip("/")
                changed = True
        if not self._explicit_token:
            new_token = resolve_default_token(self.game_dir).strip()
            if new_token != self.token:
                self.token = new_token
                changed = True
        return changed

    def _headers(self, extra: Optional[dict[str, str]] = None) -> dict[str, str]:
        headers: dict[str, str] = {
            "User-Agent": f"{SERVER_NAME}/{SERVER_VERSION}",
            "Accept": "application/json, image/png;q=0.9, */*;q=0.5",
        }
        if self.token:
            headers["Authorization"] = f"Bearer {self.token}"
        if extra:
            headers.update(extra)
        return headers

    def _peer_pid(self) -> Optional[int]:
        data = discover_port_file(self.game_dir)
        pid = data.get("pid") if isinstance(data, dict) else None
        return pid if isinstance(pid, int) and pid > 0 and _pid_alive(pid) else None

    def _listener_on_host(self) -> bool:
        """True when devbridge.json says the listener is on the machine's own loopback.

        VISE builds that take their listener from PengVIn's host-loopback socket (mod ABI 1.6)
        write `"listener": "host_loopback"`: the port is reachable directly even though the game
        process has its own network namespace, so nsenter is neither needed nor correct.
        """
        data = discover_port_file(self.game_dir)
        return isinstance(data, dict) and data.get("listener") == "host_loopback"

    def _url_with_params(
        self, path: str, params: Optional[dict[str, Any]]
    ) -> str:
        url = f"{self.base_url}{path}"
        if params:
            filtered = {k: v for k, v in params.items() if v is not None}
            if filtered:
                url = f"{url}?{urllib.parse.urlencode(filtered)}"
        return url

    def _request_via_netns(
        self,
        method: str,
        url: str,
        *,
        headers: dict[str, str],
        body_bytes: Optional[bytes],
        timeout: float,
        pid: int,
    ) -> Optional[tuple[int, dict[str, str], bytes]]:
        """Fallback for PengVIn's unshared network namespace.

        The launcher unshares CLONE_NEWUSER|CLONE_NEWNET before the title starts, so a loopback
        listener inside the game is not reachable from the host network namespace. Re-run the
        single HTTP request inside the game's user+net namespace with nsenter.
        """
        nsenter = shutil.which("nsenter")
        if not nsenter or not hasattr(os, "geteuid"):
            raise DevBridgeTransportError(
                "nsenter is not available; cannot forward the request into the game network namespace"
            )
        script = pathlib.Path(__file__).resolve()
        payload = {
            "method": method,
            "url": url,
            "headers": headers,
            "body_b64": base64.b64encode(body_bytes).decode("ascii") if body_bytes else "",
            "timeout": timeout,
        }
        cmd = [
            nsenter,
            "-t",
            str(pid),
            "-U",
            "-n",
            "--preserve-credentials",
            sys.executable,
            str(script),
            "--proxy-request",
        ]
        try:
            proc = subprocess.run(
                cmd,
                input=json.dumps(payload).encode("utf-8"),
                capture_output=True,
                timeout=max(2.0, timeout + 5.0),
            )
        except subprocess.TimeoutExpired as exc:
            raise DevBridgeTimeoutError(
                f"{method} {url} timed out after {timeout:.1f}s (nsenter child did not finish)"
            ) from exc
        except OSError as exc:
            raise DevBridgeTransportError(f"failed to launch nsenter: {exc}") from exc
        raw_out = proc.stdout.decode("utf-8", errors="replace")
        try:
            result = json.loads(raw_out)
        except json.JSONDecodeError as exc:
            detail = (proc.stderr or raw_out or "").strip()[:300]
            raise DevBridgeTransportError(
                f"nsenter child returned invalid output (exit {proc.returncode}): {detail or 'no output'}"
            ) from exc
        if not isinstance(result, dict):
            raise DevBridgeTransportError("nsenter child returned a non-object response")
        if not result.get("ok"):
            error_text = str(result.get("error") or "request failed").strip()
            kind = str(result.get("kind") or "").lower()
            if kind == "timeout" or "timed out" in error_text.lower():
                raise DevBridgeTimeoutError(
                    f"{method} {url} timed out inside the game namespace after {timeout:.1f}s: {error_text}"
                )
            raise DevBridgeTransportError(f"nsenter request failed: {error_text}")
        if proc.returncode != 0:
            raise DevBridgeTransportError(
                f"nsenter child succeeded with unexpected exit code {proc.returncode}"
            )
        status = int(result.get("status") or 0)
        resp_headers = {
            str(k).lower(): str(v) for k, v in (result.get("headers") or {}).items()
        }
        raw = base64.b64decode(str(result.get("body_b64") or ""))
        return status, resp_headers, raw

    def _request_raw(
        self,
        method: str,
        path: str,
        *,
        params: Optional[dict[str, Any]] = None,
        json_body: Optional[dict[str, Any]] = None,
        timeout: Optional[float] = None,
        _no_probe: bool = False,
    ) -> tuple[int, dict[str, str], bytes]:
        body_bytes: Optional[bytes] = None
        extra_headers: dict[str, str] = {}
        if json_body is not None:
            body_bytes = json.dumps(json_body, separators=(",", ":")).encode("utf-8")
            extra_headers["Content-Type"] = "application/json; charset=utf-8"

        eff_timeout = self.timeout if timeout is None else max(0.5, float(timeout))
        last_exc: Optional[BaseException] = None
        last_kind: Optional[str] = None
        # A host-loopback listener is reached directly: no namespace to enter.
        pid = None if self._listener_on_host() else self._peer_pid()
        # In PengVIn the game runs in its own network namespace. Never send the request (which
        # may contain eval code or the bearer token) to whatever happens to listen on the host's
        # loopback port first; go straight through nsenter when the namespaces differ.
        netns_tunnel_only = pid is not None and _pid_in_different_netns(pid)
        if not netns_tunnel_only:
            headers = self._headers(extra_headers)
            for attempt in range(2):
                url = self._url_with_params(path, params)
                req = urllib.request.Request(
                    url,
                    data=body_bytes,
                    headers=headers,
                    method=method,
                )
                try:
                    with _urlopen_no_proxy(req, eff_timeout) as resp:
                        status = int(resp.getcode() or 200)
                        resp_headers = {k.lower(): v for k, v in resp.headers.items()}
                        raw = resp.read()
                        return status, resp_headers, raw
                except urllib.error.HTTPError as exc:
                    if exc.code == 401 and attempt == 0 and self._refresh_discovered_url():
                        headers = self._headers(extra_headers)
                        continue
                    return self._raise_http_error(exc, method, path)
                except (urllib.error.URLError, TimeoutError, socket.timeout, ConnectionError, OSError) as exc:
                    last_exc = exc
                    reason = getattr(exc, "reason", exc)
                    is_timeout = isinstance(exc, (TimeoutError, socket.timeout)) or isinstance(
                        reason, (TimeoutError, socket.timeout)
                    ) or "timed out" in str(reason).lower()
                    last_kind = "timeout" if is_timeout else "transport"
                    if last_kind == "timeout":
                        break
                    if attempt == 0 and self._refresh_discovered_url():
                        headers = self._headers(extra_headers)
                        continue
                    break
            # A direct request that timed out may already have reached the server; do not replay
            # it through nsenter (which could execute eval twice). Report the timeout instead.
            if last_kind == "timeout":
                raise self._timeout_error(method, path, eff_timeout, last_exc, _no_probe)

        if not self._listener_on_host():
            pid = self._peer_pid() or pid
        if pid is not None:
            headers = self._headers(extra_headers)
            for attempt in range(2):
                try:
                    proxied = self._request_via_netns(
                        method,
                        self._url_with_params(path, params),
                        headers=headers,
                        body_bytes=body_bytes,
                        timeout=eff_timeout,
                        pid=pid,
                    )
                except DevBridgeTimeoutError as exc:
                    last_exc = exc
                    last_kind = "timeout"
                    break
                except DevBridgeOfflineError as exc:
                    last_exc = exc
                    last_kind = "transport"
                    break
                if proxied is None:
                    last_exc = DevBridgeTransportError("nsenter forwarding returned no response")
                    last_kind = "transport"
                    break
                status, resp_headers, raw = proxied
                if status == 401 and attempt == 0 and self._refresh_discovered_url():
                    headers = self._headers(extra_headers)
                    continue
                if status >= 400:
                    return self._raise_http_error_raw(
                        status, raw, method, path, self.base_url
                    )
                return status, resp_headers, raw
        if last_kind == "timeout":
            raise self._timeout_error(method, path, eff_timeout, last_exc, _no_probe)
        if last_exc is not None:
            reason = str(last_exc)
        elif netns_tunnel_only:
            reason = "game runs in an isolated network namespace and nsenter forwarding failed"
        else:
            reason = "DevBridge is unreachable"
        extra_hint = ""
        if pid is not None and hasattr(os, "geteuid") and os.name == "posix":
            extra_hint = (
                " The game process is in an isolated network namespace; retry through "
                f"`nsenter -t {pid} -U -n --preserve-credentials ...` if your user namespace allows it."
            )
        raise DevBridgeOfflineError(
            f"Cannot reach VISE DevBridge at {self.base_url} ({reason}). "
            "Make sure VI + VISE is running and 'Enable MCP bridge' is on in "
            f"the Launcher or in-game VISE settings.{extra_hint}"
        ) from last_exc

    def _timeout_error(
        self,
        method: str,
        path: str,
        timeout_s: float,
        last_exc: Optional[BaseException],
        no_probe: bool = False,
    ) -> DevBridgeTimeoutError:
        health: Optional[dict[str, Any]] = None
        if not no_probe:
            try:
                _, _, raw = self._request_raw(
                    "GET",
                    "/v1/health",
                    timeout=min(2.0, max(0.5, timeout_s)),
                    _no_probe=True,
                )
                parsed = json.loads(raw.decode("utf-8"))
                if isinstance(parsed, dict):
                    health = parsed
            except (DevBridgeError, UnicodeDecodeError, json.JSONDecodeError, ValueError):
                health = None
        timeout_text = f"{timeout_s:.1f}s"
        if isinstance(health, dict) and health.get("ok", True):
            flags: list[str] = []
            for key in (
                "luau_eval_active",
                "luau_eval_stalled",
                "luau_script_tick_stalled",
                "luau_plugin_faulted",
            ):
                if health.get(key):
                    flags.append(f"{key}=true")
            if health.get("luau_eval_ready") is False:
                flags.append("luau_eval_ready=false")
            extra = ("; GET /v1/health reports " + ", ".join(flags)) if flags else ""
            return DevBridgeTimeoutError(
                f"VISE DevBridge at {self.base_url} is reachable (GET /v1/health succeeded{extra}), "
                f"but {method} {path} did not respond within {timeout_text} (request timed out). "
                "A faulting/unsafe native call (which can quarantine the Luau plugin) or a blocking "
                "native call inside /v1/eval can require restarting the game/VISE."
            )
        detail = f" ({last_exc})" if last_exc else ""
        return DevBridgeTimeoutError(
            f"VISE DevBridge at {self.base_url} did not answer {method} {path} within {timeout_text} "
            f"(request timed out{detail}; the health probe also failed or was unreachable)."
        )

    def _raise_http_error(self, exc: urllib.error.HTTPError, method: str, path: str) -> Any:
        status = int(exc.code)
        raw_err = b""
        try:
            raw_err = exc.read()
        except OSError:
            pass
        return self._raise_http_error_raw(status, raw_err, method, path, self.base_url)

    def _raise_http_error_raw(
        self,
        status: int,
        raw_err: bytes,
        method: str,
        path: str,
        url: str,
    ) -> Any:
        parsed_err: dict[str, Any] = {}
        err_detail = ""
        if raw_err:
            try:
                decoded = json.loads(raw_err.decode("utf-8", errors="replace"))
                if isinstance(decoded, dict):
                    parsed_err = decoded
                    err_detail = str(
                        decoded.get("error")
                        or decoded.get("message")
                        or decoded.get("detail")
                        or ""
                    ).strip()
            except json.JSONDecodeError:
                err_detail = raw_err.decode("utf-8", errors="replace").strip()[:300]

        if status == 401 or (status == 403 and "disabled" not in err_detail.lower()):
            hint = (
                "DevBridge rejected the request (HTTP "
                f"{status}). Check that VISE_GAME_DIR points at the mods folder containing "
                "devbridge.json (session token discovery), or set VISE_DEV_BRIDGE_TOKEN / --token."
            )
            if err_detail:
                hint = f"{hint} Server detail: {err_detail}"
            raise DevBridgeAuthError(hint)

        msg = f"DevBridge HTTP {status} on {method} {path}"
        if err_detail:
            msg = f"{msg}: {err_detail}"
        elif status == 503:
            msg = (
                f"{msg}: subsystem unavailable (check capabilities via /v1/health)"
            )
        raise DevBridgeHttpError(status, msg, parsed_err)

    def _request_json(
        self,
        method: str,
        path: str,
        *,
        params: Optional[dict[str, Any]] = None,
        json_body: Optional[dict[str, Any]] = None,
        timeout: Optional[float] = None,
    ) -> dict[str, Any]:
        _, _, raw = self._request_raw(
            method, path, params=params, json_body=json_body, timeout=timeout
        )
        if not raw:
            return {"ok": True}
        try:
            data = json.loads(raw.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise DevBridgeError(
                f"DevBridge returned invalid JSON on {method} {path}: {exc}"
            ) from exc
        if not isinstance(data, dict):
            return {"ok": True, "data": data}
        return data

    def health(self) -> dict[str, Any]:
        return self._request_json("GET", "/v1/health")

    def plugins(self) -> dict[str, Any]:
        return self._request_json("GET", "/v1/plugins")

    def logs(
        self,
        *,
        since: int = 0,
        level: str = "info",
        limit: int = 200,
    ) -> dict[str, Any]:
        norm_level = level.strip().lower() or "info"
        if norm_level not in VALID_LOG_LEVELS:
            raise ValueError(
                f"Invalid log level {level!r}; expected one of: {', '.join(VALID_LOG_LEVELS)}"
            )
        clamped_since = max(0, int(since))
        clamped_limit = max(1, min(5000, int(limit)))
        return self._request_json(
            "GET",
            "/v1/logs",
            params={"since": clamped_since, "level": norm_level, "limit": clamped_limit},
        )

    def perf(self) -> dict[str, Any]:
        return self._request_json("GET", "/v1/perf")

    def scripts(self) -> dict[str, Any]:
        return self._request_json("GET", "/v1/scripts")

    def reload(self) -> dict[str, Any]:
        return self._request_json("POST", "/v1/reload", json_body={})

    def menu_state(self) -> dict[str, Any]:
        return self._request_json("GET", "/v1/menu")

    def social_feed(self) -> dict[str, Any]:
        return self._request_json("GET", "/v1/social")

    def eval(self, code: str, *, timeout_ms: int = 2000) -> dict[str, Any]:
        if not isinstance(code, str) or not code.strip():
            raise ValueError("Luau 'code' must be a non-empty string.")
        clamped_ms = max(50, min(10000, int(timeout_ms)))
        http_timeout = max(self.timeout, (clamped_ms / 1000.0) + 3.0)
        return self._request_json(
            "POST",
            "/v1/eval",
            json_body={"code": code, "timeout_ms": clamped_ms},
            timeout=http_timeout,
        )

    def inspect_player(self) -> dict[str, Any]:
        """Fixed read-only player inspection (works even when arbitrary eval is disabled)."""
        return self._request_json("GET", "/v1/inspect/player")

    def inspect_anim(
        self,
        dict_arg: Optional[str | int] = None,
        clip_arg: Optional[str | int] = None,
    ) -> dict[str, Any]:
        """Fixed read-only animation inspection (works even when arbitrary eval is disabled)."""
        params: dict[str, Any] = {}
        if dict_arg is not None and str(dict_arg).strip() != "":
            params["dict"] = str(dict_arg).strip()
        if clip_arg is not None and str(clip_arg).strip() != "":
            params["clip"] = str(clip_arg).strip()
        return self._request_json("GET", "/v1/inspect/anim", params=params)

    def screenshot(
        self,
        *,
        max_width: int = 1280,
        fmt: str = "png",
        scope: str = "game",
    ) -> ScreenshotResult:
        clamped_w = max(64, min(7680, int(max_width)))
        norm_fmt = fmt.strip().lower() or "png"
        if norm_fmt not in ("png", "json"):
            raise ValueError(f"Unsupported screenshot format {fmt!r}; expected 'png' or 'json'.")
        norm_scope = scope.strip().lower() or "game"
        if norm_scope not in ("game", "composited"):
            raise ValueError(f"Unsupported screenshot scope {scope!r}; expected 'game' or 'composited'.")

        try:
            _, headers, raw = self._request_raw(
                "GET",
                "/v1/screenshot",
                params={"max_width": clamped_w, "format": norm_fmt, "scope": norm_scope},
                timeout=max(self.timeout, 8.0),
            )
        except DevBridgeHttpError as exc:
            if norm_scope == "composited":
                fallback = self._display_helper_fallback(norm_fmt, clamped_w, exc)
                if fallback is not None:
                    return fallback
            raise
        ctype = headers.get("content-type", "").lower()

        if norm_fmt == "json" or "application/json" in ctype:
            try:
                payload = json.loads(raw.decode("utf-8"))
            except (UnicodeDecodeError, json.JSONDecodeError) as exc:
                raise DevBridgeError(f"Invalid JSON screenshot payload: {exc}") from exc
            if not isinstance(payload, dict) or not payload.get("base64"):
                err = payload.get("error") if isinstance(payload, dict) else "missing base64"
                raise DevBridgeError(f"Screenshot failed: {err}")
            b64 = str(payload["base64"]).strip()
            try:
                png_bytes = base64.b64decode(b64, validate=True)
            except Exception as exc:
                raise DevBridgeError(f"Invalid base64 PNG data from DevBridge: {exc}") from exc
            if not png_bytes.startswith(PNG_SIGNATURE):
                raise DevBridgeError("Decoded screenshot bytes are not a valid PNG image.")
            ihdr_w, ihdr_h = parse_png_dimensions(png_bytes)
            width = int(payload.get("width") or ihdr_w)
            height = int(payload.get("height") or ihdr_h)
            return ScreenshotResult(
                png_bytes=png_bytes,
                width=width,
                height=height,
                base64_data=b64,
                content_type="image/png",
                backend=str(payload.get("backend", "")),
                scope=str(payload.get("scope", norm_scope)),
                crop=str(payload.get("crop", "")),
                overlays_included=bool(payload.get("overlays_included", False)),
            )

        if not raw.startswith(PNG_SIGNATURE):
            raise DevBridgeError(
                f"Expected PNG image bytes from /v1/screenshot, got {len(raw)} bytes "
                f"(content-type: {ctype or 'unknown'})."
            )
        ihdr_w, ihdr_h = parse_png_dimensions(raw)
        hdr_w = headers.get("x-vise-width", "")
        hdr_h = headers.get("x-vise-height", "")
        width = int(hdr_w) if hdr_w.isdigit() else ihdr_w
        height = int(hdr_h) if hdr_h.isdigit() else ihdr_h
        b64 = base64.b64encode(raw).decode("ascii")
        return ScreenshotResult(
            png_bytes=raw,
            width=width,
            height=height,
            base64_data=b64,
            content_type="image/png",
            backend=headers.get("x-vise-backend", ""),
            scope=headers.get("x-vise-scope", norm_scope),
            crop=headers.get("x-vise-crop", ""),
            overlays_included=headers.get("x-vise-overlays", "").lower() == "true",
        )

    def _display_helper_fallback(
        self,
        norm_fmt: str,
        max_width: int,
        bridge_exc: DevBridgeHttpError,
    ) -> Optional[ScreenshotResult]:
        """Host-side X11/Wayland capture helpers for composited screenshots.

        Display capture is deliberately kept out of the game process: Xlib/Wayland
        libraries are never loaded into the title just to take a screenshot.
        """
        detail = str(bridge_exc).lower()
        if (
            "composited" not in detail
            and "wayland" not in detail
            and "x11" not in detail
            and "helper" not in detail
        ):
            return None
        here = pathlib.Path(__file__).resolve().parent
        game_dir = self.game_dir or os.environ.get("VISE_GAME_DIR", "").strip() or None
        pid = self._peer_pid()
        backend = "auto"
        try:
            health = self.health()
            raw_backend = str(health.get("screenshot_backend") or "").strip().lower()
            if raw_backend in ("auto", "pengvin", "x11", "wayland", "off"):
                backend = raw_backend
        except DevBridgeError:
            pass
        if backend in ("off", "pengvin"):
            return None
        errors: list[str] = []
        with tempfile.TemporaryDirectory(prefix="vise-shot-") as tmp:
            out = pathlib.Path(tmp) / "shot.png"

            def try_x11() -> Optional[ScreenshotResult]:
                x11_helper = here / "x11_capture.py"
                if not os.environ.get("DISPLAY", "").strip() or not x11_helper.is_file():
                    return None
                cmd = [sys.executable, str(x11_helper), "capture", str(out)]
                if pid:
                    cmd.extend(["--pid", str(pid)])
                cmd.extend(["--max-width", str(max_width)])
                try:
                    proc = subprocess.run(cmd, capture_output=True, text=True, timeout=25)
                except (OSError, subprocess.TimeoutExpired) as exc:
                    errors.append(f"x11: {exc}")
                    return None
                if proc.returncode != 0 or not out.is_file():
                    err = (proc.stderr or proc.stdout or "").strip()
                    if err:
                        errors.append(f"x11: {err}")
                    return None
                raw = out.read_bytes()
                if not raw.startswith(PNG_SIGNATURE):
                    return None
                width, height = parse_png_dimensions(raw)
                return ScreenshotResult(
                    png_bytes=raw,
                    width=width,
                    height=height,
                    base64_data=base64.b64encode(raw).decode("ascii"),
                    content_type="image/png",
                    backend="x11",
                    scope="composited",
                    crop="window" if pid else "root",
                    overlays_included=True,
                )

            def try_wayland() -> Optional[ScreenshotResult]:
                wl_helper = here / "wayland_capture.py"
                if not wl_helper.is_file():
                    return None
                cmd = [
                    sys.executable,
                    str(wl_helper),
                    "--game-dir",
                    game_dir or "",
                    "--max-width",
                    str(max_width),
                    "capture",
                    str(out),
                ]
                try:
                    proc = subprocess.run(cmd, capture_output=True, text=True, timeout=35)
                except (OSError, subprocess.TimeoutExpired) as exc:
                    errors.append(f"wayland: {exc}")
                    return None
                if proc.returncode != 0 or not out.is_file():
                    err = (proc.stderr or proc.stdout or "").strip()
                    if err:
                        errors.append(f"wayland: {err}")
                    return None
                raw = out.read_bytes()
                if not raw.startswith(PNG_SIGNATURE):
                    return None
                width, height = parse_png_dimensions(raw)
                return ScreenshotResult(
                    png_bytes=raw,
                    width=width,
                    height=height,
                    base64_data=base64.b64encode(raw).decode("ascii"),
                    content_type="image/png",
                    backend="wayland_portal",
                    scope="composited",
                    crop="window",
                    overlays_included=True,
                )

            # Respect an explicit mcp_screenshot_backend setting. Auto prefers the Wayland
            # portal on Wayland sessions (exact game window) and falls back to X11/XWayland.
            if backend == "x11":
                attempts = [try_x11]
            elif backend == "wayland":
                attempts = [try_wayland]
            elif os.environ.get("WAYLAND_DISPLAY", "").strip():
                attempts = [try_wayland, try_x11]
            else:
                attempts = [try_x11, try_wayland]
            for attempt in attempts:
                result = attempt()
                if result is not None:
                    return result
        if errors:
            raise DevBridgeError(
                f"{bridge_exc}; composited screenshot helpers failed: " + "; ".join(errors)
            ) from bridge_exc
        return None


# ---------------------------------------------------------------------------
# Luau Inspection Snippets (verified VI 1.0.2.1 natives & VISE Luau API)
# ---------------------------------------------------------------------------


def _luau_quote(value: str) -> str:
    """Safely serialize a Python string as a Luau double-quoted string literal."""
    escaped = (
        value.replace("\\", "\\\\")
        .replace('"', '\\"')
        .replace("\n", "\\n")
        .replace("\r", "\\r")
        .replace("\t", "\\t")
        .replace("\0", "\\0")
    )
    return f'"{escaped}"'


def _luau_hash_or_str(value: str | int) -> str:
    """Serialize a dict/clip identifier (string name, 0x hex string, or u32 int) for Luau."""
    if isinstance(value, int) and not isinstance(value, bool):
        return str(value)
    text = str(value).strip()
    if re.fullmatch(r"0[xX][0-9A-Fa-f]{1,8}", text):
        return str(int(text, 16))
    return _luau_quote(text)


def build_inspect_player_luau() -> str:
    """Build a compact Luau snippet that inspects the local player ped safely."""
    return """\
local ok_mod, mod = pcall(require, "debug_inspect")
if ok_mod and type(mod) == "table" and type(mod.player) == "function" then
    local ok_p, res = pcall(mod.player)
    if ok_p and type(res) == "table" then
        return res
    end
end
local ok_ped, ped = pcall(vise.native.call, "PLAYER::PLAYER_PED_ID", "->h")
if not ok_ped or ped == nil then
    return { available = false, error = tostring(ped) }
end
local ok_ex, exists = pcall(vise.native.call, "ENTITY::DOES_ENTITY_EXIST", "h->b", ped)
if not ok_ex or not exists then
    return { available = false, exists = false }
end
local ok_c, x, y, z = pcall(vise.native.call, "ENTITY::GET_ENTITY_COORDS", "h,b->v3", ped, true)
local ok_hdg, heading = pcall(vise.native.call, "ENTITY::GET_ENTITY_HEADING", "h->f32", ped)
local ok_m, model = pcall(vise.native.call, "ENTITY::GET_ENTITY_MODEL", "h->u64", ped)
local ok_hp, health = pcall(vise.native.call, "ENTITY::GET_ENTITY_HEALTH", "h->i32", ped)
local ok_mhp, max_health = pcall(vise.native.call, "ENTITY::GET_ENTITY_MAX_HEALTH", "h->i32", ped)
local ok_d, dead = pcall(vise.native.call, "ENTITY::IS_ENTITY_DEAD", "h->b", ped)
local ok_w, wanted = pcall(vise.native.call, "PLAYER::GET_PLAYER_WANTED_LEVEL", "h->i32", ped)
local ok_iv, in_veh = pcall(vise.native.call, "PED::IS_PED_IN_ANY_VEHICLE", "h,b,b,b->b", ped, true, false, false)
local veh_info = nil
if ok_iv and in_veh then
    local ok_v, veh = pcall(vise.native.call, "PED::GET_VEHICLE_PED_IS_USING", "h,b->h", ped, false)
    if ok_v and veh ~= nil then
        local ok_ve, v_exists = pcall(vise.native.call, "ENTITY::DOES_ENTITY_EXIST", "h->b", veh)
        if ok_ve and v_exists then
            local ok_vm, v_model = pcall(vise.native.call, "ENTITY::GET_ENTITY_MODEL", "h->u64", veh)
            veh_info = {
                exists = true,
                model = if ok_vm then v_model else nil,
            }
        end
    end
end
return {
    available = true,
    exists = true,
    coords = if ok_c then { x = x, y = y, z = z } else nil,
    heading = if ok_hdg then heading else nil,
    model = if ok_m then model else nil,
    health = if ok_hp then health else nil,
    max_health = if ok_mhp then max_health else nil,
    alive = if ok_d then (not dead) else nil,
    wanted_level = if ok_w then wanted else nil,
    in_vehicle = if ok_iv then in_veh else false,
    vehicle = veh_info,
}
"""


def build_inspect_anim_luau(
    dict_name: Optional[str | int] = None,
    clip_name: Optional[str | int] = None,
) -> str:
    """Build a compact Luau snippet inspecting animation dict/clip state & custom packs."""
    dict_expr = _luau_hash_or_str(dict_name) if dict_name is not None and str(dict_name).strip() != "" else "nil"
    clip_expr = _luau_hash_or_str(clip_name) if clip_name is not None and str(clip_name).strip() != "" else "nil"
    return f"""\
local dict_arg = {dict_expr}
local clip_arg = {clip_expr}
if dict_arg ~= nil and clip_arg ~= nil then
    local ok_mod, mod = pcall(require, "debug_inspect")
    if ok_mod and type(mod) == "table" and type(mod.anim) == "function" then
        local ok_a, res = pcall(mod.anim, dict_arg, clip_arg)
        if ok_a and type(res) == "table" then
            return res
        end
    end
end
if type(vise.anim) ~= "table" then
    return {{ available = false, error = "vise.anim API unavailable" }}
end
local out = {{
    available = true,
    dict = dict_arg,
    clip = clip_arg,
    pose_available = false,
    custom_packs = {{}},
}}
if type(vise.anim.pose) == "table" and type(vise.anim.pose.is_available) == "function" then
    local ok_p, avail = pcall(vise.anim.pose.is_available)
    out.pose_available = if ok_p then (avail == true) else false
end
if type(vise.anim.list_custom) == "function" then
    local ok_lc, packs = pcall(vise.anim.list_custom)
    if ok_lc and type(packs) == "table" then
        out.custom_packs = packs
        out.custom_pack_count = #packs
    end
end
if dict_arg ~= nil then
    local ok_h, h = pcall(vise.anim.hash, dict_arg)
    if ok_h then out.dict_hash = h end
    local ok_ex, exists = pcall(vise.anim.dict_exists, dict_arg)
    if ok_ex then out.dict_exists = exists end
    local ok_ld, loaded = pcall(vise.anim.has_dict_loaded, dict_arg)
    if ok_ld then out.has_dict_loaded = loaded end
    if clip_arg ~= nil then
        local ok_ch, ch = pcall(vise.anim.hash, clip_arg)
        if ok_ch then out.clip_hash = ch end
        local ok_ped, ped = pcall(vise.native.call, "PLAYER::PLAYER_PED_ID", "->h")
        if ok_ped and ped ~= nil then
            local ok_pl, playing = pcall(vise.anim.is_playing, ped, dict_arg, clip_arg)
            if ok_pl then out.is_playing = playing end
        end
    end
end
return out
"""


# ---------------------------------------------------------------------------
# Local Crash Log & vise.log Discovery / Parsing (works offline!)
# ---------------------------------------------------------------------------

RE_EXCEPTION_CODE = re.compile(
    r"(?:exception[_\s-]*code|code|status)\s*[:=]\s*(0x[0-9A-Fa-f]{8})\b"
    r"|\b(0x(?:C000|8000|E06D)[0-9A-Fa-f]{4})\b",
    re.IGNORECASE,
)
RE_SIGNAL = re.compile(r"\b(SIGSEGV|SIGABRT|SIGILL|SIGBUS|SIGFPE|SIGTRAP)\b")
RE_MODULE_RVA = re.compile(
    r"\b([A-Za-z0-9_.\-]+\.(?:exe|dll|asi|so))\s*\+\s*(0x[0-9A-Fa-f]{1,16})\b",
    re.IGNORECASE,
)
RE_MODULE_AND_RVA_FIELDS = re.compile(
    r"module\s*=\s*['\"]?([^'\"\s,;]+)['\"]?[^\n]*?\brva\s*=\s*(0x[0-9A-Fa-f]{1,16})",
    re.IGNORECASE,
)
RE_FAULT_IP = re.compile(
    r"\b(?:fault[_\s-]*ip|exception[_\s-]*address|rip|pc)\s*[:=]\s*(0x[0-9A-Fa-f]{6,16})\b",
    re.IGNORECASE,
)
RE_FAULT_ADDR = re.compile(
    r"\b(?:fault[_\s-]*addr(?:ess)?|access(?:ing)?\s+(?:read|write|execute)\s+at)\s*[:=]?\s*(0x[0-9A-Fa-f]{1,16})\b",
    re.IGNORECASE,
)
RE_ACCESS_TYPE = re.compile(
    r"\b(read|write|execute|dep)\s+(?:access\s+)?(?:violation|at)\s+(0x[0-9A-Fa-f]{1,16})\b",
    re.IGNORECASE,
)
RE_STACK_LINE = re.compile(
    r"^\s*(?:#\d+\b|\[\d+\]\s|0x[0-9A-Fa-f]{8,16}\b.*(?:\+0x|!)|frame\s+\d+)",
    re.IGNORECASE,
)
RE_LOG_ERROR_LINE = re.compile(
    r"\[(?:ERROR|FATAL|CRASH|FAULT)\]|exception|access violation|segfault|unhandled|faulted",
    re.IGNORECASE,
)


def discover_game_dirs(explicit_dir: Optional[str] = None) -> list[pathlib.Path]:
    """Return ordered candidate runner/game directories for crash & vise.log discovery."""
    candidates: list[pathlib.Path] = []
    seen: set[str] = set()

    def _add(p: pathlib.Path) -> None:
        try:
            resolved = p.expanduser().resolve()
        except OSError:
            return
        key = str(resolved).lower() if os.name == "nt" else str(resolved)
        if key not in seen and resolved.is_dir():
            seen.add(key)
            candidates.append(resolved)

    if explicit_dir and explicit_dir.strip():
        _add(pathlib.Path(explicit_dir.strip()))
        return candidates

    env_dir = os.environ.get("VISE_GAME_DIR", "").strip()
    if env_dir:
        _add(pathlib.Path(env_dir))

    # Standard VIctory-Bogdy launcher version directories on Windows.
    local_app_data = os.environ.get("LOCALAPPDATA", "").strip()
    if local_app_data:
        bogdy_root = pathlib.Path(local_app_data) / "VIctoryBogdy" / "launcher"
        versions_dir = bogdy_root / "versions"
        config_path = bogdy_root / "config.json"
        if config_path.is_file():
            try:
                cfg = json.loads(config_path.read_text(encoding="utf-8", errors="replace"))
                selected = (
                    cfg.get("selectedVersion")
                    or cfg.get("selected_version")
                    or cfg.get("activeVersion")
                    or ""
                )
                if isinstance(selected, str) and selected.strip():
                    _add(versions_dir / selected.strip())
            except (OSError, json.JSONDecodeError):
                pass
        if versions_dir.is_dir():
            try:
                version_subdirs = [d for d in versions_dir.iterdir() if d.is_dir()]
                version_subdirs.sort(key=lambda d: d.stat().st_mtime, reverse=True)
                for subdir in version_subdirs:
                    _add(subdir)
            except OSError:
                pass
        _add(bogdy_root)

    # Check common Linux / Proton runner locations & CWD.
    home = pathlib.Path.home()
    for rel in (
        pathlib.Path.cwd(),
        home / "Games",
        home / ".local" / "share" / "VIctoryBogdy" / "launcher",
    ):
        if (rel / "vise.log").is_file() or (rel / "vise.ini").is_file():
            _add(rel)

    return candidates


def _find_newest_file(
    search_dirs: list[pathlib.Path],
    patterns: tuple[str, ...],
    *,
    exclude_names: frozenset[str] = frozenset(),
) -> Optional[pathlib.Path]:
    """Find the most recently modified file matching any glob pattern across search dirs."""
    matches: list[pathlib.Path] = []
    subdirs = ("", "logs", "crashes", "crash", "mods")
    for base in search_dirs:
        for sub in subdirs:
            folder = base / sub if sub else base
            if not folder.is_dir():
                continue
            for pat in patterns:
                try:
                    for fp in folder.glob(pat):
                        if fp.is_file() and fp.name.lower() not in exclude_names:
                            matches.append(fp)
                except OSError:
                    continue
    if not matches:
        return None
    matches.sort(key=lambda p: p.stat().st_mtime, reverse=True)
    return matches[0]


def parse_crash_text(text: str, *, tail_lines: int = 60) -> dict[str, Any]:
    """Extract exception code, faulting module/RVA, fault IP, stack frames, and tail lines."""
    lines = text.splitlines()
    exception_code: Optional[str] = None
    exception_name: Optional[str] = None
    fault_module: Optional[str] = None
    fault_rva: Optional[str] = None
    fault_ip: Optional[str] = None
    fault_address: Optional[str] = None
    access_type: Optional[str] = None
    stack_frames: list[str] = []
    error_highlights: list[str] = []

    for line in lines:
        if exception_code is None:
            m_code = RE_EXCEPTION_CODE.search(line)
            if m_code:
                raw_code = (m_code.group(1) or m_code.group(2)).upper()
                norm_code = "0x" + raw_code[2:]
                exception_code = norm_code
                exception_name = EXCEPTION_CODE_NAMES.get(norm_code)
            else:
                m_sig = RE_SIGNAL.search(line)
                if m_sig:
                    exception_code = m_sig.group(1)
                    exception_name = m_sig.group(1)

        if fault_module is None or fault_rva is None:
            m_mr = RE_MODULE_RVA.search(line)
            if m_mr:
                fault_module = m_mr.group(1)
                fault_rva = "0x" + m_mr.group(2)[2:].upper()
            else:
                m_fields = RE_MODULE_AND_RVA_FIELDS.search(line)
                if m_fields:
                    fault_module = m_fields.group(1)
                    fault_rva = "0x" + m_fields.group(2)[2:].upper()

        if fault_ip is None:
            m_ip = RE_FAULT_IP.search(line)
            if m_ip:
                fault_ip = "0x" + m_ip.group(1)[2:].upper()

        if access_type is None:
            m_acc = RE_ACCESS_TYPE.search(line)
            if m_acc:
                access_type = m_acc.group(1).lower()
                fault_address = "0x" + m_acc.group(2)[2:].upper()
        if fault_address is None:
            m_fa = RE_FAULT_ADDR.search(line)
            if m_fa:
                fault_address = "0x" + m_fa.group(1)[2:].upper()

        if RE_STACK_LINE.match(line) and len(stack_frames) < 32:
            stack_frames.append(line.strip())

        if RE_LOG_ERROR_LINE.search(line):
            error_highlights.append(line.strip())

    clamped_tail = max(5, min(500, int(tail_lines)))
    return {
        "line_count": len(lines),
        "exception_code": exception_code,
        "exception_name": exception_name,
        "fault_module": fault_module,
        "fault_rva": fault_rva,
        "fault_ip": fault_ip,
        "access_type": access_type,
        "fault_address": fault_address,
        "stack_frames": stack_frames,
        "error_highlights": error_highlights[-25:],
        "tail": lines[-clamped_tail:],
    }


def _file_meta(path: pathlib.Path) -> dict[str, Any]:
    st = path.stat()
    mtime_iso = datetime.fromtimestamp(st.st_mtime, tz=timezone.utc).strftime(
        "%Y-%m-%dT%H:%M:%SZ"
    )
    return {
        "path": str(path),
        "size_bytes": st.st_size,
        "modified_utc": mtime_iso,
    }


def collect_crash_report(
    game_dir: Optional[str] = None,
    *,
    tail_lines: int = 60,
) -> dict[str, Any]:
    """Locate and parse the newest VISE/runner crash log and vise.log."""
    dirs = discover_game_dirs(game_dir)
    if not dirs:
        return {
            "ok": False,
            "error": (
                "No game/runner directory found. Pass game_dir or set VISE_GAME_DIR "
                "to the folder containing vise.log / crash logs."
            ),
            "searched_dirs": [game_dir] if game_dir else [],
            "crash_log": None,
            "vise_log": None,
        }

    crash_patterns = (
        "vise_crash*.log",
        "vise_crash*.txt",
        "*crash*.log",
        "*crash*.txt",
        "exception*.log",
        "fault*.log",
        "minidump*.txt",
    )
    crash_file = _find_newest_file(dirs, crash_patterns, exclude_names=frozenset({"vise.log"}))
    vise_log_file = _find_newest_file(dirs, ("vise.log",))

    crash_section: Optional[dict[str, Any]] = None
    if crash_file is not None:
        text = crash_file.read_text(encoding="utf-8", errors="replace")
        crash_section = {**_file_meta(crash_file), **parse_crash_text(text, tail_lines=tail_lines)}

    vise_section: Optional[dict[str, Any]] = None
    if vise_log_file is not None:
        text = vise_log_file.read_text(encoding="utf-8", errors="replace")
        vise_section = {**_file_meta(vise_log_file), **parse_crash_text(text, tail_lines=tail_lines)}

    # Build top-level summary preferring dedicated crash log, falling back to vise.log.
    primary = crash_section or vise_section or {}
    fallback = vise_section or {}
    summary = {
        "exception_code": primary.get("exception_code") or fallback.get("exception_code"),
        "exception_name": primary.get("exception_name") or fallback.get("exception_name"),
        "fault_module": primary.get("fault_module") or fallback.get("fault_module"),
        "fault_rva": primary.get("fault_rva") or fallback.get("fault_rva"),
        "fault_ip": primary.get("fault_ip") or fallback.get("fault_ip"),
        "access_type": primary.get("access_type") or fallback.get("access_type"),
        "fault_address": primary.get("fault_address") or fallback.get("fault_address"),
        "stack_frames": primary.get("stack_frames") or fallback.get("stack_frames") or [],
    }

    return {
        "ok": (crash_section is not None or vise_section is not None),
        "searched_dirs": [str(d) for d in dirs],
        "summary": summary,
        "crash_log": crash_section,
        "vise_log": vise_section,
    }


# ---------------------------------------------------------------------------
# Human-Readable Formatters (shared by MCP text blocks & CLI)
# ---------------------------------------------------------------------------


def format_status(health: dict[str, Any], plugins_data: Optional[dict[str, Any]]) -> str:
    lines = [
        f"VISE DevBridge: {'ONLINE' if health.get('ok', True) else 'DEGRADED'}",
        f"  Version:      {health.get('vise_version', 'unknown')} (build {health.get('build', 'unknown')})",
        f"  FPS / Ticks:  {health.get('fps', 0)} FPS | ticks={health.get('tick_count', 0)} | uptime_ms={health.get('uptime_ms', 0)}",
        f"  Subsystems:   game_thread={health.get('game_thread_ready')} | overlay={health.get('overlay_installed')} | luau_eval={health.get('luau_eval_ready')}",
    ]
    if any(
        key in health
        for key in (
            "luau_eval_active",
            "luau_eval_queued",
            "luau_eval_stalled",
            "luau_script_tick_stalled",
            "luau_script_tick_age_ms",
            "luau_plugin_faulted",
        )
    ):
        lines.append(
            "  Luau runtime: "
            f"active={health.get('luau_eval_active', False)} | "
            f"queued={health.get('luau_eval_queued', 0)} | "
            f"eval_stalled={health.get('luau_eval_stalled', False)} | "
            f"script_tick_stalled={health.get('luau_script_tick_stalled', False)} | "
            f"script_tick_age_ms={health.get('luau_script_tick_age_ms', 0)} | "
            f"plugin_faulted={health.get('luau_plugin_faulted', False)}"
        )
    plugins_list = (plugins_data or {}).get("plugins")
    if isinstance(plugins_list, list):
        lines.append(f"  Plugins ({len(plugins_list)}):")
        for p in plugins_list:
            if isinstance(p, dict):
                if p.get("faulted", False):
                    state = "faulted"
                else:
                    state = "loaded" if p.get("loaded", True) else "unloaded"
                lines.append(
                    f"    - {p.get('name', '?')} v{p.get('version', '?')} [{state}]"
                )
    else:
        lines.append(f"  Plugin count: {health.get('plugin_count', 0)}")
    return "\n".join(lines)


def format_logs(
    data: dict[str, Any],
    *,
    grep: Optional[str] = None,
) -> tuple[str, dict[str, Any]]:
    raw_entries = data.get("entries") or []
    entries: list[dict[str, Any]] = [e for e in raw_entries if isinstance(e, dict)]
    pattern: Optional[re.Pattern[str]] = None
    if grep:
        try:
            pattern = re.compile(grep, re.IGNORECASE)
        except re.error as exc:
            raise ValueError(f"Invalid grep regex {grep!r}: {exc}") from exc
        entries = [
            e
            for e in entries
            if pattern.search(str(e.get("message", "")))
            or pattern.search(str(e.get("level", "")))
        ]

    next_seq = data.get("next_seq", 0)
    header = f"VISE Logs ({len(entries)} shown, next_seq={next_seq}"
    if grep:
        header += f", grep={grep!r}"
    header += ")"
    lines = [header]
    for e in entries:
        seq = e.get("seq", "?")
        ts = e.get("timestamp_ms", 0)
        lvl = str(e.get("level", "INFO")).upper()
        msg = str(e.get("message", ""))
        lines.append(f"[{seq}] [{ts}ms] [{lvl}] {msg}")
    filtered_payload = {
        "ok": bool(data.get("ok", True)),
        "next_seq": next_seq,
        "matched_count": len(entries),
        "total_fetched": len(raw_entries),
        "entries": entries,
    }
    return "\n".join(lines), filtered_payload


def format_perf(
    data: dict[str, Any],
    *,
    top: int = 15,
    sort_by: str = "max_us",
) -> str:
    if sort_by not in VALID_PERF_SORTS:
        raise ValueError(
            f"Invalid sort_by {sort_by!r}; expected one of: {', '.join(VALID_PERF_SORTS)}"
        )
    lines = [
        "VISE Frame & Plugin Performance Budget:",
        f"  Frames:        {data.get('frames', 0)}",
        f"  Last frame:    {data.get('last_frame_us', 0)} us",
        f"  Hitches:       {data.get('frame_hitch_count', 0)} (severe: {data.get('frame_severe_count', 0)})",
    ]
    last_hitch = data.get("last_hitch")
    if last_hitch:
        lines.append(f"  Last hitch:    {last_hitch}")

    scopes = [s for s in (data.get("scopes") or []) if isinstance(s, dict)]
    scopes.sort(key=lambda s: float(s.get(sort_by, 0) or 0), reverse=True)
    shown = scopes[: max(1, int(top))]
    if shown:
        lines.append(f"  Top scopes (sorted by {sort_by}):")
        lines.append(
            f"    {'Scope':<32} {'Avg(us)':>9} {'P95(us)':>9} {'Max(us)':>9} {'Hitches':>8} {'Samples':>8}"
        )
        for s in shown:
            name = str(s.get("name", "?"))[:32]
            avg_us = s.get("avg_us", 0)
            p95_us = s.get("p95_us", 0)
            max_us = s.get("max_us", 0)
            hitches = s.get("hitch_count", 0)
            samples = s.get("sample_count", 0)
            lines.append(
                f"    {name:<32} {avg_us:>9} {p95_us:>9} {max_us:>9} {hitches:>8} {samples:>8}"
            )
    else:
        lines.append("  No perf scopes recorded yet.")
    return "\n".join(lines)


def format_scripts(data: dict[str, Any]) -> str:
    scripts = [s for s in (data.get("scripts") or []) if isinstance(s, dict)]
    lines = [f"VISE Luau Scripts ({len(scripts)}):"]
    for s in scripts:
        status = "active" if s.get("active", False) else "inactive"
        mem = s.get("memory_bytes", 0)
        line = f"  - {s.get('name', '?')} [{status}] ({mem} B) :: {s.get('path', '')}"
        last_err = str(s.get("last_error") or "").strip()
        if last_err:
            line += f"\n      last_error: {last_err}"
        lines.append(line)
    if not scripts:
        lines.append("  (none)")
    return "\n".join(lines)


def format_menu_state(data: dict[str, Any]) -> str:
    hp = data.get("hover_preview") or {}
    wd = data.get("wardrobe") or {}
    items = wd.get("outfit_items") or []
    lines = [
        f"VISE Menu: open={data.get('menu_open')} page='{data.get('current_page', '')}' "
        f"search={data.get('search_active')} live_previews={data.get('live_hover_previews')} "
        f"ticks={data.get('script_ticks', 0)}",
        f"  HoverPreview: kind={hp.get('kind')} target={hp.get('target_hash')} "
        f"var={hp.get('target_variant')} phase={hp.get('phase')} activated={hp.get('activated')}",
        f"    appearance={hp.get('appearance_collection')} changed={hp.get('appearance_changed')} "
        f"release_after={hp.get('release_after_restore')} reapply_pending={hp.get('restore_reapply_pending')} "
        f"deferred={hp.get('deferred_collections', 0)}",
        f"    counts: previews={hp.get('preview_count', 0)} restores={hp.get('restore_count', 0)} "
        f"strips={hp.get('strip_count', 0)} reapplies={hp.get('reapply_count', 0)}",
        f"  Wardrobe: ped_valid={wd.get('ped_valid')} protag={wd.get('protagonist_hash')} "
        f"outfit_read_ok={wd.get('outfit_read_ok')} items={len(items)}",
    ]
    for it in items[:20]:
        if isinstance(it, dict):
            name = it.get("name") or "(unnamed)"
            cat = it.get("category_idx")
            cat_s = f" cat={cat}" if cat is not None else ""
            lines.append(f"    - {it.get('hash')} {name}{cat_s}")
    if len(items) > 20:
        lines.append(f"    ... +{len(items) - 20} more")
    return "\n".join(lines)


def format_eval(data: dict[str, Any]) -> str:
    ok = bool(data.get("ok", False))
    elapsed = data.get("elapsed_ms", 0)
    lines = [f"Luau Eval: {'OK' if ok else 'ERROR'} ({elapsed} ms)"]
    prints = data.get("prints") or []
    if prints:
        lines.append("Prints:")
        for p in prints:
            lines.append(f"  {p}")
    if ok:
        lines.append("Result:")
        lines.append(json.dumps(data.get("result"), indent=2, ensure_ascii=False))
    else:
        lines.append(f"Error: {data.get('error', 'unknown error')}")
    return "\n".join(lines)


def format_crash_report(report: dict[str, Any]) -> str:
    if not report.get("ok"):
        return str(report.get("error") or "No crash logs or vise.log found.")
    summary = report.get("summary") or {}
    lines = ["VISE Crash & Log Diagnostic Report:"]
    exc_code = summary.get("exception_code")
    exc_name = summary.get("exception_name")
    if exc_code:
        label = f"{exc_code} ({exc_name})" if exc_name and exc_name != exc_code else exc_code
        lines.append(f"  Exception:     {label}")
    if summary.get("fault_module") or summary.get("fault_rva"):
        mod = summary.get("fault_module") or "unknown"
        rva = summary.get("fault_rva") or "?"
        lines.append(f"  Faulting RVA:  {mod}+{rva}")
    if summary.get("fault_ip"):
        lines.append(f"  Fault IP:      {summary['fault_ip']}")
    if summary.get("fault_address"):
        acc = summary.get("access_type") or "access"
        lines.append(f"  Fault Address: {acc} @ {summary['fault_address']}")

    crash_log = report.get("crash_log")
    if isinstance(crash_log, dict):
        lines.append(
            f"  Crash Log:     {crash_log['path']} "
            f"({crash_log['size_bytes']} B, {crash_log['modified_utc']})"
        )
    else:
        lines.append("  Crash Log:     (none found)")

    vise_log = report.get("vise_log")
    if isinstance(vise_log, dict):
        lines.append(
            f"  vise.log:      {vise_log['path']} "
            f"({vise_log['size_bytes']} B, {vise_log['modified_utc']})"
        )
    else:
        lines.append("  vise.log:      (none found)")

    frames = summary.get("stack_frames") or []
    if frames:
        lines.append("Stack Frames:")
        for f in frames[:16]:
            lines.append(f"  {f}")

    if isinstance(crash_log, dict) and crash_log.get("tail"):
        lines.append("--- Crash Log Tail ---")
        lines.extend(crash_log["tail"][-30:])

    if isinstance(vise_log, dict):
        errs = vise_log.get("error_highlights") or []
        if errs:
            lines.append("--- vise.log Error/Fault Highlights ---")
            lines.extend(errs[-15:])
        tail = vise_log.get("tail") or []
        if tail:
            lines.append("--- vise.log Tail ---")
            lines.extend(tail[-25:])

    return "\n".join(lines)


# ---------------------------------------------------------------------------
# Offline catalog search (checked-in headers + native map)
# ---------------------------------------------------------------------------

ASSET_CATEGORIES = ("wardrobe", "vehicle", "ped", "weapon", "prop", "anim", "natives")
SEARCH_LIMIT_MIN = 1
SEARCH_LIMIT_MAX = 100
SEARCH_LIMIT_DEFAULT = 25

_REPO_ROOT = pathlib.Path(__file__).resolve().parents[2]
_ASSET_CACHE: Optional[dict[str, list[dict[str, Any]]]] = None

_CSTRING_RE = re.compile(r'"((?:\\.|[^"\\])*)"')
_WARDROBE_ITEM_RE = re.compile(
    r"\{\s*(0x[0-9A-Fa-f]+)u\s*,\s*(\d+)u\s*,\s*(\d+)u\s*,\s*(\d+)u\s*,\s*(\d+)u\s*\}"
)
_PROP_GROUP_RE = re.compile(
    r'\{\s*"((?:\\.|[^"\\])*)"\s*,\s*(\d+)u\s*,\s*(\d+)u\s*\}'
)
_PROP_RE = re.compile(
    r'\{\s*(0x[0-9A-Fa-f]+)ULL\s*,\s*"((?:\\.|[^"\\])*)"\s*,\s*"((?:\\.|[^"\\])*)"\s*\}'
)
_VARIANT_RE = re.compile(
    r'\{\s*"((?:\\.|[^"\\])*)"\s*,\s*(0x[0-9A-Fa-f]+)u\s*\}'
)
_WEAPON_RE = re.compile(
    r'\{\s*(0x[0-9A-Fa-f]+)u\s*,\s*"((?:\\.|[^"\\])*)"\s*,\s*"((?:\\.|[^"\\])*)"\s*,\s*(\d+)u\s*\}'
)
_VEHICLE_RE = re.compile(
    r'\{\s*"((?:\\.|[^"\\])*)"\s*,\s*"((?:\\.|[^"\\])*)"\s*,\s*"((?:\\.|[^"\\])*)"\s*,\s*'
    r"(0x[0-9A-Fa-f]+)ULL\s*,\s*(true|false)\s*\}"
)
_PED_CAT_RE = re.compile(
    r'\{\s*"((?:\\.|[^"\\])*)"\s*,\s*(\d+)u\s*,\s*(\d+)u\s*\}'
)
_PED_RE = re.compile(
    r'\{\s*"((?:\\.|[^"\\])*)"\s*,\s*(\d+)u\s*,\s*(0x[0-9A-Fa-f]+)ULL'
    r'(?:\s*,\s*"((?:\\.|[^"\\])*)")?\s*\}'
)
_ANIM_RE = re.compile(
    r'\{\s*"((?:\\.|[^"\\])*)"\s*,\s*"((?:\\.|[^"\\])*)"\s*,\s*"((?:\\.|[^"\\])*)"\s*,\s*'
    r'"((?:\\.|[^"\\])*)"\s*,\s*(0x[0-9A-Fa-f]+)u\s*,\s*"((?:\\.|[^"\\])*)"\s*\}'
)


def _unescape_c_string(text: str) -> str:
    out: list[str] = []
    i = 0
    while i < len(text):
        if text[i] != "\\" or i + 1 >= len(text):
            out.append(text[i])
            i += 1
            continue
        nxt = text[i + 1]
        mapped = {"n": "\n", "t": "\t", "r": "\r", "\\": "\\", '"': '"', "'": "'"}.get(nxt)
        if mapped is not None:
            out.append(mapped)
            i += 2
            continue
        if nxt == "x" and i + 3 < len(text):
            try:
                out.append(chr(int(text[i + 2 : i + 4], 16)))
                i += 4
                continue
            except ValueError:
                pass
        out.append(nxt)
        i += 2
    return "".join(out)


def _strip_cpp_comments(text: str) -> str:
    out: list[str] = []
    i = 0
    in_str = False
    esc = False
    n = len(text)
    while i < n:
        ch = text[i]
        if in_str:
            out.append(ch)
            if esc:
                esc = False
            elif ch == "\\":
                esc = True
            elif ch == '"':
                in_str = False
            i += 1
            continue
        if ch == '"':
            in_str = True
            out.append(ch)
            i += 1
            continue
        if ch == "/" and i + 1 < n and text[i + 1] == "/":
            i += 2
            while i < n and text[i] not in "\r\n":
                i += 1
            continue
        if ch == "/" and i + 1 < n and text[i + 1] == "*":
            end = text.find("*/", i + 2)
            i = n if end < 0 else end + 2
            continue
        out.append(ch)
        i += 1
    return "".join(out)


def _extract_initializer(text: str, marker: str) -> str:
    idx = text.find(marker)
    if idx < 0:
        raise ValueError(f"catalog marker missing: {marker}")
    start = text.find("{", idx)
    if start < 0:
        raise ValueError(f"catalog initializer missing: {marker}")
    depth = 0
    in_str = False
    esc = False
    for i in range(start, len(text)):
        ch = text[i]
        if in_str:
            if esc:
                esc = False
            elif ch == "\\":
                esc = True
            elif ch == '"':
                in_str = False
            continue
        if ch == '"':
            in_str = True
        elif ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0:
                return text[start + 1 : i]
    raise ValueError(f"catalog initializer not closed: {marker}")


def _read_catalog(path: pathlib.Path) -> str:
    if not path.is_file():
        raise ValueError(f"catalog file missing: {path}")
    return path.read_text(encoding="utf-8", errors="replace")


def _fmt_hash(value: int, bits: int) -> str:
    width = 8 if bits <= 32 else 16
    mask = (1 << (width * 4)) - 1
    return f"0x{value & mask:0{width}X}"


def _parse_hash(token: str) -> int:
    return int(token, 16)


def _c_strings(block: str) -> list[str]:
    return [_unescape_c_string(m.group(1)) for m in _CSTRING_RE.finditer(block)]


def _row(category: str, name: str, hash_text: str, extra: dict[str, Any]) -> dict[str, Any]:
    public_extra = {key: value for key, value in extra.items() if value not in ("", None)}
    parts = [name, hash_text]
    if hash_text.lower().startswith("0x"):
        parts.append(hash_text[2:])
    for value in public_extra.values():
        if isinstance(value, str):
            parts.append(value)
    blob = "\n".join(parts).lower()
    return {
        "category": category,
        "name": name,
        "hash": hash_text,
        "extra": public_extra,
        "_blob": blob,
    }


def _require_rows(category: str, rows: list[dict[str, Any]], minimum: int) -> list[dict[str, Any]]:
    if len(rows) < minimum:
        raise ValueError(f"catalog '{category}' parsed {len(rows)} rows (expected at least {minimum})")
    return rows


def _group_name(groups: list[tuple[str, int, int]], index: int) -> str:
    for name, first, count in groups:
        if first <= index < first + count:
            return name
    return ""


def _parse_wardrobe(text: str) -> list[dict[str, Any]]:
    body = _strip_cpp_comments(text)
    categories = _c_strings(_extract_initializer(body, "kWardrobeCategories"))
    strings = _c_strings(_extract_initializer(body, "kWardrobeStrings"))
    items_body = _extract_initializer(body, "kWardrobeItems")
    rows: list[dict[str, Any]] = []
    for match in _WARDROBE_ITEM_RE.finditer(items_body):
        item_hash = _parse_hash(match.group(1))
        category_idx = int(match.group(2))
        name_idx = int(match.group(3))
        variant_idx = int(match.group(4))
        gender = int(match.group(5))
        base = strings[name_idx] if 0 <= name_idx < len(strings) else ""
        group = categories[category_idx] if 0 <= category_idx < len(categories) else ""
        if base:
            label = base
        else:
            kind = "Outfit" if group == "Outfits & Uniforms" else "Item"
            label = f"{kind} {_fmt_hash(item_hash, 32)}"
        variant = ""
        if variant_idx != 0 and 0 <= variant_idx < len(strings):
            variant = strings[variant_idx]
            if variant:
                label = f"{label} ({variant})"
        gender_name = {0: "any", 1: "male", 2: "female"}.get(gender, str(gender))
        rows.append(
            _row(
                "wardrobe",
                label,
                _fmt_hash(item_hash, 32),
                {"group": group, "variant": variant, "gender": gender_name},
            )
        )
    return _require_rows("wardrobe", rows, 1000)


def _parse_vehicles(text: str) -> list[dict[str, Any]]:
    body = _strip_cpp_comments(_extract_initializer(text, "kVehicleCatalog"))
    rows: list[dict[str, Any]] = []
    for match in _VEHICLE_RE.finditer(body):
        model, display, group, hash_token, verified = match.groups()
        rows.append(
            _row(
                "vehicle",
                _unescape_c_string(display),
                _fmt_hash(_parse_hash(hash_token), 64),
                {
                    "model": _unescape_c_string(model),
                    "group": _unescape_c_string(group),
                    "verified": verified == "true",
                },
            )
        )
    return _require_rows("vehicle", rows, 100)


def _parse_peds(text: str) -> list[dict[str, Any]]:
    stripped = _strip_cpp_comments(text)
    groups = [
        (_unescape_c_string(name), int(first), int(count))
        for name, first, count in _PED_CAT_RE.findall(_extract_initializer(stripped, "kPedCategories"))
    ]
    rows: list[dict[str, Any]] = []
    for index, match in enumerate(_PED_RE.finditer(_extract_initializer(stripped, "kPedCatalog"))):
        model = _unescape_c_string(match.group(1))
        display = _unescape_c_string(match.group(4)) if match.group(4) else ""
        rows.append(
            _row(
                "ped",
                display or model,
                _fmt_hash(_parse_hash(match.group(3)), 64),
                {"model": model, "group": _group_name(groups, index)},
            )
        )
    return _require_rows("ped", rows, 1000)


def _parse_weapons(weapon_text: str, extra_text: str) -> list[dict[str, Any]]:
    body = _strip_cpp_comments(_extract_initializer(weapon_text, "kWeaponCatalog"))
    rows: list[dict[str, Any]] = []
    for match in _WEAPON_RE.finditer(body):
        rows.append(
            _row(
                "weapon",
                _unescape_c_string(match.group(2)),
                _fmt_hash(_parse_hash(match.group(1)), 32),
                {
                    "group": _unescape_c_string(match.group(3)),
                    "ammo": match.group(4),
                    "kind": "catalog",
                },
            )
        )
    coil = re.search(r"kCoilShocker\s*=\s*(0x[0-9A-Fa-f]+)u", weapon_text)
    if coil is None:
        raise ValueError("catalog marker missing: kCoilShocker")
    rows.append(
        _row(
            "weapon",
            "Coil Shocker",
            _fmt_hash(_parse_hash(coil.group(1)), 32),
            {"kind": "constant", "spec": "weaponspec_special_stungun_default"},
        )
    )
    variants = _strip_cpp_comments(_extract_initializer(extra_text, "inline constexpr Variant variants[]"))
    for match in _VARIANT_RE.finditer(variants):
        base = _fmt_hash(_parse_hash(match.group(2)), 32)
        rows.append(
            _row(
                "weapon",
                _unescape_c_string(match.group(1)),
                base,
                {"kind": "variant", "base": base},
            )
        )
    return _require_rows("weapon", rows, 100)


def _parse_props(text: str) -> list[dict[str, Any]]:
    stripped = _strip_cpp_comments(text)
    groups = [
        (_unescape_c_string(name), int(first), int(count))
        for name, first, count in _PROP_GROUP_RE.findall(
            _extract_initializer(stripped, "inline constexpr PropGroup groups[]")
        )
    ]
    rows: list[dict[str, Any]] = []
    for index, match in enumerate(
        _PROP_RE.finditer(_extract_initializer(stripped, "inline constexpr Prop props[]"))
    ):
        rows.append(
            _row(
                "prop",
                _unescape_c_string(match.group(3)),
                _fmt_hash(_parse_hash(match.group(1)), 64),
                {
                    "model": _unescape_c_string(match.group(2)),
                    "group": _group_name(groups, index),
                },
            )
        )
    return _require_rows("prop", rows, 1000)


def _parse_anims(text: str) -> list[dict[str, Any]]:
    body = _strip_cpp_comments(_extract_initializer(text, "kCuratedAnimPresets"))
    rows: list[dict[str, Any]] = []
    for match in _ANIM_RE.finditer(body):
        rows.append(
            _row(
                "anim",
                _unescape_c_string(match.group(2)),
                _fmt_hash(_parse_hash(match.group(5)), 32),
                {
                    "id": _unescape_c_string(match.group(1)),
                    "raw_key": _unescape_c_string(match.group(4)),
                    "tag": _unescape_c_string(match.group(6)),
                    "group": _unescape_c_string(match.group(3)),
                },
            )
        )
    return _require_rows("anim", rows, 40)


def _parse_natives(path: pathlib.Path) -> list[dict[str, Any]]:
    try:
        payload = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        raise ValueError(f"native map unreadable: {path}") from exc
    natives = payload.get("natives") if isinstance(payload, dict) else None
    if not isinstance(natives, list):
        raise ValueError("native map missing natives array")
    rows: list[dict[str, Any]] = []
    for entry in natives:
        if not isinstance(entry, dict):
            continue
        name = entry.get("name")
        hash_text = entry.get("hash")
        if not isinstance(name, str) or not isinstance(hash_text, str):
            continue
        try:
            formatted = _fmt_hash(_parse_hash(hash_text), 64)
        except ValueError:
            continue
        namespace = name.split("::", 1)[0] if "::" in name else ""
        rva = entry.get("rva")
        rows.append(
            _row(
                "natives",
                name,
                formatted,
                {"rva": rva.upper() if isinstance(rva, str) else "", "namespace": namespace},
            )
        )
    return _require_rows("natives", rows, 1000)


def _load_asset_catalogs() -> dict[str, list[dict[str, Any]]]:
    global _ASSET_CACHE
    if _ASSET_CACHE is not None:
        return _ASSET_CACHE
    menu = _REPO_ROOT / "plugins" / "vise-menu" / "src"
    extra = _read_catalog(menu / "extra_catalog_data.hpp")
    catalogs = {
        "wardrobe": _parse_wardrobe(_read_catalog(menu / "wardrobe_catalog_data.hpp")),
        "vehicle": _parse_vehicles(_read_catalog(menu / "vehicle_catalog.hpp")),
        "ped": _parse_peds(_read_catalog(menu / "ped_catalog_data.hpp")),
        "weapon": _parse_weapons(_read_catalog(menu / "weapon_catalog.hpp"), extra),
        "prop": _parse_props(extra),
        "anim": _parse_anims(_read_catalog(menu / "anim_player.hpp")),
        "natives": _parse_natives(_REPO_ROOT / "profiles" / "natives.1.0.2.1.json"),
    }
    _ASSET_CACHE = catalogs
    return catalogs


def _clamp_search_limit(limit: Any) -> int:
    if isinstance(limit, bool) or not isinstance(limit, int):
        try:
            if isinstance(limit, bool):
                raise ValueError
            limit = int(limit)
        except (TypeError, ValueError) as exc:
            raise ValueError("limit must be an integer") from exc
    if limit < SEARCH_LIMIT_MIN:
        return SEARCH_LIMIT_MIN
    if limit > SEARCH_LIMIT_MAX:
        return SEARCH_LIMIT_MAX
    return limit


def _normalize_category(category: str) -> str:
    name = category.strip().lower()
    if name == "all" or name in ASSET_CATEGORIES:
        return name
    raise ValueError(f"Unknown asset category: {category!r}")


def search_assets(query: str, category: str = "all", limit: int = SEARCH_LIMIT_DEFAULT) -> dict[str, Any]:
    """Search checked-in VISE catalogs. Empty queries return no rows."""
    if not isinstance(query, str):
        raise ValueError("Missing required string parameter 'query'.")
    selected = _normalize_category(category if isinstance(category, str) else "")
    clamped = _clamp_search_limit(limit)
    needle = query.strip().lower()
    if not needle:
        return {"query": "", "category": selected, "total_matches": 0, "results": []}
    catalogs = _load_asset_catalogs()
    names = ASSET_CATEGORIES if selected == "all" else (selected,)
    matches: list[dict[str, Any]] = []
    for name in names:
        for row in catalogs[name]:
            if needle in row["_blob"]:
                matches.append(
                    {
                        "category": row["category"],
                        "name": row["name"],
                        "hash": row["hash"],
                        "extra": row["extra"],
                    }
                )
    return {
        "query": query,
        "category": selected,
        "total_matches": len(matches),
        "results": matches[:clamped],
    }


# ---------------------------------------------------------------------------
# MCP Tool Registry & Dispatch
# ---------------------------------------------------------------------------

TOOL_DEFINITIONS: list[dict[str, Any]] = [
    {
        "name": "vise_status",
        "description": (
            "Check live VI + VISE DevBridge health (version, build, FPS, tick count, "
            "game thread, DX12 overlay, Luau eval readiness/fault state) and list plugins "
            "with loaded/faulted state."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {},
            "additionalProperties": False,
        },
    },
    {
        "name": "vise_screenshot",
        "description": (
            "Capture a live game screenshot and return it as a PNG image block plus metadata. "
            "Use scope='game' (default) for a clean game/title frame via pengvin_card_grab; "
            "this omits VISE/mod overlays, menus and HUD. Use scope='composited' when you need "
            "to see VISE or other mod overlays/menus/HUD; it captures the game window/output "
            "through Wayland or X11 and may include overlays. Never assume game scope shows mod "
            "windows: request composited when verifying mod UI. The response includes backend, "
            "scope, crop and overlays_included metadata."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "scope": {
                    "type": "string",
                    "enum": ["game", "composited"],
                    "description": (
                        "'game' (default) = clean game/title frame without mod overlays "
                        "(pengvin_card_grab). 'composited' = visible game window/output with "
                        "VISE/mod overlays and menus (Wayland/X11)."
                    ),
                    "default": "game",
                },
                "max_width": {
                    "type": "integer",
                    "description": "Maximum output width in pixels (default 1280).",
                    "default": 1280,
                    "minimum": 64,
                    "maximum": 7680,
                },
                "save_path": {
                    "type": "string",
                    "description": (
                        "Optional new .png path inside the working directory (or "
                        "VISE_SCREENSHOT_DIR); existing files are not overwritten."
                    ),
                },
                "format": {
                    "type": "string",
                    "enum": ["png", "json"],
                    "description": "Transport wire format from DevBridge (default 'png').",
                    "default": "png",
                },
            },
            "additionalProperties": False,
        },
    },
    {
        "name": "vise_eval",
        "description": (
            "Evaluate a Luau expression or multi-line script safely on VI's script tick "
            "thread. Returns serialized JSON result, captured print() lines, and any error. "
            "Requires 'Allow Luau eval' to be enabled in VISE settings; inspect tools below "
            "remain available when eval is disabled. Warning: a faulting/unsafe native call "
            "(for example a raw buffer for a script-array out-parameter, which can quarantine "
            "the Luau plugin) or a blocking native call inside eval can wedge the script tick "
            "thread and require restarting the game/VISE; check vise_status "
            "luau_plugin_faulted/luau_eval_stalled/luau_script_tick_stalled and avoid unsafe "
            "raw native out-parameters."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "code": {
                    "type": "string",
                    "description": "Luau expression or chunk to execute on the game thread.",
                },
                "timeout_ms": {
                    "type": "integer",
                    "description": "Execution timeout in milliseconds (50..10000, default 2000).",
                    "default": 2000,
                    "minimum": 50,
                    "maximum": 10000,
                },
            },
            "required": ["code"],
            "additionalProperties": False,
        },
    },
    {
        "name": "vise_logs",
        "description": (
            "Read live VISE host/plugin/Luau logs from the in-memory ring buffer, with "
            "cursor-based pagination (since), minimum level filter, and optional regex grep."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "since": {
                    "type": "integer",
                    "description": "Return log entries with seq >= since (default 0).",
                    "default": 0,
                    "minimum": 0,
                },
                "level": {
                    "type": "string",
                    "enum": list(VALID_LOG_LEVELS),
                    "description": "Minimum log level to include (default 'info').",
                    "default": "info",
                },
                "limit": {
                    "type": "integer",
                    "description": "Maximum number of log entries to return (default 200).",
                    "default": 200,
                    "minimum": 1,
                    "maximum": 5000,
                },
                "grep": {
                    "type": "string",
                    "description": "Optional case-insensitive regex filter applied to messages.",
                },
            },
            "additionalProperties": False,
        },
    },
    {
        "name": "vise_perf",
        "description": (
            "Inspect VISE frame timing, hitch counts, and top per-plugin/subsystem "
            "performance budget offenders."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "top": {
                    "type": "integer",
                    "description": "Number of top offending scopes to list (default 15).",
                    "default": 15,
                    "minimum": 1,
                    "maximum": 200,
                },
                "sort_by": {
                    "type": "string",
                    "enum": list(VALID_PERF_SORTS),
                    "description": "Metric to sort scopes by (default 'max_us').",
                    "default": "max_us",
                },
            },
            "additionalProperties": False,
        },
    },
    {
        "name": "vise_scripts",
        "description": "List all active and watched Luau mod scripts, memory usage, and errors.",
        "inputSchema": {
            "type": "object",
            "properties": {},
            "additionalProperties": False,
        },
    },
    {
        "name": "vise_menu_state",
        "description": (
            "Inspect live VISE Menu, HoverPreview (kind, target hash, phase, appearance collection, "
            "strip/restore/reapply counters), and player ped live outfit items from g_OutfitCollectionPool."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {},
            "additionalProperties": False,
        },
    },
    {
        "name": "vise_social_feed",
        "description": (
            "Read the custom social feed snapshot: profiles, posts, nested comments, likes, "
            "and whether the 1.0.2.1 catalog prologue matched. The phone feed is not written."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {},
            "additionalProperties": False,
        },
    },
    {
        "name": "vise_reload",
        "description": "Trigger an immediate hot-reload of watched Luau scripts in VISE.",
        "inputSchema": {
            "type": "object",
            "properties": {},
            "additionalProperties": False,
        },
    },
    {
        "name": "vise_inspect_player",
        "description": (
            "Inspect the live local player ped (coords, heading, 64-bit model hash, health, "
            "max health, alive state, wanted level, and current vehicle) using a fixed read-only "
            "query; available even when arbitrary Luau eval is disabled."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "timeout_ms": {
                    "type": "integer",
                    "description": "Eval timeout in milliseconds (default 2000).",
                    "default": 2000,
                    "minimum": 50,
                    "maximum": 10000,
                },
            },
            "additionalProperties": False,
        },
    },
    {
        "name": "vise_inspect_anim",
        "description": (
            "Inspect animation dictionary existence, load state, active clip playback on "
            "the player ped, pose override service availability, and custom streamed .zcd packs; "
            "fixed read-only query available even when arbitrary Luau eval is disabled."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "dict": {
                    "type": ["string", "integer"],
                    "description": "Animation dictionary name or 32-bit hash (e.g. '0x374F036A').",
                },
                "clip": {
                    "type": ["string", "integer"],
                    "description": "Optional animation clip name or 32-bit hash.",
                },
                "timeout_ms": {
                    "type": "integer",
                    "description": "Eval timeout in milliseconds (default 2000).",
                    "default": 2000,
                    "minimum": 50,
                    "maximum": 10000,
                },
            },
            "additionalProperties": False,
        },
    },
    {
        "name": "vise_crash_report",
        "description": (
            "Locate the newest VISE/runner crash log and vise.log on disk (works even when "
            "the game is offline/crashed) and extract exception code, faulting module+RVA, "
            "stack frames, and recent log tail."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "game_dir": {
                    "type": "string",
                    "description": "Optional runner/game directory override (else VISE_GAME_DIR or auto-discovered).",
                },
                "tail_lines": {
                    "type": "integer",
                    "description": "Number of tail lines to include (default 60).",
                    "default": 60,
                    "minimum": 5,
                    "maximum": 500,
                },
            },
            "additionalProperties": False,
        },
    },
    {
        "name": "vise_search_assets",
        "description": (
            "Search VISE's checked-in catalogs (wardrobe, vehicles, peds, weapons, props, "
            "curated anims, and the 1.0.2.1 native map) by case-insensitive substring. "
            "Works offline. An empty query returns no rows."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Substring matched against name, hash, and extra string fields.",
                },
                "category": {
                    "type": "string",
                    "description": "wardrobe, vehicle, ped, weapon, prop, anim, natives, or all.",
                    "default": "all",
                },
                "limit": {
                    "type": "integer",
                    "description": "Maximum rows to return. Clamped to 1..100 (default 25).",
                    "default": 25,
                    "minimum": 1,
                    "maximum": 100,
                },
            },
            "required": ["query"],
            "additionalProperties": False,
        },
    },
]


def _resolve_screenshot_save_path(raw: Any) -> pathlib.Path:
    """Validate a screenshot save_path without allowing arbitrary overwrites.

    Paths are confined to the MCP server working directory (or VISE_SCREENSHOT_DIR), must have a
    .png extension, and must not already exist.
    """
    if not isinstance(raw, str) or not raw.strip():
        raise ValueError("save_path must be a non-empty path string")
    base_raw = os.environ.get("VISE_SCREENSHOT_DIR", "").strip()
    base = pathlib.Path(base_raw).expanduser() if base_raw else pathlib.Path.cwd()
    try:
        base = base.resolve()
        base.mkdir(parents=True, exist_ok=True)
    except OSError as exc:
        raise ValueError(f"cannot use screenshot folder {base}: {exc}") from exc
    candidate = pathlib.Path(raw.strip()).expanduser()
    if not candidate.is_absolute():
        candidate = base / candidate
    try:
        resolved = candidate.resolve()
    except OSError as exc:
        raise ValueError(f"invalid save_path {raw!r}: {exc}") from exc
    if not resolved.is_relative_to(base):
        raise ValueError(f"save_path must stay inside {base}")
    if resolved == base or resolved.suffix.lower() != ".png":
        raise ValueError("save_path must be a .png file name")
    if resolved.exists():
        raise ValueError(f"refusing to overwrite existing file: {resolved}")
    return resolved


class ViseMcpServer:
    """JSON-RPC 2.0 MCP server exposing VISE DevBridge tools over stdio."""

    def __init__(
        self,
        client: DevBridgeClient,
        *,
        default_game_dir: Optional[str] = None,
    ) -> None:
        self.client = client
        self.default_game_dir = default_game_dir
        self._tool_handlers: dict[str, Callable[[dict[str, Any]], dict[str, Any]]] = {
            "vise_status": self._tool_status,
            "vise_screenshot": self._tool_screenshot,
            "vise_eval": self._tool_eval,
            "vise_logs": self._tool_logs,
            "vise_perf": self._tool_perf,
            "vise_scripts": self._tool_scripts,
            "vise_menu_state": self._tool_menu_state,
            "vise_social_feed": self._tool_social_feed,
            "vise_reload": self._tool_reload,
            "vise_inspect_player": self._tool_inspect_player,
            "vise_inspect_anim": self._tool_inspect_anim,
            "vise_crash_report": self._tool_crash_report,
            "vise_search_assets": self._tool_search_assets,
        }

    # --- Tool Implementations ---

    def _tool_status(self, _args: dict[str, Any]) -> dict[str, Any]:
        health = self.client.health()
        plugins_data: Optional[dict[str, Any]] = None
        plugins_error: Optional[str] = None
        try:
            plugins_data = self.client.plugins()
        except DevBridgeError as exc:
            plugins_error = str(exc)

        text = format_status(health, plugins_data)
        if plugins_error:
            text += f"\n  (plugins query failed: {plugins_error})"
        combined = {
            "health": health,
            "plugins": (plugins_data or {}).get("plugins", []),
        }
        if plugins_error:
            combined["plugins_error"] = plugins_error
        return {
            "content": [
                {"type": "text", "text": f"{text}\n\n```json\n{json.dumps(combined, indent=2)}\n```"}
            ],
            "isError": False,
        }

    def _tool_screenshot(self, args: dict[str, Any]) -> dict[str, Any]:
        max_width = int(args.get("max_width", 1280))
        fmt = str(args.get("format", "png"))
        scope = str(args.get("scope", "game"))
        save_path = args.get("save_path")

        shot = self.client.screenshot(max_width=max_width, fmt=fmt, scope=scope)
        saved_note = ""
        if save_path:
            out_path = _resolve_screenshot_save_path(save_path)
            out_path.parent.mkdir(parents=True, exist_ok=True)
            try:
                with open(out_path, "xb") as handle:
                    handle.write(shot.png_bytes)
            except FileExistsError as exc:
                raise ValueError(f"refusing to overwrite existing file: {out_path}") from exc
            saved_note = f", saved to {out_path}"

        meta = {
            "width": shot.width,
            "height": shot.height,
            "bytes": len(shot.png_bytes),
            "backend": shot.backend or "unknown",
            "scope": shot.scope or scope,
            "crop": shot.crop or "unknown",
            "overlays_included": shot.overlays_included,
        }
        summary = (
            f"Captured live screenshot: {shot.width}x{shot.height} PNG "
            f"({len(shot.png_bytes)} bytes{saved_note}); "
            f"backend={meta['backend']}, scope={meta['scope']}, crop={meta['crop']}, "
            f"overlays_included={str(meta['overlays_included']).lower()}\n"
            f"{json.dumps(meta, separators=(',', ':'))}"
        )
        return {
            "content": [
                {
                    "type": "image",
                    "data": shot.base64_data,
                    "mimeType": "image/png",
                },
                {
                    "type": "text",
                    "text": summary,
                },
            ],
            "isError": False,
        }

    def _tool_eval(self, args: dict[str, Any]) -> dict[str, Any]:
        code = args.get("code")
        if not isinstance(code, str) or not code.strip():
            raise ValueError("Missing required string parameter 'code'.")
        timeout_ms = int(args.get("timeout_ms", 2000))
        data = self.client.eval(code, timeout_ms=timeout_ms)
        text = format_eval(data)
        return {
            "content": [{"type": "text", "text": text}],
            "isError": not bool(data.get("ok", False)),
        }

    def _tool_logs(self, args: dict[str, Any]) -> dict[str, Any]:
        since = int(args.get("since", 0))
        level = str(args.get("level", "info"))
        limit = int(args.get("limit", 200))
        grep = args.get("grep")
        grep_str = str(grep) if grep is not None and str(grep) != "" else None

        data = self.client.logs(since=since, level=level, limit=limit)
        text, _ = format_logs(data, grep=grep_str)
        return {
            "content": [{"type": "text", "text": text}],
            "isError": False,
        }

    def _tool_perf(self, args: dict[str, Any]) -> dict[str, Any]:
        top = int(args.get("top", 15))
        sort_by = str(args.get("sort_by", "max_us"))
        data = self.client.perf()
        text = format_perf(data, top=top, sort_by=sort_by)
        return {
            "content": [
                {"type": "text", "text": f"{text}\n\n```json\n{json.dumps(data, indent=2)}\n```"}
            ],
            "isError": False,
        }

    def _tool_scripts(self, _args: dict[str, Any]) -> dict[str, Any]:
        data = self.client.scripts()
        text = format_scripts(data)
        return {
            "content": [{"type": "text", "text": text}],
            "isError": False,
        }

    def _tool_reload(self, _args: dict[str, Any]) -> dict[str, Any]:
        data = self.client.reload()
        reloaded = data.get("reloaded", 0)
        message = data.get("message", "")
        summary = f"Reloaded {reloaded} script(s)."
        if message:
            summary += f" {message}"
        return {
            "content": [{"type": "text", "text": f"{summary}\n{json.dumps(data, indent=2)}"}],
            "isError": not bool(data.get("ok", True)),
        }

    def _tool_inspect_player(self, _args: dict[str, Any]) -> dict[str, Any]:
        data = self.client.inspect_player()
        text = format_eval(data)
        return {
            "content": [{"type": "text", "text": text}],
            "isError": not bool(data.get("ok", False)),
        }

    def _tool_inspect_anim(self, args: dict[str, Any]) -> dict[str, Any]:
        dict_arg = args.get("dict")
        clip_arg = args.get("clip")
        data = self.client.inspect_anim(dict_arg, clip_arg)
        text = format_eval(data)
        return {
            "content": [{"type": "text", "text": text}],
            "isError": not bool(data.get("ok", False)),
        }

    def _tool_crash_report(self, args: dict[str, Any]) -> dict[str, Any]:
        game_dir = args.get("game_dir") or self.default_game_dir
        tail_lines = int(args.get("tail_lines", 60))
        report = collect_crash_report(
            str(game_dir) if game_dir else None,
            tail_lines=tail_lines,
        )
        text = format_crash_report(report)
        return {
            "content": [{"type": "text", "text": text}],
            "isError": not bool(report.get("ok", False)),
        }

    def _tool_search_assets(self, args: dict[str, Any]) -> dict[str, Any]:
        query = args.get("query")
        if not isinstance(query, str):
            raise ValueError("Missing required string parameter 'query'.")
        category = args.get("category", "all")
        if category is None:
            category = "all"
        if not isinstance(category, str):
            raise ValueError("Parameter 'category' must be a string.")
        limit = args.get("limit", SEARCH_LIMIT_DEFAULT)
        if limit is None:
            limit = SEARCH_LIMIT_DEFAULT
        payload = search_assets(query, category=category, limit=limit)
        return {
            "content": [{"type": "text", "text": json.dumps(payload, indent=2)}],
            "isError": False,
        }

    def _tool_social_feed(self, _args: dict[str, Any]) -> dict[str, Any]:
        data = self.client.social_feed()
        return {
            "content": [{"type": "text", "text": json.dumps(data, indent=2)}],
            "isError": not bool(data.get("ok", False)),
        }

    def _tool_menu_state(self, _args: dict[str, Any]) -> dict[str, Any]:
        data = self.client.menu_state()
        text = format_menu_state(data)
        return {
            "content": [
                {"type": "text", "text": f"{text}\n\n```json\n{json.dumps(data, indent=2)}\n```"}
            ],
            "isError": not bool(data.get("ok", False)),
        }

    # --- JSON-RPC 2.0 Protocol Handler ---

    @staticmethod
    def _error_response(
        req_id: Any, code: int, message: str, data: Optional[Any] = None
    ) -> dict[str, Any]:
        err: dict[str, Any] = {"code": code, "message": message}
        if data is not None:
            err["data"] = data
        return {"jsonrpc": "2.0", "id": req_id, "error": err}

    @staticmethod
    def _ok_response(req_id: Any, result: dict[str, Any]) -> dict[str, Any]:
        return {"jsonrpc": "2.0", "id": req_id, "result": result}

    def handle_message(self, message: dict[str, Any]) -> Optional[dict[str, Any]]:
        """Process a single JSON-RPC 2.0 message and return a response dict (or None for notifications)."""
        if not isinstance(message, dict):
            return self._error_response(None, -32600, "Invalid Request: expected JSON object")

        method = message.get("method")
        has_id = "id" in message
        req_id = message.get("id")
        params = message.get("params")
        if params is None:
            params = {}

        if not isinstance(method, str) or not method:
            if not has_id:
                return None
            return self._error_response(req_id, -32600, "Invalid Request: missing 'method'")

        # Notifications (no id) must never produce a JSON-RPC response.
        if not has_id or method.startswith("notifications/"):
            return None

        if method == "initialize":
            client_version = (
                params.get("protocolVersion") if isinstance(params, dict) else None
            )
            negotiated = (
                client_version
                if isinstance(client_version, str)
                and client_version in SUPPORTED_PROTOCOL_VERSIONS
                else DEFAULT_PROTOCOL_VERSION
            )
            return self._ok_response(
                req_id,
                {
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": {"listChanged": False},
                    },
                    "serverInfo": {
                        "name": SERVER_NAME,
                        "version": SERVER_VERSION,
                    },
                    "instructions": (
                        "VISE DevBridge MCP server for live VI debugging. "
                        "Use vise_status to verify connection, vise_screenshot to inspect "
                        "the live DX12 frame, vise_eval / vise_inspect_player / vise_inspect_anim "
                        "to run Luau diagnostics on the game thread, vise_logs & vise_perf for "
                        "telemetry, vise_reload for hot-reload, vise_crash_report for offline "
                        "crash triage, and vise_search_assets to search checked-in catalogs."
                    ),
                },
            )

        if method == "ping":
            return self._ok_response(req_id, {})

        if method == "shutdown":
            return self._ok_response(req_id, {})

        if method == "tools/list":
            return self._ok_response(req_id, {"tools": TOOL_DEFINITIONS})

        if method == "resources/list":
            return self._ok_response(req_id, {"resources": []})

        if method == "prompts/list":
            return self._ok_response(req_id, {"prompts": []})

        if method == "tools/call":
            if not isinstance(params, dict):
                return self._error_response(req_id, -32602, "Invalid params: expected object")
            tool_name = params.get("name")
            tool_args = params.get("arguments")
            if tool_args is None:
                tool_args = {}
            if not isinstance(tool_name, str) or tool_name not in self._tool_handlers:
                return self._error_response(
                    req_id, -32602, f"Unknown tool: {tool_name!r}"
                )
            if not isinstance(tool_args, dict):
                return self._error_response(
                    req_id, -32602, "Invalid tool arguments: expected object"
                )
            try:
                result = self._tool_handlers[tool_name](tool_args)
            except (DevBridgeError, ValueError, OSError) as exc:
                result = {
                    "content": [{"type": "text", "text": str(exc)}],
                    "isError": True,
                }
            except Exception as exc:  # pragma: no cover - defensive fallback
                result = {
                    "content": [{"type": "text", "text": f"Internal tool error: {exc}"}],
                    "isError": True,
                }
            return self._ok_response(req_id, result)

        return self._error_response(req_id, -32601, f"Method not found: {method}")


# ---------------------------------------------------------------------------
# Stdio Transport (tolerant of both newline-delimited JSON and Content-Length)
# ---------------------------------------------------------------------------


def read_framed_message(stream: BinaryIO) -> tuple[Optional[bytes], str]:
    """Read one JSON-RPC message from a binary stream.

    Returns (payload_bytes, framing_style) where framing_style is either
    'jsonl' (newline-delimited JSON) or 'content-length' (LSP-style headers).
    Returns (None, 'eof') on EOF.
    """
    while True:
        line = stream.readline()
        if not line:
            return None, "eof"
        stripped = line.strip()
        if not stripped:
            continue

        # Newline-delimited JSON (standard MCP stdio transport).
        if stripped.startswith((b"{", b"[")):
            return stripped, "jsonl"

        # Content-Length header framing.
        lower = stripped.lower()
        if lower.startswith(b"content-length:"):
            length_str = stripped.split(b":", 1)[1].strip()
            try:
                content_length = int(length_str)
            except ValueError as exc:
                raise ValueError(f"Invalid Content-Length header: {stripped!r}") from exc
            if content_length < 0 or content_length > 64 * 1024 * 1024:
                raise ValueError(f"Content-Length out of bounds: {content_length}")

            # Consume remaining headers until blank line.
            while True:
                hdr = stream.readline()
                if not hdr or hdr in (b"\r\n", b"\n"):
                    break

            payload = stream.read(content_length)
            if len(payload) < content_length:
                return None, "eof"
            return payload, "content-length"

        # Ignore unknown leading header lines until Content-Length or JSON arrives.
        if b":" in stripped:
            continue
        return stripped, "jsonl"


def write_framed_message(
    stream: BinaryIO,
    message: dict[str, Any],
    *,
    framing: str = "jsonl",
) -> None:
    """Write one JSON-RPC response using the selected framing style and flush."""
    encoded = json.dumps(message, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
    if framing == "content-length":
        header = f"Content-Length: {len(encoded)}\r\n\r\n".encode("ascii")
        stream.write(header)
        stream.write(encoded)
    else:
        stream.write(encoded + b"\n")
    stream.flush()


def serve_stdio(
    server: ViseMcpServer,
    in_stream: Optional[BinaryIO] = None,
    out_stream: Optional[BinaryIO] = None,
) -> int:
    """Run the MCP JSON-RPC stdio event loop until EOF."""
    stdin_buf = in_stream if in_stream is not None else sys.stdin.buffer
    stdout_buf = out_stream if out_stream is not None else sys.stdout.buffer

    while True:
        try:
            raw_payload, framing = read_framed_message(stdin_buf)
        except ValueError as exc:
            err = ViseMcpServer._error_response(None, -32700, f"Framing error: {exc}")
            write_framed_message(stdout_buf, err, framing="jsonl")
            continue

        if raw_payload is None:
            break

        try:
            msg = json.loads(raw_payload.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            err = ViseMcpServer._error_response(None, -32700, f"Parse error: {exc}")
            write_framed_message(stdout_buf, err, framing=framing)
            continue

        response = server.handle_message(msg)
        if response is not None:
            write_framed_message(stdout_buf, response, framing=framing)

    return 0


def _proxy_request_cli() -> int:
    """Internal one-shot HTTP request executed inside the game network namespace."""
    try:
        spec = json.loads(sys.stdin.buffer.read().decode("utf-8"))
        method = str(spec.get("method") or "GET")
        url = str(spec.get("url") or "")
        headers = spec.get("headers") if isinstance(spec.get("headers"), dict) else {}
        body_b64 = str(spec.get("body_b64") or "")
        body = base64.b64decode(body_b64) if body_b64 else None
        timeout = float(spec.get("timeout") or DEFAULT_TIMEOUT_S)
        if not url:
            raise ValueError("missing url")
        req = urllib.request.Request(
            url,
            data=body,
            headers={str(k): str(v) for k, v in headers.items()},
            method=method,
        )
        try:
            with _urlopen_no_proxy(req, max(0.5, timeout)) as resp:
                status = int(resp.getcode() or 200)
                resp_headers = {k.lower(): v for k, v in resp.headers.items()}
                raw = resp.read()
        except urllib.error.HTTPError as exc:
            status = int(exc.code)
            resp_headers = {k.lower(): v for k, v in exc.headers.items()} if exc.headers else {}
            raw = exc.read() if hasattr(exc, "read") else b""
        result = {
            "ok": True,
            "status": status,
            "headers": resp_headers,
            "body_b64": base64.b64encode(raw).decode("ascii"),
        }
        sys.stdout.write(json.dumps(result, separators=(",", ":")))
        return 0
    except (TimeoutError, socket.timeout) as exc:
        sys.stdout.write(json.dumps({
            "ok": False,
            "kind": "timeout",
            "error": f"request timed out: {exc}",
        }, separators=(",", ":")))
        return 1
    except urllib.error.URLError as exc:
        reason = getattr(exc, "reason", exc)
        is_timeout = isinstance(reason, (TimeoutError, socket.timeout)) or "timed out" in str(reason).lower()
        sys.stdout.write(json.dumps({
            "ok": False,
            "kind": "timeout" if is_timeout else "transport",
            "error": f"{type(reason).__name__}: {reason}",
        }, separators=(",", ":")))
        return 1
    except (ConnectionError, OSError) as exc:
        sys.stdout.write(json.dumps({
            "ok": False,
            "kind": "transport",
            "error": f"{type(exc).__name__}: {exc}",
        }, separators=(",", ":")))
        return 1
    except Exception as exc:
        sys.stdout.write(json.dumps({
            "ok": False,
            "kind": "transport",
            "error": str(exc),
        }, separators=(",", ":")))
        return 1


def build_arg_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="vise_mcp.py",
        description="VISE DevBridge MCP stdio server for live VI debugging and vision.",
    )
    parser.add_argument(
        "--url",
        default=None,
        help=f"DevBridge base URL (default: $VISE_DEV_BRIDGE_URL or {DEFAULT_URL})",
    )
    parser.add_argument(
        "--token",
        default=None,
        help="Optional bearer token (default: $VISE_DEV_BRIDGE_TOKEN)",
    )
    parser.add_argument(
        "--game-dir",
        default=None,
        help="Default game/runner directory for vise_crash_report (default: $VISE_GAME_DIR)",
    )
    parser.add_argument(
        "--timeout",
        type=float,
        default=DEFAULT_TIMEOUT_S,
        help=f"HTTP timeout in seconds (default: {DEFAULT_TIMEOUT_S})",
    )
    parser.add_argument(
        "--version",
        action="version",
        version=f"{SERVER_NAME} {SERVER_VERSION}",
    )
    return parser


def main(argv: Optional[list[str]] = None) -> int:
    if argv is None and len(sys.argv) > 1 and sys.argv[1] == "--proxy-request":
        return _proxy_request_cli()
    args = build_arg_parser().parse_args(argv)
    client = DevBridgeClient(
        base_url=args.url,
        token=args.token,
        timeout=args.timeout,
        game_dir=args.game_dir,
    )
    server = ViseMcpServer(client, default_game_dir=args.game_dir)
    return serve_stdio(server)


if __name__ == "__main__":
    raise SystemExit(main())
