#!/usr/bin/env python3
"""Offline unit tests for the PengVIn fork's MCP discovery, screenshot metadata and inspect routing."""

from __future__ import annotations

import base64
import http.server
import json
import os
import pathlib
import struct
import sys
import tempfile
import threading
import unittest
import urllib.parse
import zlib
from unittest import mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import capture_image
import vise_mcp


def _png(width: int = 2, height: int = 1) -> bytes:
    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    raw = b"".join(b"\x00" + b"\xff\x00\x00\xff" * width for _ in range(height))
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(raw))
        + chunk(b"IEND", b"")
    )


class MockDevBridge(http.server.BaseHTTPRequestHandler):
    requests: list[tuple[str, str, str, bytes]] = []
    auth_headers: list[str] = []
    png = _png(2, 1)

    def log_message(self, fmt, *args):  # silence
        pass

    def do_GET(self):  # noqa: N802
        MockDevBridge.requests.append(("GET", self.path, "", b""))
        MockDevBridge.auth_headers.append(self.headers.get("Authorization", ""))
        parsed = urllib.parse.urlparse(self.path)
        query = urllib.parse.parse_qs(parsed.query)
        if parsed.path == "/v1/health":
            body = json.dumps({"ok": True, "vise_version": "0.9.1", "screenshot_backend": "auto"}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if parsed.path == "/v1/inspect/player":
            body = json.dumps({"ok": True, "result": {"available": True, "health": 100}}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if parsed.path == "/v1/inspect/anim":
            body = json.dumps({"ok": True, "result": {"dict": query.get("dict", [None])[0]}}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if parsed.path == "/v1/screenshot":
            scope = query.get("scope", ["game"])[0]
            body = self.png
            self.send_response(200)
            self.send_header("Content-Type", "image/png")
            self.send_header("X-Vise-Width", "2")
            self.send_header("X-Vise-Height", "1")
            self.send_header("X-Vise-Backend", "x11" if scope == "composited" else "pengvin_card_grab")
            self.send_header("X-Vise-Scope", scope)
            self.send_header("X-Vise-Crop", "window" if scope == "composited" else "full")
            self.send_header("X-Vise-Overlays", "true" if scope == "composited" else "false")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        self.send_response(404)
        self.end_headers()


class ForkToolsTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), MockDevBridge)
        cls.port = cls.server.server_address[1]
        cls.thread = threading.Thread(target=cls.server.serve_forever, daemon=True)
        cls.thread.start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()

    def setUp(self):
        MockDevBridge.requests.clear()
        MockDevBridge.auth_headers.clear()

    def test_port_file_discovery_ignores_stale_pid(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            data = root / ".pengvin/data/pengvin-vise-mod-fork"
            data.mkdir(parents=True)
            path = data / "devbridge.json"
            path.write_text(json.dumps({"port": 19699, "pid": 99999999}), encoding="utf-8")
            self.assertIsNone(vise_mcp.discover_port_file(str(root)))
            path.write_text(json.dumps({"port": 19671, "pid": os.getpid(), "fallback": True}), encoding="utf-8")
            found = vise_mcp.discover_port_file(str(root))
            self.assertIsNotNone(found)
            self.assertEqual(found["port"], 19671)

    def test_resolve_default_url_prefers_explicit_env_then_port_file(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            data = root / ".pengvin/data/pengvin-vise-mod-fork"
            data.mkdir(parents=True)
            (data / "devbridge.json").write_text(
                json.dumps({"port": 19661, "pid": os.getpid()}), encoding="utf-8"
            )
            old = {k: os.environ.get(k) for k in ("VISE_DEV_BRIDGE_URL", "VISE_DEV_BRIDGE_PORT", "VISE_GAME_DIR")}
            try:
                for k in old:
                    os.environ.pop(k, None)
                os.environ["VISE_GAME_DIR"] = str(root)
                self.assertEqual(vise_mcp.resolve_default_url(), "http://127.0.0.1:19661")
                os.environ["VISE_DEV_BRIDGE_PORT"] = "19670"
                self.assertEqual(vise_mcp.resolve_default_url(), "http://127.0.0.1:19670")
                os.environ["VISE_DEV_BRIDGE_URL"] = "http://127.0.0.1:20000/"
                self.assertEqual(vise_mcp.resolve_default_url(), "http://127.0.0.1:20000")
            finally:
                for k, v in old.items():
                    if v is None:
                        os.environ.pop(k, None)
                    else:
                        os.environ[k] = v

    def test_discovery_token_is_sent_and_refreshed(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            data = root / ".pengvin/data/pengvin-vise-mod-fork"
            data.mkdir(parents=True)
            path = data / "devbridge.json"
            path.write_text(
                json.dumps({"port": self.port, "pid": os.getpid(), "token": "tok123"}),
                encoding="utf-8",
            )
            old_env = {k: os.environ.pop(k, None) for k in ("VISE_DEV_BRIDGE_TOKEN", "VISE_DEV_BRIDGE_URL", "VISE_DEV_BRIDGE_PORT")}
            try:
                client = vise_mcp.DevBridgeClient(game_dir=str(root), timeout=2)
                self.assertEqual(client.token, "tok123")
                client.health()
                self.assertEqual(MockDevBridge.auth_headers[-1], "Bearer tok123")
            finally:
                for k, v in old_env.items():
                    if v is not None:
                        os.environ[k] = v

    def test_namespace_difference_skips_host_loopback(self):
        client = vise_mcp.DevBridgeClient(base_url=f"http://127.0.0.1:{self.port}", timeout=1)
        proxied = (200, {"content-type": "application/json"}, b'{"ok":true,"via":"netns"}')
        with mock.patch.object(client, "_peer_pid", return_value=os.getpid()), \
             mock.patch.object(vise_mcp, "_pid_in_different_netns", return_value=True), \
             mock.patch.object(client, "_request_via_netns", return_value=proxied) as via_netns:
            data = client.health()
        self.assertTrue(data["ok"])
        self.assertEqual(data.get("via"), "netns")
        self.assertEqual(via_netns.call_count, 1)
        self.assertEqual(MockDevBridge.requests, [])

    def test_host_loopback_listener_is_reached_directly(self):
        # A listener PengVIn opened on the machine's loopback: no nsenter even across namespaces.
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            data = root / ".pengvin/data/vise"
            data.mkdir(parents=True)
            (data / "devbridge.json").write_text(
                json.dumps({"port": self.port, "pid": os.getpid(), "listener": "host_loopback"}),
                encoding="utf-8",
            )
            client = vise_mcp.DevBridgeClient(
                base_url=f"http://127.0.0.1:{self.port}", game_dir=str(root), timeout=2
            )
            with mock.patch.dict(os.environ, {"VISE_DEV_BRIDGE_PORT_FILE": ""}), \
                 mock.patch.object(vise_mcp, "_pid_in_different_netns", return_value=True), \
                 mock.patch.object(client, "_request_via_netns") as via_netns:
                data_out = client.health()
        self.assertTrue(data_out["ok"])
        self.assertEqual(via_netns.call_count, 0)
        self.assertEqual(MockDevBridge.requests[-1][1].split("?")[0], "/v1/health")

    def test_loopback_client_ignores_http_proxy(self):
        with mock.patch.dict(os.environ, {
            "http_proxy": "http://127.0.0.1:1",
            "HTTP_PROXY": "http://127.0.0.1:1",
            "https_proxy": "http://127.0.0.1:1",
            "HTTPS_PROXY": "http://127.0.0.1:1",
        }):
            client = vise_mcp.DevBridgeClient(base_url=f"http://127.0.0.1:{self.port}", timeout=2)
            self.assertTrue(client.health()["ok"])

    def test_screenshot_save_path_is_confined_and_no_overwrite(self):
        with tempfile.TemporaryDirectory() as tmp:
            with mock.patch.dict(os.environ, {"VISE_SCREENSHOT_DIR": tmp}):
                client = vise_mcp.DevBridgeClient(base_url=f"http://127.0.0.1:{self.port}", timeout=2)
                server = vise_mcp.ViseMcpServer(client)
                resp = server._tool_screenshot({"save_path": "frame.png"})
                self.assertFalse(resp["isError"])
                saved = pathlib.Path(tmp) / "frame.png"
                self.assertTrue(saved.is_file())
                self.assertTrue(saved.read_bytes().startswith(b"\x89PNG"))
                with self.assertRaises(ValueError):
                    server._tool_screenshot({"save_path": "frame.png"})
                with self.assertRaises(ValueError):
                    server._tool_screenshot({"save_path": "../outside.png"})
                with self.assertRaises(ValueError):
                    server._tool_screenshot({"save_path": "frame.txt"})

    def test_capture_image_downscale_and_decode(self):
        sample = _png(8, 4)
        scaled, width, height = capture_image.maybe_downscale_png(sample, 4)
        self.assertEqual((width, height), (4, 2))
        self.assertEqual(capture_image.parse_png_dimensions(scaled), (4, 2))
        decoded_w, decoded_h, rgba = capture_image.decode_png_rgba(sample)
        self.assertEqual((decoded_w, decoded_h, len(rgba)), (8, 4, 8 * 4 * 4))

    def test_display_helper_respects_x11_backend_and_max_width(self):
        client = vise_mcp.DevBridgeClient(base_url=f"http://127.0.0.1:{self.port}", timeout=2)
        calls: list[list[str]] = []
        def fake_run(cmd, **kwargs):
            calls.append(list(cmd))
            out = pathlib.Path(cmd[3])
            out.write_bytes(_png(2, 1))
            return type("P", (), {"returncode": 0, "stdout": "", "stderr": ""})()
        with mock.patch.object(client, "health", return_value={"ok": True, "screenshot_backend": "x11"}), \
             mock.patch.object(client, "_peer_pid", return_value=None), \
             mock.patch.dict(os.environ, {"DISPLAY": ":0", "WAYLAND_DISPLAY": "wayland-0"}), \
             mock.patch.object(vise_mcp.subprocess, "run", side_effect=fake_run):
            result = client._display_helper_fallback(
                "png", 640,
                vise_mcp.DevBridgeHttpError(503, "composited screenshot capture is provided by the host helper"),
            )
        self.assertIsNotNone(result)
        self.assertEqual(result.backend, "x11")
        self.assertEqual(len(calls), 1)
        self.assertIn("--max-width", calls[0])
        self.assertIn("640", calls[0])

    def test_netns_timeout_reports_reachable_stalled_bridge(self):
        client = vise_mcp.DevBridgeClient(base_url=f"http://127.0.0.1:{self.port}", timeout=1)
        def fake_via(method, url, **kwargs):
            if method == "GET" and "/v1/health" in url:
                body = json.dumps({
                    "ok": True,
                    "luau_eval_active": True,
                    "luau_eval_stalled": True,
                    "luau_script_tick_stalled": True,
                    "luau_plugin_faulted": True,
                    "luau_eval_ready": False,
                }).encode()
                return 200, {"content-type": "application/json"}, body
            raise vise_mcp.DevBridgeTimeoutError("POST /v1/eval timed out after 1.0s")
        with mock.patch.object(client, "_peer_pid", return_value=os.getpid()), \
             mock.patch.object(vise_mcp, "_pid_in_different_netns", return_value=True), \
             mock.patch.object(client, "_request_via_netns", side_effect=fake_via):
            with self.assertRaises(vise_mcp.DevBridgeTimeoutError) as ctx:
                client.eval("return 1", timeout_ms=100)
        msg = str(ctx.exception)
        self.assertIn("reachable", msg)
        self.assertIn("timed out", msg)
        self.assertIn("luau_eval_stalled=true", msg)
        self.assertIn("luau_script_tick_stalled=true", msg)
        self.assertIn("luau_plugin_faulted=true", msg)
        self.assertIn("faulting/unsafe native call", msg)
        self.assertIn("quarantine the Luau plugin", msg)
        self.assertNotIn("nsenter forwarding failed", msg)

    def test_netns_transport_error_keeps_nsenter_detail(self):
        client = vise_mcp.DevBridgeClient(base_url=f"http://127.0.0.1:{self.port}", timeout=1)
        with mock.patch.object(client, "_peer_pid", return_value=os.getpid()), \
             mock.patch.object(vise_mcp, "_pid_in_different_netns", return_value=True), \
             mock.patch.object(
                 client, "_request_via_netns",
                 side_effect=vise_mcp.DevBridgeTransportError("nsenter is not available"),
             ):
            with self.assertRaises(vise_mcp.DevBridgeOfflineError) as ctx:
                client.health()
        self.assertIn("nsenter is not available", str(ctx.exception))
        self.assertIn("Cannot reach VISE DevBridge", str(ctx.exception))

    def test_format_status_shows_luau_watchdog(self):
        text = vise_mcp.format_status({
            "ok": True,
            "vise_version": "0.9.1",
            "build": "1.0.2.1",
            "luau_eval_ready": False,
            "luau_plugin_faulted": True,
            "luau_eval_active": True,
            "luau_eval_queued": 1,
            "luau_eval_stalled": True,
            "luau_script_tick_stalled": True,
            "luau_script_tick_age_ms": 6000,
        }, {"plugins": [
            {"name": "vise-luau", "version": "0.748", "loaded": False, "faulted": True},
            {"name": "other", "version": "1.0", "loaded": True, "faulted": False},
        ]})
        self.assertIn("Luau runtime:", text)
        self.assertIn("plugin_faulted=True", text)
        self.assertIn("eval_stalled=True", text)
        self.assertIn("script_tick_stalled=True", text)
        self.assertIn("vise-luau v0.748 [faulted]", text)
        self.assertIn("other v1.0 [loaded]", text)

    def test_inspect_tools_use_fixed_endpoints(self):
        client = vise_mcp.DevBridgeClient(base_url=f"http://127.0.0.1:{self.port}", timeout=2)
        p = client.inspect_player()
        self.assertTrue(p["ok"])
        a = client.inspect_anim("0x1234", "wave")
        self.assertEqual(a["result"]["dict"], "0x1234")
        paths = [r[1] for r in MockDevBridge.requests]
        self.assertTrue(any(p.startswith("/v1/inspect/player") for p in paths))
        self.assertTrue(any(p.startswith("/v1/inspect/anim?") and "dict=0x1234" in p for p in paths))

    def test_screenshot_scope_and_metadata(self):
        client = vise_mcp.DevBridgeClient(base_url=f"http://127.0.0.1:{self.port}", timeout=2)
        game = client.screenshot(scope="game")
        self.assertEqual((game.width, game.height), (2, 1))
        self.assertEqual(game.backend, "pengvin_card_grab")
        self.assertEqual(game.scope, "game")
        self.assertFalse(game.overlays_included)
        comp = client.screenshot(scope="composited")
        self.assertEqual(comp.backend, "x11")
        self.assertEqual(comp.crop, "window")
        self.assertTrue(comp.overlays_included)
        requested = [urllib.parse.parse_qs(urllib.parse.urlparse(r[1]).query)["scope"][0] for r in MockDevBridge.requests]
        self.assertEqual(requested, ["game", "composited"])

    def test_screenshot_tool_schema_guides_agent(self):
        tool = next(t for t in vise_mcp.TOOL_DEFINITIONS if t["name"] == "vise_screenshot")
        desc = tool["description"].lower()
        self.assertIn("composited", desc)
        self.assertIn("overlays", desc)
        props = tool["inputSchema"]["properties"]
        self.assertEqual(props["scope"]["default"], "game")

    def test_tool_screenshot_returns_metadata_text(self):
        client = vise_mcp.DevBridgeClient(base_url=f"http://127.0.0.1:{self.port}", timeout=2)
        server = vise_mcp.ViseMcpServer(client)
        resp = server._tool_screenshot({"scope": "composited"})
        self.assertFalse(resp["isError"])
        text = resp["content"][1]["text"]
        self.assertIn("backend=x11", text)
        self.assertIn("overlays_included=true", text)
        self.assertEqual(resp["content"][0]["type"], "image")


if __name__ == "__main__":
    unittest.main()
