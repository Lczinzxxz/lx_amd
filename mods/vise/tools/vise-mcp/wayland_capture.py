#!/usr/bin/env python3
"""Wayland screen capture helper for VISE DevBridge.

Uses the xdg-desktop-portal ScreenCast API (via Gio) plus gst-launch-1.0's
pipewiresrc to capture one composited frame. Authorization requires a one-time
user prompt; the resulting restore token is stored in VISE's data directory.
"""

from __future__ import annotations

import argparse
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import time
from typing import Any, Optional

import capture_image


PORTAL_BUS = "org.freedesktop.portal.Desktop"
PORTAL_PATH = "/org/freedesktop/portal/desktop"
SCREENCAST_IFACE = "org.freedesktop.portal.ScreenCast"


def _gi():
    try:
        import gi
        gi.require_version("Gio", "2.0")
        gi.require_version("GLib", "2.0")
        from gi.repository import Gio, GLib
    except Exception as exc:  # pragma: no cover - depends on host packages
        raise RuntimeError(
            "Wayland portal capture needs PyGObject (python3-gi) with Gio/GLib"
        ) from exc
    return Gio, GLib


def _gst_launch() -> Optional[str]:
    return shutil.which("gst-launch-1.0")


def _game_dirs(explicit: Optional[str]) -> list[pathlib.Path]:
    roots: list[pathlib.Path] = []
    if explicit and explicit.strip():
        roots.append(pathlib.Path(explicit.strip()).expanduser())
    env_dir = os.environ.get("VISE_GAME_DIR", "").strip()
    if env_dir:
        roots.append(pathlib.Path(env_dir).expanduser())
    out = []
    seen = set()
    for root in roots:
        for candidate in (root, root / ".pengvin"):
            try:
                key = str(candidate.resolve())
            except OSError:
                continue
            if key not in seen and candidate.is_dir():
                seen.add(key)
                out.append(candidate)
    return out


def _vise_data_dir(game_dir: Optional[str]) -> pathlib.Path:
    dirs = _game_dirs(game_dir)
    if not dirs:
        raise RuntimeError(
            "Cannot locate PengVIn mods/game directory; pass --game-dir or set VISE_GAME_DIR"
        )
    root = dirs[0]
    pengvin = root if root.name == ".pengvin" else root / ".pengvin"
    data = pengvin / "data"
    # Prefer the mod data directory that owns devbridge.json or an existing token.
    try:
        candidates = sorted(
            (p for p in data.iterdir() if p.is_dir()),
            key=lambda p: p.stat().st_mtime,
            reverse=True,
        )
    except OSError:
        candidates = []
    for candidate in candidates:
        if (candidate / "devbridge.json").is_file() or (candidate / "portal-restore.token").is_file():
            return candidate
    for name in ("pengvin-vise-mod-fork", "vise"):
        if (data / name).is_dir():
            return data / name
    return data / "pengvin-vise-mod-fork"


def _token_path(game_dir: Optional[str]) -> pathlib.Path:
    return _vise_data_dir(game_dir) / "portal-restore.token"


def _variant(value: Any):
    Gio, GLib = _gi()
    if isinstance(value, bool):
        return GLib.Variant("b", value)
    if isinstance(value, int):
        return GLib.Variant("u", value)
    if isinstance(value, str):
        return GLib.Variant("s", value)
    if isinstance(value, dict):
        return GLib.Variant("a{sv}", {str(k): _variant(v) for k, v in value.items()})
    raise TypeError(f"unsupported portal option type: {type(value)!r}")


class PortalSession:
    def __init__(self, game_dir: Optional[str]) -> None:
        self.Gio, self.GLib = _gi()
        self.game_dir = game_dir
        self.conn = self.Gio.bus_get_sync(self.Gio.BusType.SESSION, None)
        self.sender = self.conn.get_unique_name()[1:].replace(".", "_")
        self.counter = 0
        self.session_handle: Optional[str] = None
        self.restore_token: Optional[str] = self._load_token()
        self.node_id: Optional[int] = None

    def _load_token(self) -> Optional[str]:
        try:
            text = _token_path(self.game_dir).read_text(encoding="utf-8").strip()
            return text or None
        except OSError:
            return None

    def _save_token(self, token: Optional[str]) -> None:
        if not token:
            return
        path = _token_path(self.game_dir)
        try:
            path.parent.mkdir(parents=True, exist_ok=True)
            tmp = path.with_suffix(".tmp")
            tmp.write_text(token, encoding="utf-8")
            os.chmod(tmp, 0o600)
            os.replace(tmp, path)
        except OSError:
            pass

    def _request(self, iface: str, method: str, params, reply_sig: str) -> dict[str, Any]:
        Gio, GLib = self.Gio, self.GLib
        handle_token = None
        try:
            unpacked = params.unpack()
            if isinstance(unpacked, tuple) and unpacked and isinstance(unpacked[-1], dict):
                handle_token = unpacked[-1].get("handle_token")
        except Exception:
            handle_token = None
        if not isinstance(handle_token, str) or not handle_token:
            self.counter += 1
            handle_token = f"vise_{os.getpid()}_{int(time.time() * 1000)}_{self.counter}"
        request_path = f"{PORTAL_PATH}/request/{self.sender}/{handle_token}"

        loop = GLib.MainLoop()
        state: dict[str, Any] = {"done": False, "response": None, "results": {}}

        def on_response(conn, sender, obj_path, interface, signal, parameters):
            try:
                response, results = parameters.unpack()
            except Exception:
                response, results = 2, {}
            state["done"] = True
            state["response"] = int(response)
            state["results"] = results if isinstance(results, dict) else {}
            loop.quit()

        sub = self.conn.signal_subscribe(
            PORTAL_BUS,
            "org.freedesktop.portal.Request",
            "Response",
            request_path,
            None,
            Gio.DBusSignalFlags.NONE,
            on_response,
        )
        timeout_id = GLib.timeout_add_seconds(180, loop.quit)
        try:
            self.conn.call_sync(
                PORTAL_BUS,
                PORTAL_PATH,
                iface,
                method,
                params,
                GLib.VariantType.new(reply_sig),
                Gio.DBusCallFlags.NONE,
                30000,
                None,
            )
            if not state["done"]:
                loop.run()
        finally:
            GLib.source_remove(timeout_id)
            self.conn.signal_unsubscribe(sub)
        if not state["done"]:
            raise RuntimeError(f"portal {method} timed out")
        if state["response"] != 0:
            raise RuntimeError(
                f"portal {method} was cancelled or failed (response={state['response']})"
            )
        return state["results"]

    def open(self, interactive: bool) -> int:
        GLib = self.GLib
        # CreateSession
        session_token = f"vise_session_{os.getpid()}_{int(time.time())}"
        opts = {
            "handle_token": f"vise_{os.getpid()}_{int(time.time() * 1000)}_0",
            "session_handle_token": session_token,
        }
        results = self._request(
            SCREENCAST_IFACE,
            "CreateSession",
            GLib.Variant("(a{sv})", ({"handle_token": _variant(opts["handle_token"]),
                                    "session_handle_token": _variant(opts["session_handle_token"])},)),
            "(o)",
        )
        self.session_handle = str(results.get("session_handle") or "")
        if not self.session_handle:
            raise RuntimeError("portal CreateSession returned no session_handle")

        # SelectSources: WINDOW source (2), single selection, persistent if token supported.
        source_opts: dict[str, Any] = {
            "handle_token": f"vise_{os.getpid()}_{int(time.time() * 1000)}_1",
            "types": 2,  # WINDOW
            "multiple": False,
            "cursor_mode": 1,
            "persist_mode": 2,
        }
        if self.restore_token:
            source_opts["restore_token"] = self.restore_token
            source_opts["persist_mode"] = 2
        select_opts = {k: _variant(v) for k, v in source_opts.items()}
        self._request(
            SCREENCAST_IFACE,
            "SelectSources",
            GLib.Variant("(oa{sv})", (self.session_handle, select_opts)),
            "(o)",
        )

        # Start
        start_handle = f"vise_{os.getpid()}_{int(time.time() * 1000)}_2"
        start_results = self._request(
            SCREENCAST_IFACE,
            "Start",
            GLib.Variant(
                "(osa{sv})",
                (
                    self.session_handle,
                    "",
                    {"handle_token": _variant(start_handle)},
                ),
            ),
            "(o)",
        )
        token = start_results.get("restore_token")
        if isinstance(token, str) and token:
            self.restore_token = token
            self._save_token(token)
        streams = start_results.get("streams") or []
        if not streams:
            raise RuntimeError("portal Start returned no streams")
        first = streams[0]
        node = first[0] if isinstance(first, (list, tuple)) else None
        if not isinstance(node, int) or node <= 0:
            raise RuntimeError(f"portal Start returned invalid stream: {first!r}")
        self.node_id = node
        return node

    def close(self) -> None:
        if not self.session_handle:
            return
        try:
            Gio, GLib = self.Gio, self.GLib
            self.conn.call_sync(
                PORTAL_BUS,
                self.session_handle,
                "org.freedesktop.portal.Session",
                "Close",
                None,
                None,
                Gio.DBusCallFlags.NONE,
                3000,
                None,
            )
        except Exception:
            pass
        self.session_handle = None


def _capture_node_to_png(node: int, out_path: pathlib.Path) -> None:
    gst = _gst_launch()
    if not gst:
        raise RuntimeError("gst-launch-1.0 is required for Wayland portal capture")
    tmp = out_path.with_suffix(".portal.tmp.png")
    if tmp.exists():
        tmp.unlink()
    cmd = [
        gst,
        "-q",
        "pipewiresrc",
        f"path={node}",
        "num-buffers=1",
        "!",
        "videoconvert",
        "!",
        "pngenc",
        "snapshot=true",
        "!",
        "filesink",
        f"location={tmp}",
    ]
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, timeout=25)
    except subprocess.TimeoutExpired as exc:
        raise RuntimeError("timed out capturing PipeWire frame") from exc
    if proc.returncode != 0 or not tmp.is_file() or tmp.stat().st_size == 0:
        err = (proc.stderr or proc.stdout or "").strip()[:400]
        try:
            tmp.unlink()
        except OSError:
            pass
        raise RuntimeError(f"gst-launch pipewiresrc capture failed: {err}")
    os.replace(tmp, out_path)


def authorize(game_dir: Optional[str]) -> None:
    session = PortalSession(game_dir)
    try:
        session.open(interactive=True)
        if not session.restore_token:
            raise RuntimeError(
                "portal started but returned no restore_token (compositor may not support persistence)"
            )
        print("Wayland ScreenCast authorized; restore token saved.")
    finally:
        session.close()


def capture(out_path: pathlib.Path, game_dir: Optional[str], max_width: int = 0) -> dict[str, Any]:
    token = None
    try:
        token = _token_path(game_dir).read_text(encoding="utf-8").strip()
    except OSError:
        token = None
    if not token:
        raise RuntimeError(
            "Wayland portal not authorized yet. Run: "
            "python3 tools/vise-mcp/vise_debug.py authorize-wayland"
        )
    session = PortalSession(game_dir)
    try:
        node = session.open(interactive=False)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        _capture_node_to_png(node, out_path)
        raw, width, height = capture_image.maybe_downscale_png(out_path.read_bytes(), max_width)
        if width and height:
            out_path.write_bytes(raw)
        return {
            "ok": True,
            "backend": "wayland_portal",
            "scope": "composited",
            "crop": "window",
            "overlays_included": True,
            "width": width,
            "height": height,
            "path": str(out_path),
            "bytes": out_path.stat().st_size,
        }
    finally:
        session.close()


def main(argv: Optional[list[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="Wayland portal capture helper for VISE")
    parser.add_argument("--game-dir", default=None)
    parser.add_argument("--max-width", type=int, default=0)
    sub = parser.add_subparsers(dest="cmd", required=True)
    sub.add_parser("authorize")
    p_cap = sub.add_parser("capture")
    p_cap.add_argument("out")
    args = parser.parse_args(argv)
    try:
        if args.cmd == "authorize":
            authorize(args.game_dir)
        else:
            max_width = max(64, min(7680, args.max_width)) if args.max_width and args.max_width > 0 else 0
            meta = capture(pathlib.Path(args.out).expanduser(), args.game_dir, max_width=max_width)
            print(json.dumps(meta))
        return 0
    except Exception as exc:
        print(f"wayland_capture: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
