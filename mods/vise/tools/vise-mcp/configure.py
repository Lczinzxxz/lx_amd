#!/usr/bin/env python3
"""Configure MCP clients to launch the VISE DevBridge MCP server.

This fork keeps VISE settings in the game's live ConfigApi (Launcher / in-game
VISE settings). This tool never writes ``.pengvin/config`` or
``.pengvin/settings``, never installs or builds the mod, and only edits MCP
client configuration files when ``--write`` is explicitly passed.

Python 3.10+ standard library only.

Run this from a VISE source checkout (the `vise/` directory in the megarepo or the
standalone fork root). The MCP tools are repo-only and are not shipped inside the
installed mod package.

Examples:
  python3 tools/vise-mcp/configure.py --print-only --json
  python3 tools/vise-mcp/configure.py --client opencode --scope project --write
  python3 tools/vise-mcp/configure.py --client codex --scope global --write
  python3 tools/vise-mcp/configure.py --client generic --game-dir /path/to/mods --print-only
"""

from __future__ import annotations

import argparse
import copy
import datetime
import difflib
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
from typing import Any, Optional

SERVER_NAME = "vise"
MIN_PYTHON = (3, 10)
CLIENT_IDS = ("opencode", "claude", "cursor", "codex", "windsurf", "generic")

SETTINGS_INFO: dict[str, dict[str, Any]] = {
    "mcp_enabled": {
        "type": "bool",
        "default": False,
        "label": "Enable MCP bridge",
        "description": "Turns on the loopback-only VISE DevBridge HTTP server.",
    },
    "mcp_port": {
        "type": "choice",
        "default": 19660,
        "choices": [19660, 19661, 19662, 19670, 19680, 20000],
        "label": "MCP port preset",
        "description": "Preferred loopback port; the supervisor may fall back to another preset.",
    },
    "mcp_allow_eval": {
        "type": "bool",
        "default": False,
        "label": "Allow Luau eval",
        "description": "Gates arbitrary /v1/eval (vise_eval). Read-only inspect tools stay available.",
    },
    "mcp_screenshot_backend": {
        "type": "choice",
        "default": "Auto",
        "choices": ["Auto", "PengVIn", "X11", "Wayland", "Off"],
        "label": "Screenshot backend",
        "description": "PengVIn card-grab is clean; composited capture needs X11/Wayland.",
    },
}


class ConfigEditError(RuntimeError):
    """Raised when an existing config cannot be safely merged."""


# ---------------------------------------------------------------------------
# Paths and client discovery
# ---------------------------------------------------------------------------


def _absolute(path: str | pathlib.Path) -> str:
    """Return an absolute, user-expanded path string."""
    return os.path.abspath(os.path.expanduser(str(path)))


def _xdg_config_home() -> pathlib.Path:
    raw = os.environ.get("XDG_CONFIG_HOME", "").strip()
    if raw:
        return pathlib.Path(_absolute(raw))
    return pathlib.Path.home() / ".config"


def client_specs() -> dict[str, dict[str, Any]]:
    """Return client path/executable specs using the current environment."""
    home = pathlib.Path.home()
    xdg = _xdg_config_home()
    codex_home_raw = os.environ.get("CODEX_HOME", "").strip()
    codex_home = (
        pathlib.Path(_absolute(codex_home_raw)) if codex_home_raw else home / ".codex"
    )

    def _global_paths(paths: list[pathlib.Path]) -> list[pathlib.Path]:
        seen: set[str] = set()
        ordered: list[pathlib.Path] = []
        for path in paths:
            key = str(path)
            if key not in seen:
                seen.add(key)
                ordered.append(path)
        return ordered

    return {
        "opencode": {
            "name": "OpenCode",
            "executables": ["opencode"],
            "project_paths": [
                pathlib.Path("opencode.json"),
                pathlib.Path(".opencode") / "opencode.json",
            ],
            "global_paths": _global_paths(
                [
                    xdg / "opencode" / "opencode.json",
                    home / ".config" / "opencode" / "opencode.json",
                ]
            ),
            "format": "opencode",
        },
        "claude": {
            "name": "Claude Code",
            "executables": ["claude"],
            "project_paths": [pathlib.Path(".mcp.json")],
            "global_paths": [home / ".claude.json"],
            "format": "mcpServers",
        },
        "cursor": {
            "name": "Cursor",
            "executables": ["cursor", "cursor-agent"],
            "project_paths": [pathlib.Path(".cursor") / "mcp.json"],
            "global_paths": [home / ".cursor" / "mcp.json"],
            "format": "mcpServers",
        },
        "codex": {
            "name": "Codex",
            "executables": ["codex"],
            "project_paths": [pathlib.Path(".codex") / "config.toml"],
            "global_paths": [codex_home / "config.toml"],
            "format": "codex",
        },
        "windsurf": {
            "name": "Windsurf",
            "executables": ["windsurf"],
            "project_paths": [pathlib.Path(".windsurf") / "mcp.json"],
            "global_paths": [
                home / ".codeium" / "windsurf" / "mcp_config.json",
            ],
            "format": "mcpServers",
        },
        "generic": {
            "name": "Generic JSON",
            "executables": [],
            "project_paths": [pathlib.Path(".vise-mcp.json")],
            "global_paths": [xdg / "vise-mcp" / "mcp.json"],
            "format": "mcpServers",
        },
    }


def _resolve_config_path(
    spec: dict[str, Any], scope: str, project_dir: pathlib.Path
) -> pathlib.Path:
    """Choose an existing config path when possible, else the primary path."""
    candidates = spec.get(f"{scope}_paths", [])
    if not candidates:
        raise ValueError(f"unknown scope: {scope}")
    for candidate in candidates:
        full = candidate if candidate.is_absolute() else project_dir / candidate
        if full.exists():
            return full
    first = candidates[0]
    return first if first.is_absolute() else project_dir / first


def _find_executable(names: list[str]) -> Optional[str]:
    for name in names:
        found = shutil.which(name)
        if found:
            return _absolute(found)
    return None


def inspect_clients(project_dir: pathlib.Path, scope: str) -> list[dict[str, Any]]:
    """Inspect all supported clients and report detection state."""
    specs = client_specs()
    out: list[dict[str, Any]] = []
    for client_id in CLIENT_IDS:
        spec = specs[client_id]
        executable = _find_executable(spec["executables"])
        project_path = _resolve_config_path(spec, "project", project_dir)
        global_path = _resolve_config_path(spec, "global", project_dir)
        selected_path = project_path if scope == "project" else global_path
        project_exists = project_path.exists()
        global_exists = global_path.exists()
        detected = bool(executable or project_exists or global_exists)
        out.append(
            {
                "id": client_id,
                "name": spec["name"],
                "detected": detected,
                "installed": bool(executable),
                "executable": executable,
                "config_path": str(selected_path),
                "config_exists": selected_path.exists(),
                "project_config_path": str(project_path),
                "project_config_exists": project_exists,
                "global_config_path": str(global_path),
                "global_config_exists": global_exists,
                "format": spec["format"],
            }
        )
    return out


def detect_clients(project_dir: pathlib.Path, scope: str) -> list[dict[str, Any]]:
    """Return only detected clients (binary present or an existing config)."""
    return [c for c in inspect_clients(project_dir, scope) if c["detected"]]


# ---------------------------------------------------------------------------
# Game directory, interpreter, entry construction
# ---------------------------------------------------------------------------


def discover_game_dir(project_dir: Optional[pathlib.Path] = None) -> Optional[pathlib.Path]:
    """Best-effort discovery of the PengVIn game/mods directory."""
    cwd = (project_dir or pathlib.Path.cwd()).expanduser()
    try:
        cwd = cwd.resolve()
    except OSError:
        pass

    # Current project or an ancestor containing .pengvin.
    for base in [cwd, *cwd.parents]:
        if (base / ".pengvin").is_dir():
            return base

    # Reuse the same local heuristics as vise_mcp.py (Windows launcher, CWD, etc.).
    try:
        this_dir = str(pathlib.Path(__file__).resolve().parent)
        if this_dir not in sys.path:
            sys.path.insert(0, this_dir)
        import vise_mcp  # noqa: PLC0415

        for candidate in vise_mcp.discover_game_dirs(None):
            if (
                (candidate / ".pengvin").is_dir()
                or (candidate / "vise.ini").is_file()
                or (candidate / "vise.log").is_file()
            ):
                return candidate.resolve()
    except Exception:
        pass

    home = pathlib.Path.home()
    roots = [
        pathlib.Path("/mnt"),
        pathlib.Path("/media"),
        pathlib.Path("/run/media"),
        home,
    ]
    for root in roots:
        try:
            if not root.is_dir():
                continue
            if root == home:
                for child in sorted(root.iterdir()):
                    if child.is_dir() and (child / ".pengvin").is_dir():
                        return child.resolve()
                continue
            matches: list[pathlib.Path] = []
            for child in sorted(root.iterdir()):
                if not child.is_dir():
                    continue
                if (child / ".pengvin").is_dir():
                    matches.append(child)
                    continue
                try:
                    for sub in sorted(child.iterdir()):
                        if sub.is_dir() and (sub / ".pengvin").is_dir():
                            matches.append(sub)
                except OSError:
                    continue
            if matches:
                return matches[0].resolve()
        except OSError:
            continue
    return None


def resolve_game_dir(
    explicit: Optional[str], project_dir: pathlib.Path
) -> tuple[Optional[pathlib.Path], str]:
    if explicit and explicit.strip():
        return pathlib.Path(_absolute(explicit.strip())), "flag"
    env_dir = os.environ.get("VISE_GAME_DIR", "").strip()
    if env_dir:
        return pathlib.Path(_absolute(env_dir)), "env"
    discovered = discover_game_dir(project_dir)
    if discovered is not None:
        return discovered, "discovered"
    return None, "missing"


def resolve_python_executable() -> str:
    if sys.executable:
        return _absolute(sys.executable)
    found = shutil.which("python3") or shutil.which("python")
    if found:
        return _absolute(found)
    return "python3"


def resolve_server_script() -> str:
    return str(pathlib.Path(__file__).resolve().parent / "vise_mcp.py")


def build_env(
    game_dir: str, url: Optional[str] = None, token: Optional[str] = None
) -> dict[str, str]:
    env: dict[str, str] = {"VISE_GAME_DIR": game_dir}
    if url and url.strip():
        env["VISE_DEV_BRIDGE_URL"] = url.strip().rstrip("/")
    if token:
        env["VISE_DEV_BRIDGE_TOKEN"] = token
    return env


def build_entry(
    fmt: str,
    python_path: str,
    script_path: str,
    env: dict[str, str],
) -> dict[str, Any]:
    if fmt == "opencode":
        # OpenCode local server entry. OpenCode v2 nests these under mcp.servers;
        # OpenCode v1 (and legacy configs) put the same entry directly under mcp.
        return {
            "type": "local",
            "command": [python_path, script_path],
            "enabled": True,
            "environment": dict(env),
        }
    if fmt == "codex":
        # Compact representation used for reporting; rendered as TOML tables.
        return {
            "command": python_path,
            "args": [script_path],
            "env": dict(env),
        }
    # Claude Code / Cursor / Windsurf / generic mcpServers shape.
    return {
        "command": python_path,
        "args": [script_path],
        "env": dict(env),
    }


def _redact_entry(entry: dict[str, Any], token: Optional[str]) -> dict[str, Any]:
    if not token:
        return copy.deepcopy(entry)
    redacted = copy.deepcopy(entry)
    env_key = "environment" if "environment" in entry else "env"
    if isinstance(redacted.get(env_key), dict):
        if "VISE_DEV_BRIDGE_TOKEN" in redacted[env_key]:
            redacted[env_key]["VISE_DEV_BRIDGE_TOKEN"] = "<redacted>"
    return redacted


# ---------------------------------------------------------------------------
# Config renderers
# ---------------------------------------------------------------------------


def _load_json_object(text: Optional[str], path: pathlib.Path) -> dict[str, Any]:
    if text is None or not text.strip():
        return {}
    try:
        data = json.loads(text)
    except json.JSONDecodeError as exc:
        raise ConfigEditError(f"{path} is not valid JSON: {exc}") from exc
    if not isinstance(data, dict):
        raise ConfigEditError(f"{path} must contain a JSON object at the top level")
    return data


def _render_mcp_servers_json(
    existing_text: Optional[str], path: pathlib.Path, entry: dict[str, Any]
) -> tuple[str, bool]:
    data = _load_json_object(existing_text, path)
    servers = data.get("mcpServers")
    if servers is None:
        servers = {}
        data["mcpServers"] = servers
    elif not isinstance(servers, dict):
        raise ConfigEditError(f"{path}: existing 'mcpServers' value is not an object")
    if servers.get(SERVER_NAME) == entry and existing_text and existing_text.strip():
        return existing_text, False
    servers[SERVER_NAME] = entry
    return json.dumps(data, indent=2, ensure_ascii=False) + "\n", True


def _looks_like_opencode_direct_entries(mapping: dict[str, Any]) -> bool:
    """Return True for legacy OpenCode mcp.<server> configs."""
    server_markers = {"type", "command", "url", "enabled", "environment"}
    for value in mapping.values():
        if isinstance(value, dict) and (set(value) & server_markers):
            return True
    return False


def detect_opencode_mcp_layout(executable: Optional[str]) -> str:
    """Detect OpenCode's MCP config layout: v2 uses mcp.servers.<name>, v1 uses mcp.<name>."""
    if not executable:
        return "servers"
    try:
        proc = subprocess.run(
            [executable, "--version"],
            capture_output=True,
            text=True,
            timeout=3,
        )
    except (OSError, subprocess.TimeoutExpired):
        return "servers"
    if proc.returncode != 0:
        return "servers"
    match = re.search(r"(?i)opencode\s+v?(\d+)", proc.stdout + "\n" + proc.stderr)
    if not match:
        match = re.search(r"(?i)\bv?(\d+)\.\d+", proc.stdout + "\n" + proc.stderr)
    if not match:
        return "servers"
    return "servers" if int(match.group(1)) >= 2 else "direct"


def _render_opencode_json(
    existing_text: Optional[str],
    path: pathlib.Path,
    entry: dict[str, Any],
    layout: str = "servers",
) -> tuple[str, bool]:
    data = _load_json_object(existing_text, path)
    mcp = data.get("mcp")
    if mcp is None:
        mcp = {}
        data["mcp"] = mcp
    if not isinstance(mcp, dict):
        raise ConfigEditError(f"{path}: existing 'mcp' value is not an object")

    if "servers" in mcp:
        container = mcp["servers"]
        if not isinstance(container, dict):
            raise ConfigEditError(f"{path}: existing 'mcp.servers' value is not an object")
    elif mcp and _looks_like_opencode_direct_entries(mcp):
        # Preserve legacy/direct mcp.<name> layout.
        container = mcp
    elif layout == "direct":
        # OpenCode v1 / legacy schema: mcp.<name> directly.
        container = mcp
    else:
        # OpenCode v2 schema: mcp.servers.<name>.
        container = {}
        mcp["servers"] = container

    if container.get(SERVER_NAME) == entry and existing_text and existing_text.strip():
        return existing_text, False
    container[SERVER_NAME] = entry
    return json.dumps(data, indent=2, ensure_ascii=False) + "\n", True


def _toml_string(value: str) -> str:
    # JSON basic-string escaping is valid TOML for paths, quotes, backslashes,
    # and control characters.
    return json.dumps(value, ensure_ascii=False)


def _toml_key(value: str) -> str:
    if re.fullmatch(r"[A-Za-z0-9_-]+", value):
        return value
    return _toml_string(value)


def render_codex_block(entry: dict[str, Any]) -> str:
    lines = [
        f"[mcp_servers.{SERVER_NAME}]",
        f"command = {_toml_string(str(entry['command']))}",
        "args = [" + ", ".join(_toml_string(str(a)) for a in entry.get("args", [])) + "]",
    ]
    env = entry.get("env") or {}
    if isinstance(env, dict) and env:
        lines.append("")
        lines.append(f"[mcp_servers.{SERVER_NAME}.env]")
        for key, value in env.items():
            lines.append(f"{_toml_key(str(key))} = {_toml_string(str(value))}")
    return "\n".join(lines)


_CODEX_TARGET_HEADER = re.compile(
    r"""^\s*\[\s*mcp_servers\s*\.\s*(?:"vise"|'vise'|vise)"""
    r"""(?:\s*\.\s*(?:env|"env"|'env'))?\s*\]\s*(?:#.*)?$"""
)
_ANY_TABLE_HEADER = re.compile(r"^\s*\[")
_CODEX_DOTTED_TARGET = re.compile(
    r"""^\s*mcp_servers\s*\.\s*(?:"vise"|'vise'|vise)(?:\s*\.|\s*=)"""
)
_CODEX_INLINE_MCP_SERVERS = re.compile(r"^\s*mcp_servers\s*=")


def _render_codex_toml(
    existing_text: Optional[str], path: pathlib.Path, entry: dict[str, Any]
) -> tuple[str, bool]:
    block = render_codex_block(entry)
    if existing_text is None or not existing_text.strip():
        return block + "\n", True

    newline = "\r\n" if "\r\n" in existing_text else "\n"
    lines = existing_text.splitlines()
    kept: list[str] = []
    removed_blocks: list[list[str]] = []
    i = 0
    while i < len(lines):
        line = lines[i]
        if _CODEX_TARGET_HEADER.match(line):
            start = i
            i += 1
            while i < len(lines) and not _ANY_TABLE_HEADER.match(lines[i]):
                i += 1
            removed_blocks.append(lines[start:i])
            continue
        if _CODEX_DOTTED_TARGET.match(line) or _CODEX_INLINE_MCP_SERVERS.match(line):
            raise ConfigEditError(
                f"{path}: existing TOML uses dotted/inline mcp_servers syntax that cannot "
                "be safely edited; add this block manually:\n\n" + block
            )
        kept.append(line)
        i += 1

    if len(removed_blocks) == 1:
        existing_block = "\n".join(removed_blocks[0]).strip()
    elif removed_blocks:
        existing_block = "\n\n".join(
            "\n".join(chunk).strip() for chunk in removed_blocks
        ).strip()
    else:
        existing_block = ""

    if removed_blocks and existing_block == block.strip():
        return existing_text, False

    rest = newline.join(kept).rstrip()
    if rest:
        new_text = rest + newline + newline + block.replace("\n", newline) + newline
    else:
        new_text = block.replace("\n", newline) + newline
    return new_text, True


def render_config(
    client_id: str,
    fmt: str,
    existing_text: Optional[str],
    path: pathlib.Path,
    entry: dict[str, Any],
    *,
    opencode_layout: Optional[str] = None,
) -> tuple[str, bool]:
    if client_id == "opencode" or fmt == "opencode":
        return _render_opencode_json(existing_text, path, entry, opencode_layout or "servers")
    if fmt == "codex":
        return _render_codex_toml(existing_text, path, entry)
    return _render_mcp_servers_json(existing_text, path, entry)


# ---------------------------------------------------------------------------
# Backup and atomic write
# ---------------------------------------------------------------------------


def _timestamp() -> str:
    return datetime.datetime.now().strftime("%Y%m%d-%H%M%S")


def create_backup(path: pathlib.Path) -> pathlib.Path:
    stamp = _timestamp()
    base = path.with_name(f"{path.name}.vise-backup-{stamp}")
    candidate = base
    counter = 1
    while candidate.exists():
        candidate = path.with_name(f"{path.name}.vise-backup-{stamp}-{counter}")
        counter += 1
    shutil.copy2(path, candidate)
    return candidate


def atomic_write_text(path: pathlib.Path, text: str, *, private: bool = False) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    old_mode: Optional[int] = None
    if path.exists():
        old_mode = path.stat().st_mode & 0o777
    fd, tmp_name = tempfile.mkstemp(
        prefix=f".{path.name}.", suffix=".tmp", dir=str(path.parent)
    )
    tmp_path = pathlib.Path(tmp_name)
    try:
        with os.fdopen(fd, "w", encoding="utf-8", newline="") as handle:
            handle.write(text)
            handle.flush()
            try:
                os.fsync(handle.fileno())
            except OSError:
                pass
        if private:
            mode = 0o600
        else:
            mode = old_mode if old_mode is not None else 0o644
        os.chmod(tmp_path, mode)
        os.replace(tmp_path, path)
    except Exception:
        try:
            tmp_path.unlink()
        except OSError:
            pass
        raise


# ---------------------------------------------------------------------------
# Planning, verification and reporting
# ---------------------------------------------------------------------------


def _make_diff(
    existing_text: Optional[str],
    new_text: str,
    path: pathlib.Path,
    token: Optional[str],
) -> str:
    old_lines = (existing_text or "").splitlines(keepends=True)
    new_lines = new_text.splitlines(keepends=True)
    diff = "".join(
        difflib.unified_diff(
            old_lines,
            new_lines,
            fromfile=str(path) if existing_text is not None else "/dev/null",
            tofile=str(path),
        )
    )
    if token:
        diff = diff.replace(token, "<redacted>")
    return diff


def plan_target(
    client_info: dict[str, Any],
    spec: dict[str, Any],
    scope: str,
    entry: dict[str, Any],
    write: bool,
    token: Optional[str],
) -> dict[str, Any]:
    config_path = pathlib.Path(client_info["config_path"])
    exists = config_path.exists()
    warnings: list[str] = []
    target: dict[str, Any] = {
        "client": client_info["id"],
        "client_name": client_info["name"],
        "scope": scope,
        "config_path": str(config_path),
        "exists": exists,
        "status": "unchanged",
        "changed": False,
        "backup": None,
        "proposed_entry": _redact_entry(entry, token),
        "diff": "",
        "warnings": warnings,
        "_new_text": None,
    }
    if config_path.exists() and config_path.is_dir():
        target["status"] = "error"
        target["error"] = f"{config_path} is a directory"
        warnings.append(target["error"])
        return target
    existing_text: Optional[str] = None
    try:
        if exists:
            existing_text = config_path.read_text(encoding="utf-8")
        opencode_layout = None
        if client_info["id"] == "opencode":
            opencode_layout = detect_opencode_mcp_layout(client_info.get("executable"))
        new_text, changed = render_config(
            client_info["id"],
            spec["format"],
            existing_text,
            config_path,
            entry,
            opencode_layout=opencode_layout,
        )
    except (OSError, UnicodeError, ConfigEditError) as exc:
        target["status"] = "error"
        target["error"] = str(exc)
        warnings.append(str(exc))
        return target

    target["diff"] = _make_diff(existing_text, new_text, config_path, token)
    target["_new_text"] = new_text
    if not changed:
        target["status"] = "unchanged"
        target["changed"] = False
        return target

    target["changed"] = True
    if not write:
        target["status"] = "would_write"
        return target

    try:
        backup_path: Optional[pathlib.Path] = None
        if exists:
            backup_path = create_backup(config_path)
        atomic_write_text(config_path, new_text, private=bool(token))
    except OSError as exc:
        target["status"] = "error"
        target["error"] = f"failed to write {config_path}: {exc}"
        warnings.append(target["error"])
        return target
    target["status"] = "written"
    target["exists"] = True
    target["backup"] = str(backup_path) if backup_path else None
    return target


def build_next_steps(
    script_dir: pathlib.Path, game_dir: str, url: Optional[str]
) -> list[str]:
    debug_cli = str(script_dir / "vise_debug.py")
    doctor_cmd = f'python3 "{debug_cli}" doctor --game-dir "{game_dir}"'
    if url:
        doctor_cmd += f' --url "{url}"'
    return [
        "Enable 'Enable MCP bridge' (mcp_enabled) in the Launcher or in-game VISE settings.",
        "Optionally enable 'Allow Luau eval' (mcp_allow_eval; default off) if you need vise_eval.",
        "mcp_port presets: 19660, 19661, 19662, 19670, 19680, 20000. DevBridge is loopback-only "
        "and writes .pengvin/data/<mod-id>/devbridge.json (mode 0600, including a per-session "
        "token); clients discover both via VISE_GAME_DIR.",
        "mcp_screenshot_backend options: Auto/PengVIn/X11/Wayland/Off.",
        f'For composited Wayland screenshots run: python3 "{debug_cli}" authorize-wayland '
        f'--game-dir "{game_dir}"',
        f"Start/resume the game, then verify: {doctor_cmd}",
        "Restart your MCP client if it was already running so it reloads its config.",
        "Settings are live ConfigApi values; this setup did not write .pengvin/config or "
        ".pengvin/settings and did not install/build the mod.",
    ]


def _public_target(target: dict[str, Any]) -> dict[str, Any]:
    return {key: value for key, value in target.items() if not key.startswith("_")}


def configure(args: argparse.Namespace) -> tuple[int, dict[str, Any]]:
    project_dir_raw = args.project_dir or os.getcwd()
    project_dir = pathlib.Path(_absolute(project_dir_raw))
    if not project_dir.is_dir():
        raise ValueError(f"project directory does not exist: {project_dir}")

    warnings: list[str] = []
    game_dir_path, game_dir_source = resolve_game_dir(args.game_dir, project_dir)
    if game_dir_path is None:
        raise ValueError(
            "could not determine the PengVIn game/mods directory; pass --game-dir PATH "
            "or set VISE_GAME_DIR"
        )
    if not game_dir_path.is_dir():
        warnings.append(f"game directory does not exist yet: {game_dir_path}")
    if game_dir_source == "discovered":
        warnings.append(
            "game directory was auto-discovered; confirm it is the PengVIn mods folder "
            "containing .pengvin/ (prefer passing --game-dir explicitly)"
        )
    if not (game_dir_path / ".pengvin").is_dir():
        warnings.append(
            f"game directory has no .pengvin/ directory: {game_dir_path}; "
            "pass the PengVIn mods folder that contains .pengvin/"
        )
    game_dir = str(game_dir_path)

    token: Optional[str] = None
    if args.token_env:
        env_name = args.token_env.strip()
        if not env_name or "=" in env_name:
            raise ValueError(
                "--token-env expects an environment variable NAME (not a literal token)"
            )
        raw_token = os.environ.get(env_name)
        if raw_token is None or not raw_token.strip():
            raise ValueError(
                f"environment variable {env_name!r} is not set or is empty "
                "(pass the name of an env var containing the bearer token)"
            )
        token = raw_token.strip()
        if args.scope == "project":
            warnings.append(
                "A bearer token will be written literally into a project-scoped config; "
                "avoid committing it. Prefer --scope global or leave the token out."
            )

    python_path = resolve_python_executable()
    script_path = resolve_server_script()
    if not pathlib.Path(script_path).is_file():
        warnings.append(f"server script not found: {script_path}")

    url = args.url.strip() if args.url else None
    env = build_env(game_dir, url=url, token=token)

    print_only = bool(args.print_only)
    write_requested = bool(args.write)
    write = write_requested and not print_only
    if print_only and write_requested:
        warnings.append("both --print-only and --write were given; --print-only wins (no writes)")

    specs = client_specs()
    all_clients = inspect_clients(project_dir, args.scope)
    detected = [info for info in all_clients if info["detected"]]

    if args.client == "auto":
        selected_ids = [info["id"] for info in detected]
        if not selected_ids:
            selected_ids = ["generic"]
            warnings.append(
                "No supported MCP client was detected; falling back to the generic JSON config."
            )
    else:
        selected_ids = [args.client]

    by_id = {info["id"]: info for info in all_clients}
    targets: list[dict[str, Any]] = []
    proposed_entries: dict[str, dict[str, Any]] = {}
    for client_id in selected_ids:
        info = by_id[client_id]
        spec = specs[client_id]
        if args.client != "auto" and not info["detected"]:
            warnings.append(
                f"client {client_id!r} was not detected, but a config will be prepared because "
                "it was requested explicitly"
            )
        entry = build_entry(spec["format"], python_path, script_path, env)
        proposed_entries[client_id] = _redact_entry(entry, token)
        target = plan_target(info, spec, args.scope, entry, write, token)
        targets.append(target)

    changed_paths = [
        t["config_path"] for t in targets if t["status"] == "written" and t["changed"]
    ]
    backups = [t["backup"] for t in targets if t.get("backup")]
    errors = [t for t in targets if t["status"] == "error"]

    first_entry: Optional[dict[str, Any]] = None
    if targets:
        first_entry = targets[0]["proposed_entry"]

    public_targets = [_public_target(t) for t in targets]
    payload: dict[str, Any] = {
        "ok": not errors,
        "dry_run": not write,
        "write_requested": write_requested,
        "print_only": print_only,
        "scope": args.scope,
        "project_dir": str(project_dir),
        "game_dir": game_dir,
        "game_dir_source": game_dir_source,
        "url_override": url,
        "python": python_path,
        "server_script": script_path,
        "server_name": SERVER_NAME,
        "detected_clients": detected,
        "selected_clients": selected_ids,
        "config_paths": [t["config_path"] for t in targets],
        "targets": public_targets,
        "proposed_entry": first_entry,
        "proposed_entries": proposed_entries,
        "changed_paths": changed_paths,
        "backups": backups,
        "warnings": warnings,
        "settings": SETTINGS_INFO,
        "next_steps": build_next_steps(pathlib.Path(script_path).parent, game_dir, url),
    }
    if token:
        payload["token_configured"] = True
        payload["token_env"] = args.token_env.strip()
    else:
        payload["token_configured"] = False
    return (0 if not errors else 1), payload


def _print_human(payload: dict[str, Any]) -> None:
    mode = "dry run (no files written)" if payload["dry_run"] else "write mode"
    print(f"VISE MCP client setup [{mode}]")
    print(f"  Project dir:  {payload['project_dir']}")
    print(f"  Game dir:     {payload['game_dir']} ({payload['game_dir_source']})")
    print(f"  Python:       {payload['python']}")
    print(f"  Server:       {payload['server_script']}")
    print(f"  Scope:        {payload['scope']}")

    detected = payload.get("detected_clients", [])
    print("Detected clients:")
    if detected:
        for info in detected:
            print(
                f"  - {info['id']} ({info['name']}): config={info['config_path']} "
                f"exists={str(info['config_exists']).lower()}; "
                f"executable={info['executable'] or 'not found'}"
            )
    else:
        print("  (none)")

    print(f"Selected: {', '.join(payload['selected_clients'])}")
    for target in payload["targets"]:
        print("")
        print(f"Target: {target['client']} [{target['scope']}] -> {target['config_path']}")
        print(f"  Status: {target['status']} (exists={str(target['exists']).lower()})")
        print("  Proposed entry:")
        for line in json.dumps(target["proposed_entry"], indent=2, ensure_ascii=False).splitlines():
            print(f"    {line}")
        if target.get("diff"):
            print("  Diff:")
            for line in target["diff"].splitlines():
                print(f"    {line}")
        if target.get("backup"):
            print(f"  Backup: {target['backup']}")
        if target.get("error"):
            print(f"  Error: {target['error']}")

    if payload["changed_paths"]:
        print("\nChanged paths:")
        for path in payload["changed_paths"]:
            print(f"  - {path}")
    if payload["backups"]:
        print("Backups:")
        for path in payload["backups"]:
            print(f"  - {path}")
    if payload["warnings"]:
        print("\nWarnings:")
        for warning in payload["warnings"]:
            print(f"  - {warning}")
    if payload["dry_run"]:
        print("\nNo files were written. Re-run with --write to apply the changes.")
    print(
        "\nNext: enable 'Enable MCP bridge' in Launcher or in-game VISE settings, "
        "then run vise_debug.py doctor --game-dir <path> (see --json for full steps)."
    )


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="configure.py",
        description=(
            "Configure MCP client configs for the VISE DevBridge MCP server. "
            "Safe by default: files are only edited with --write."
        ),
    )
    parser.add_argument(
        "--client",
        choices=("auto",) + CLIENT_IDS,
        default="auto",
        help="Client to configure (default: auto-detect all detected clients; generic fallback).",
    )
    parser.add_argument(
        "--scope",
        choices=("project", "global"),
        default="project",
        help="Where to write config (default: project).",
    )
    parser.add_argument(
        "--print-only",
        "--dry-run",
        dest="print_only",
        action="store_true",
        help="Only print the proposal/diff; never write (default safe behavior).",
    )
    parser.add_argument(
        "--write",
        action="store_true",
        help="Actually write config changes (creates timestamped backups; --print-only wins).",
    )
    parser.add_argument(
        "--json",
        dest="json_output",
        action="store_true",
        help="Emit machine-readable JSON (including detected clients, entries, backups, warnings).",
    )
    parser.add_argument(
        "--game-dir",
        default=None,
        help="PengVIn mods folder (directory containing .pengvin/); required for MCP discovery/netns tunnel. Ask the user if unknown; do not guess.",
    )
    parser.add_argument(
        "--project-dir",
        default=None,
        help="Project directory for project-scope configs (default: current directory).",
    )
    parser.add_argument(
        "--url",
        default=None,
        help="Explicit DevBridge URL override (sets VISE_DEV_BRIDGE_URL; otherwise discovery).",
    )
    parser.add_argument(
        "--token-env",
        default=None,
        metavar="NAME",
        help=(
            "Name of an environment variable holding the bearer token; its value is written "
            "to VISE_DEV_BRIDGE_TOKEN. Not read unless this flag is passed; never pass a literal "
            "token. Prefer global scope and never commit it."
        ),
    )
    return parser


def main(argv: Optional[list[str]] = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    try:
        exit_code, payload = configure(args)
    except (ValueError, OSError) as exc:
        if getattr(args, "json_output", False):
            print(json.dumps({"ok": False, "error": str(exc)}, indent=2, ensure_ascii=False))
        else:
            print(f"Error: {exc}", file=sys.stderr)
        return 2
    if args.json_output:
        print(json.dumps(payload, indent=2, ensure_ascii=False))
    else:
        _print_human(payload)
    return exit_code


if __name__ == "__main__":
    raise SystemExit(main())
