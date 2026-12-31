#!/usr/bin/env python3
"""Unit tests for tools/vise-mcp/configure.py (Python 3.10+, stdlib only)."""

from __future__ import annotations

import contextlib
import io
import json
import os
import pathlib
import sys
import tempfile
import unittest
from unittest import mock

import configure


class ConfigureTestBase(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory(prefix="vise-configure-test-")
        self.root = pathlib.Path(self.tmp.name)
        self.home = self.root / "home"
        self.xdg = self.root / "xdg"
        self.bin = self.root / "bin"
        self.project = self.root / "project"
        self.game = self.root / "game"
        for path in (self.home, self.xdg, self.bin, self.project, self.game):
            path.mkdir(parents=True, exist_ok=True)
        self.env_patch = mock.patch.dict(
            os.environ,
            {
                "HOME": str(self.home),
                "XDG_CONFIG_HOME": str(self.xdg),
                "PATH": str(self.bin),
                "PYTHON": sys.executable,
            },
            clear=True,
        )
        self.env_patch.start()

    def tearDown(self) -> None:
        self.env_patch.stop()
        self.tmp.cleanup()

    def make_executable(self, name: str) -> pathlib.Path:
        path = self.bin / name
        path.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
        path.chmod(0o755)
        return path

    def run_configure(self, *args: str) -> tuple[int, str, str]:
        stdout = io.StringIO()
        stderr = io.StringIO()
        with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            rc = configure.main(
                [
                    "--project-dir",
                    str(self.project),
                    "--game-dir",
                    str(self.game),
                    *args,
                ]
            )
        return rc, stdout.getvalue(), stderr.getvalue()

    def backups_for(self, path: pathlib.Path) -> list[pathlib.Path]:
        return sorted(path.parent.glob(path.name + ".vise-backup-*"))

    def test_detect_clients_binary_and_config(self) -> None:
        codex = self.make_executable("codex")
        opencode_global = self.xdg / "opencode" / "opencode.json"
        opencode_global.parent.mkdir(parents=True)
        opencode_global.write_text('{"mcp": {}}\n', encoding="utf-8")
        claude_project = self.project / ".mcp.json"
        claude_project.write_text('{"mcpServers": {}}\n', encoding="utf-8")

        detected = {c["id"]: c for c in configure.detect_clients(self.project, "project")}
        self.assertIn("opencode", detected)
        self.assertIn("codex", detected)
        self.assertIn("claude", detected)
        self.assertNotIn("cursor", detected)
        self.assertNotIn("windsurf", detected)
        self.assertNotIn("generic", detected)

        self.assertTrue(detected["codex"]["installed"])
        self.assertEqual(detected["codex"]["executable"], str(codex))
        self.assertEqual(detected["opencode"]["global_config_path"], str(opencode_global))
        self.assertTrue(detected["opencode"]["global_config_exists"])
        self.assertEqual(detected["claude"]["config_path"], str(claude_project))
        self.assertTrue(detected["claude"]["config_exists"])

    def test_detect_opencode_dot_opencode_existing_path(self) -> None:
        legacy = self.project / ".opencode" / "opencode.json"
        legacy.parent.mkdir(parents=True)
        legacy.write_text('{"mcp": {}}\n', encoding="utf-8")
        info = {c["id"]: c for c in configure.inspect_clients(self.project, "project")}
        self.assertTrue(info["opencode"]["detected"])
        self.assertEqual(info["opencode"]["config_path"], str(legacy))

    def test_opencode_entry_shape_fresh_and_legacy(self) -> None:
        rc, out, err = self.run_configure("--client", "opencode", "--scope", "project", "--write")
        self.assertEqual(rc, 0, msg=err + out)
        config_path = self.project / "opencode.json"
        self.assertTrue(config_path.is_file())
        data = json.loads(config_path.read_text(encoding="utf-8"))
        entry = data["mcp"]["servers"]["vise"]
        self.assertEqual(entry["type"], "local")
        self.assertTrue(entry["enabled"])
        self.assertIsInstance(entry["command"], list)
        self.assertEqual(len(entry["command"]), 2)
        self.assertTrue(pathlib.Path(entry["command"][0]).is_absolute())
        self.assertTrue(pathlib.Path(entry["command"][1]).is_absolute())
        self.assertTrue(entry["command"][1].endswith("vise_mcp.py"))
        self.assertEqual(entry["environment"], {"VISE_GAME_DIR": str(self.game)})
        self.assertNotIn("VISE_DEV_BRIDGE_URL", entry["environment"])
        self.assertNotIn("VISE_DEV_BRIDGE_TOKEN", entry["environment"])

        # Legacy direct mcp.<name> layout is preserved when detected.
        legacy_project = self.root / "legacy-project"
        legacy_project.mkdir()
        legacy_path = legacy_project / "opencode.json"
        legacy_path.write_text(
            json.dumps({"mcp": {"other": {"type": "local", "command": ["x"]}}}),
            encoding="utf-8",
        )
        rc, out, err = self.run_configure(
            "--client",
            "opencode",
            "--scope",
            "project",
            "--project-dir",
            str(legacy_project),
            "--write",
        )
        self.assertEqual(rc, 0, msg=err + out)
        legacy_data = json.loads(legacy_path.read_text(encoding="utf-8"))
        self.assertIn("other", legacy_data["mcp"])
        self.assertIn("vise", legacy_data["mcp"])
        self.assertNotIn("servers", legacy_data["mcp"])
        self.assertEqual(legacy_data["mcp"]["vise"]["type"], "local")

    def test_opencode_v1_and_v2_layout_detection(self) -> None:
        exe = self.make_executable("opencode")
        exe.write_text("#!/bin/sh\necho 'opencode v1.12.0'\n", encoding="utf-8")
        exe.chmod(0o755)
        v1_project = self.root / "opencode-v1-project"
        v1_project.mkdir()
        rc, out, err = self.run_configure(
            "--client", "opencode", "--scope", "project", "--project-dir", str(v1_project), "--write"
        )
        self.assertEqual(rc, 0, msg=err + out)
        v1 = json.loads((v1_project / "opencode.json").read_text(encoding="utf-8"))
        self.assertEqual(v1["mcp"]["vise"]["type"], "local")
        self.assertNotIn("servers", v1["mcp"])

        exe.write_text("#!/bin/sh\necho 'opencode v2.5.1'\n", encoding="utf-8")
        exe.chmod(0o755)
        v2_project = self.root / "opencode-v2-project"
        v2_project.mkdir()
        rc, out, err = self.run_configure(
            "--client", "opencode", "--scope", "project", "--project-dir", str(v2_project), "--write"
        )
        self.assertEqual(rc, 0, msg=err + out)
        v2 = json.loads((v2_project / "opencode.json").read_text(encoding="utf-8"))
        self.assertEqual(v2["mcp"]["servers"]["vise"]["type"], "local")

    def test_json_merge_preserves_servers_and_creates_backup(self) -> None:
        config_path = self.project / ".mcp.json"
        old_text = json.dumps(
            {
                "mcpServers": {"other": {"command": "other-bin", "args": ["serve"]}},
                "custom": {"keep": True},
                "theme": "dark",
            },
            indent=4,
        )
        config_path.write_text(old_text, encoding="utf-8")

        rc, out, err = self.run_configure("--client", "claude", "--scope", "project", "--write")
        self.assertEqual(rc, 0, msg=err + out)
        data = json.loads(config_path.read_text(encoding="utf-8"))
        self.assertEqual(data["custom"], {"keep": True})
        self.assertEqual(data["theme"], "dark")
        self.assertEqual(
            data["mcpServers"]["other"], {"command": "other-bin", "args": ["serve"]}
        )
        vise = data["mcpServers"]["vise"]
        self.assertEqual(set(vise), {"command", "args", "env"})
        self.assertTrue(pathlib.Path(vise["command"]).is_absolute())
        self.assertEqual(len(vise["args"]), 1)
        self.assertTrue(pathlib.Path(vise["args"][0]).is_absolute())
        self.assertEqual(vise["env"], {"VISE_GAME_DIR": str(self.game)})

        backups = self.backups_for(config_path)
        self.assertEqual(len(backups), 1)
        self.assertIn(".vise-backup-", backups[0].name)
        self.assertEqual(backups[0].read_text(encoding="utf-8"), old_text)

        # --json write reports changed path and backup.
        # (Tested separately below; here ensure backup content is preserved.)

    def test_idempotent_rerun_creates_no_new_backup(self) -> None:
        config_path = self.project / ".mcp.json"
        config_path.write_text('{"mcpServers": {"other": {"command": "x"}}}\n', encoding="utf-8")
        rc, out, err = self.run_configure("--client", "claude", "--scope", "project", "--write")
        self.assertEqual(rc, 0, msg=err + out)
        after_first = config_path.read_text(encoding="utf-8")
        backups_after_first = self.backups_for(config_path)
        self.assertEqual(len(backups_after_first), 1)

        rc, out, err = self.run_configure(
            "--client", "claude", "--scope", "project", "--write", "--json"
        )
        self.assertEqual(rc, 0, msg=err + out)
        payload = json.loads(out)
        self.assertEqual(payload["changed_paths"], [])
        self.assertEqual(payload["backups"], [])
        self.assertEqual(payload["targets"][0]["status"], "unchanged")
        self.assertEqual(config_path.read_text(encoding="utf-8"), after_first)
        self.assertEqual(self.backups_for(config_path), backups_after_first)

    def test_print_only_and_default_never_write(self) -> None:
        config_path = self.project / ".mcp.json"
        old_text = '{"mcpServers": {}}\n'
        config_path.write_text(old_text, encoding="utf-8")

        # Default safe behavior: no --write.
        rc, out, err = self.run_configure("--client", "claude", "--scope", "project")
        self.assertEqual(rc, 0, msg=err + out)
        self.assertEqual(config_path.read_text(encoding="utf-8"), old_text)
        self.assertEqual(self.backups_for(config_path), [])

        # --print-only combined with --write still writes nothing.
        rc, out, err = self.run_configure(
            "--client", "claude", "--scope", "project", "--print-only", "--write"
        )
        self.assertEqual(rc, 0, msg=err + out)
        self.assertEqual(config_path.read_text(encoding="utf-8"), old_text)
        self.assertEqual(self.backups_for(config_path), [])

        # Fresh project file is not created by print-only.
        fresh_project = self.root / "fresh-project"
        fresh_project.mkdir()
        rc, out, err = self.run_configure(
            "--client",
            "generic",
            "--scope",
            "project",
            "--project-dir",
            str(fresh_project),
            "--print-only",
        )
        self.assertEqual(rc, 0, msg=err + out)
        self.assertFalse((fresh_project / ".vise-mcp.json").exists())

    def test_json_output_structure(self) -> None:
        rc, out, err = self.run_configure(
            "--print-only", "--json", "--client", "generic", "--scope", "project"
        )
        self.assertEqual(rc, 0, msg=err + out)
        payload = json.loads(out)
        for key in (
            "ok",
            "dry_run",
            "detected_clients",
            "selected_clients",
            "config_paths",
            "targets",
            "proposed_entry",
            "proposed_entries",
            "changed_paths",
            "backups",
            "warnings",
            "settings",
            "next_steps",
        ):
            self.assertIn(key, payload)
        self.assertTrue(payload["ok"])
        self.assertTrue(payload["dry_run"])
        self.assertEqual(payload["selected_clients"], ["generic"])
        self.assertEqual(payload["game_dir"], str(self.game))
        target = payload["targets"][0]
        expected_path = self.project / ".vise-mcp.json"
        self.assertEqual(target["config_path"], str(expected_path))
        self.assertEqual(target["status"], "would_write")
        self.assertEqual(target["proposed_entry"], payload["proposed_entry"])
        self.assertEqual(payload["proposed_entries"]["generic"], target["proposed_entry"])
        self.assertEqual(payload["changed_paths"], [])
        self.assertEqual(payload["backups"], [])
        self.assertIsInstance(payload["warnings"], list)
        self.assertFalse(expected_path.exists())

    def test_project_and_global_temp_dirs(self) -> None:
        # Project scope under --project-dir.
        rc, out, err = self.run_configure(
            "--client", "cursor", "--scope", "project", "--write", "--json"
        )
        self.assertEqual(rc, 0, msg=err + out)
        project_cursor = self.project / ".cursor" / "mcp.json"
        self.assertTrue(project_cursor.is_file())
        self.assertFalse((self.home / ".cursor" / "mcp.json").exists())

        # Global scope under temporary HOME / XDG_CONFIG_HOME.
        rc, out, err = self.run_configure(
            "--client", "windsurf", "--scope", "global", "--write", "--json"
        )
        self.assertEqual(rc, 0, msg=err + out)
        windsurf_global = self.home / ".codeium" / "windsurf" / "mcp_config.json"
        self.assertTrue(windsurf_global.is_file())
        self.assertFalse((self.project / ".windsurf" / "mcp.json").exists())

        rc, out, err = self.run_configure(
            "--client", "opencode", "--scope", "global", "--write", "--json"
        )
        self.assertEqual(rc, 0, msg=err + out)
        opencode_global = self.xdg / "opencode" / "opencode.json"
        self.assertTrue(opencode_global.is_file())
        data = json.loads(opencode_global.read_text(encoding="utf-8"))
        self.assertIn("vise", data["mcp"]["servers"])

    def test_codex_toml_merge_and_idempotent(self) -> None:
        codex_path = self.home / ".codex" / "config.toml"
        codex_path.parent.mkdir(parents=True)
        old_text = (
            'model = "gpt-5"\n\n'
            "[mcp_servers.other]\n"
            'command = "other-bin"\n'
            'args = ["serve", "--flag"]\n'
        )
        codex_path.write_text(old_text, encoding="utf-8")

        rc, out, err = self.run_configure("--client", "codex", "--scope", "global", "--write")
        self.assertEqual(rc, 0, msg=err + out)
        new_text = codex_path.read_text(encoding="utf-8")
        self.assertIn('model = "gpt-5"', new_text)
        self.assertIn("[mcp_servers.other]", new_text)
        self.assertIn('command = "other-bin"', new_text)
        self.assertIn("[mcp_servers.vise]", new_text)
        self.assertIn("[mcp_servers.vise.env]", new_text)
        self.assertIn(f'VISE_GAME_DIR = "{self.game}"', new_text)
        self.assertNotIn("VISE_DEV_BRIDGE_URL", new_text)
        backups = self.backups_for(codex_path)
        self.assertEqual(len(backups), 1)
        self.assertEqual(backups[0].read_text(encoding="utf-8"), old_text)

        rc, out, err = self.run_configure(
            "--client", "codex", "--scope", "global", "--write", "--json"
        )
        self.assertEqual(rc, 0, msg=err + out)
        payload = json.loads(out)
        self.assertEqual(payload["changed_paths"], [])
        self.assertEqual(len(self.backups_for(codex_path)), 1)
        self.assertEqual(codex_path.read_text(encoding="utf-8"), new_text)

    def test_codex_dotted_keys_refused_without_write(self) -> None:
        codex_path = self.home / ".codex" / "config.toml"
        codex_path.parent.mkdir(parents=True)
        old = 'mcp_servers.vise.command = "old"\n'
        codex_path.write_text(old, encoding="utf-8")
        rc, out, err = self.run_configure("--client", "codex", "--scope", "global", "--write")
        self.assertEqual(rc, 1)
        self.assertEqual(codex_path.read_text(encoding="utf-8"), old)
        self.assertEqual(self.backups_for(codex_path), [])

    def test_url_and_token_env(self) -> None:
        env_patch = mock.patch.dict(
            os.environ,
            {"VISE_DEV_BRIDGE_TOKEN": "s3cret-token"},
            clear=False,
        )
        env_patch.start()
        try:
            rc, out, err = self.run_configure(
                "--client",
                "claude",
                "--scope",
                "global",
                "--url",
                "http://127.0.0.1:19662/",
                "--token-env",
                "VISE_DEV_BRIDGE_TOKEN",
                "--write",
                "--json",
            )
            self.assertEqual(rc, 0, msg=err + out)
            self.assertNotIn("s3cret-token", out)
            payload = json.loads(out)
            self.assertTrue(payload["token_configured"])
            self.assertEqual(
                payload["proposed_entry"]["env"]["VISE_DEV_BRIDGE_TOKEN"], "<redacted>"
            )
            config = json.loads((self.home / ".claude.json").read_text(encoding="utf-8"))
            env = config["mcpServers"]["vise"]["env"]
            self.assertEqual(env["VISE_GAME_DIR"], str(self.game))
            self.assertEqual(env["VISE_DEV_BRIDGE_URL"], "http://127.0.0.1:19662")
            self.assertEqual(env["VISE_DEV_BRIDGE_TOKEN"], "s3cret-token")
            self.assertEqual((self.home / ".claude.json").stat().st_mode & 0o777, 0o600)
        finally:
            env_patch.stop()

        # Missing token env is an error and writes nothing.
        missing_project = self.root / "missing-token-project"
        missing_project.mkdir()
        rc, out, err = self.run_configure(
            "--client",
            "generic",
            "--scope",
            "project",
            "--project-dir",
            str(missing_project),
            "--token-env",
            "NOT_SET_TOKEN_VAR",
            "--write",
            "--json",
        )
        self.assertEqual(rc, 2)
        payload = json.loads(out)
        self.assertFalse(payload["ok"])
        self.assertFalse((missing_project / ".vise-mcp.json").exists())

    def test_invalid_json_is_not_clobbered(self) -> None:
        config_path = self.project / ".mcp.json"
        bad = "{ not valid json"
        config_path.write_text(bad, encoding="utf-8")
        rc, out, err = self.run_configure("--client", "claude", "--scope", "project", "--write")
        self.assertEqual(rc, 1)
        self.assertEqual(config_path.read_text(encoding="utf-8"), bad)
        self.assertEqual(self.backups_for(config_path), [])

    def test_auto_falls_back_to_generic(self) -> None:
        rc, out, err = self.run_configure("--client", "auto", "--print-only", "--json")
        self.assertEqual(rc, 0, msg=err + out)
        payload = json.loads(out)
        self.assertEqual(payload["selected_clients"], ["generic"])
        self.assertTrue(any("generic" in w.lower() for w in payload["warnings"]))


if __name__ == "__main__":
    unittest.main()
