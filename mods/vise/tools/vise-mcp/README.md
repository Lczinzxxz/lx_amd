# PengVIn VISE DevBridge MCP Tools

Zero-dependency Python 3.10+ tooling for connecting MCP-compatible coding
clients to a running VI + VISE (PengVIn fork) session through the
loopback-only VISE DevBridge HTTP API.

| File | Purpose |
| --- | --- |
| [`configure.py`](configure.py) | Detect MCP clients, print a safe proposal/diff, and optionally merge the `vise` server into client configs with backups. |
| [`setup.sh`](setup.sh) | Guided wizard around `configure.py`, optional Wayland portal authorization, and `vise_debug.py doctor`. |
| [`vise_mcp.py`](vise_mcp.py) | Stdio MCP server (JSON-RPC 2.0, newline-delimited and `Content-Length` framing). |
| [`vise_debug.py`](vise_debug.py) | Standalone CLI (`doctor`, `status`, `screenshot`, `eval`, `logs`, `perf`, `scripts`, `menu`, `reload`, `crash`, `authorize-wayland`). |
| [`x11_capture.py`](x11_capture.py) | Host-side X11/XWayland XComposite capture helper used for composited screenshots (never loaded into the game process). |
| [`wayland_capture.py`](wayland_capture.py) | Wayland `xdg-desktop-portal` ScreenCast capture helper used for composited screenshots. |
| [`capture_image.py`](capture_image.py) | Shared zero-dependency PNG/RGBA decode, downscale and encode helpers used by the host capture helpers. |
| [`test_configure.py`](test_configure.py) | `unittest` suite for `configure.py`. |
| [`test_fork_tools.py`](test_fork_tools.py) | `unittest` suite for discovery, token/netns routing, screenshot helpers and safe save paths. |
| [`README.upstream.md`](README.upstream.md) | Preserved upstream VISE MCP documentation for reference. The setup below reflects the PengVIn fork's live settings. |

## PengVIn settings (live ConfigApi, not `vise.ini`)

The PengVIn fork registers these settings in the Launcher and in-game VISE
settings. They are runtime `ConfigApi` values and take effect live (the
supervisor handles start/stop/rebind):

| Setting | Type | Default | Notes |
| --- | --- | --- | --- |
| `mcp_enabled` | bool | `false` | "Enable MCP bridge" — turns on DevBridge. |
| `mcp_port` | choice | `19660` | Presets: `19660`, `19661`, `19662`, `19670`, `19680`, `20000`. |
| `mcp_allow_eval` | bool | `false` | "Allow Luau eval" — gates only arbitrary `/v1/eval` (`vise_eval`). Read-only inspect tools remain available. |
| `mcp_screenshot_backend` | choice | `Auto` | `Auto`, `PengVIn`, `X11`, `Wayland`, `Off`. |

Important:

- **These tools live in the repository source tree only.** The release build
  excludes `tools/`, so an installed `mods/vise/` package does not contain
  `tools/vise-mcp/`. Clone/download the megarepo (or fork) and run the scripts
  from the VISE source directory (`vise/` in the megarepo, or the fork root).
  `VISE_GAME_DIR` still points at the PengVIn mods folder because that is where
  the running game writes `.pengvin/data/<mod-id>/devbridge.json`.
- **Never write `.pengvin/config` or `.pengvin/settings` manually.** Change
  settings in the Launcher or in-game VISE settings UI.
- DevBridge binds to `127.0.0.1` only and rejects requests with an `Origin`
  header, a non-loopback `Host`, or non-JSON POST bodies. It writes a discovery
  file at `.pengvin/data/<mod-id>/devbridge.json` (mode 0600) containing the
  actual port, game PID, and a random per-session bearer token. PengVIn runs the
  title in an isolated user+network namespace. A VISE build whose listener
  PengVIn opens on the machine's loopback (mod ABI 1.6) writes
  `"listener": "host_loopback"` there, and the client connects to the port
  directly. Without that field, when the live game PID is in a different network
  namespace the client goes straight through `nsenter -t <game-pid> -U -n
  --preserve-credentials` instead of probing host loopback.
- `setup.sh` and `configure.py` do **not** install/build the mod, do **not**
  modify game settings, and do **not** accept `--install-mod`. They only edit
  MCP client configs (with `--write`), optionally run Wayland authorization,
  and run doctor.

## MCP client configuration

`vise_mcp.py` resolves its HTTP endpoint in this order:

1. `VISE_DEV_BRIDGE_URL` (only set when you explicitly pass `--url`)
2. `VISE_DEV_BRIDGE_PORT`
3. `.pengvin/data/<mod-id>/devbridge.json` discovered via `VISE_GAME_DIR`
   (or `VISE_DEV_BRIDGE_PORT_FILE`)
4. Default `http://127.0.0.1:19660`

Client configs therefore include `VISE_GAME_DIR` and **do not** hardcode
`VISE_DEV_BRIDGE_URL` unless you pass `--url`. The client automatically reads the
per-session bearer token from the discovered `devbridge.json`; `VISE_DEV_BRIDGE_TOKEN`
overrides discovery when the game was started with that environment variable or
when you need to pin a token explicitly. `--token-env NAME` is only needed to
embed such an override literally; output summaries and diffs redact it.

`configure.py` uses absolute paths for the Python interpreter and
`vise_mcp.py`, and names the server `vise`.

### OpenCode

OpenCode v2 stores local servers under `mcp.servers.<name>` (verified with
OpenCode v2.5.1's `opencode mcp add`):

```json
{
  "mcp": {
    "servers": {
      "vise": {
        "type": "local",
        "command": [
          "/abs/path/to/python3",
          "/abs/path/to/tools/vise-mcp/vise_mcp.py"
        ],
        "enabled": true,
        "environment": {
          "VISE_GAME_DIR": "/abs/path/to/game-or-mods-dir"
        }
      }
    }
  }
}
```

OpenCode v1 / legacy configs place the same entry directly under `mcp`
(`mcp.vise`). `configure.py` detects the installed `opencode --version` for a
fresh config (v2 -> `mcp.servers`, v1 -> direct `mcp.<name>`) and always
preserves whichever layout an existing config already uses. Current OpenCode
also writes `opencode.json` in the project root; `.opencode/opencode.json` is
recognized if it already exists. Global config is
`${XDG_CONFIG_HOME:-~/.config}/opencode/opencode.json`.

### Claude Code, Cursor, Windsurf, generic JSON

Claude Code / Cursor / Windsurf / generic use the standard `mcpServers` shape:

```json
{
  "mcpServers": {
    "vise": {
      "command": "/abs/path/to/python3",
      "args": ["/abs/path/to/tools/vise-mcp/vise_mcp.py"],
      "env": {
        "VISE_GAME_DIR": "/abs/path/to/game-or-mods-dir"
      }
    }
  }
}
```

Config locations:

| Client | Project scope | Global scope |
| --- | --- | --- |
| OpenCode | `opencode.json` (or `.opencode/opencode.json`) | `${XDG_CONFIG_HOME:-~/.config}/opencode/opencode.json` |
| Claude Code | `.mcp.json` | `~/.claude.json` |
| Cursor | `.cursor/mcp.json` | `~/.cursor/mcp.json` |
| Codex | `.codex/config.toml` | `${CODEX_HOME:-~/.codex}/config.toml` |
| Windsurf | `.windsurf/mcp.json` | `~/.codeium/windsurf/mcp_config.json` |
| Generic JSON fallback | `.vise-mcp.json` | `${XDG_CONFIG_HOME:-~/.config}/vise-mcp/mcp.json` |

### Codex TOML

```toml
[mcp_servers.vise]
command = "/abs/path/to/python3"
args = ["/abs/path/to/tools/vise-mcp/vise_mcp.py"]

[mcp_servers.vise.env]
VISE_GAME_DIR = "/abs/path/to/game-or-mods-dir"
```

`configure.py` replaces only the `[mcp_servers.vise]` and
`[mcp_servers.vise.env]` tables and preserves other servers/settings. If the
existing file uses dotted keys or an inline `mcp_servers = {...}` assignment
that cannot be safely merged, it refuses to edit and prints the block to add
manually. Existing files get timestamped backups before writes; writes are
atomic and re-runs are idempotent.

## Quick start

### Interactive wizard

```bash
bash tools/vise-mcp/setup.sh
```

The wizard:

1. Checks Python 3.10+.
2. Prompts for the game/mod directory (or uses `--game-dir` / `VISE_GAME_DIR` /
   auto-discovery; no single machine path is hardcoded).
3. Detects MCP clients/configs and shows the proposed entry and diff.
4. Asks for confirmation before writing (timestamped backups, merge-only).
5. Asks whether to run Wayland portal authorization now or later; for later it
   prints the exact helper command.
6. Runs `vise_debug.py doctor --game-dir ...` unless `--no-verify` or the game
   is closed (doctor reports gracefully).
7. Prints next steps, including enabling **Enable MCP bridge** (and optionally
   **Allow Luau eval**) in the Launcher or in-game VISE settings, and
   restarting the client/game as needed.

Non-interactive examples:

```bash
# Preview only, JSON (never writes):
bash tools/vise-mcp/setup.sh --json --client opencode --scope project --game-dir /path/to/mods

# Non-interactive write requires --write:
bash tools/vise-mcp/setup.sh --non-interactive --write --client opencode --scope global \
  --game-dir /path/to/mods --authorize-wayland later --no-verify
```

Supported flags: `--client auto|opencode|claude|cursor|codex|windsurf|generic`,
`--scope project|global`, `--print-only` (alias `--dry-run`), `--write`,
`--json`, `--game-dir`, `--project-dir`, `--url`, `--token-env`,
`--no-verify`, `--authorize-wayland now|later|skip`, `--non-interactive`,
`--yes/-y`. Non-interactive invocations never write without `--write`.
`--json` forwards pure JSON from `configure.py` and skips the interactive
doctor/portal steps.

### `configure.py` directly

```bash
# Safe preview (default is no writes even without --print-only):
python3 tools/vise-mcp/configure.py --print-only --json --client generic --game-dir /path/to/mods

# Write with backup (merge preserves unrelated servers/settings):
python3 tools/vise-mcp/configure.py --client opencode --scope project --game-dir /path/to/mods --write
python3 tools/vise-mcp/configure.py --client codex --scope global --game-dir /path/to/mods --write

# Explicit URL override (otherwise clients discover devbridge.json via VISE_GAME_DIR):
python3 tools/vise-mcp/configure.py --client cursor --url http://127.0.0.1:19662 --game-dir /path/to/mods --write

# Optional bearer token: read value from environment variable NAME at config time.
# Prefer global scope; never commit project configs containing tokens.
python3 tools/vise-mcp/configure.py --client claude --scope global --token-env VISE_DEV_BRIDGE_TOKEN --game-dir /path/to/mods --write
```

`--token-env NAME` expects the *name* of an environment variable, not a literal
token. The token value is written to the client's `VISE_DEV_BRIDGE_TOKEN` env
entry; output summaries and diffs redact it. Use this only if your game session
uses a bearer token (`VISE_DEV_BRIDGE_TOKEN`), and never store tokens in the
repository.

`--json` output includes `detected_clients`, per-target `config_path` and
`proposed_entry`, `proposed_entry`/`proposed_entries`, `changed_paths`,
`backups`, `warnings`, `settings`, and `next_steps`. `--print-only` always wins
over `--write`; `--write` creates timestamped
`*.vise-backup-YYYYMMDD-HHMMSS` backups and re-runs with identical config are
unchanged (no rewrite/backup).

## Luau eval safety and stalled runtime

`vise_eval` / `POST /v1/eval` runs the chunk on the Luau script tick thread. A
faulting/unsafe game native call inside the chunk (for example passing a raw `buffer`
where a script-array out-parameter is expected) can quarantine the Luau plugin, and a
blocking native call can block that thread indefinitely. Marking the eval timed out does
not interrupt a native call already in progress.

VISE now bounds lock acquisition and reports `Luau runtime busy` (HTTP 503) instead of
hanging later evals, and `/v1/health` exposes lock-free watchdog fields:

- `luau_plugin_faulted` (the `vise-luau` plugin was quarantined after a fault)
- `luau_eval_active`, `luau_eval_queued`, `luau_eval_elapsed_ms`
- `luau_eval_stalled` (an active eval exceeded its own timeout)
- `luau_script_tick_stalled`, `luau_script_tick_age_ms` (no script tick for over 5 s)
- `luau_eval_ready` becomes `false` while the plugin is faulted or the runtime is stalled

`/v1/plugins` reports `loaded` and `faulted` per plugin; `vise_status` prints a
quarantined plugin as `[faulted]`. The MCP client distinguishes request-timeout failures
from nsenter/transport failures, probes `/v1/health` when a request times out, and
reports that the bridge is reachable but the request timed out/stalled. If health
reports `luau_plugin_faulted`, `luau_eval_stalled`, or `luau_script_tick_stalled`,
restart the game/VISE to restore eval.

## Wayland portal authorization (composited screenshots)

For `scope="composited"`, the client respects the live `mcp_screenshot_backend`
setting (`Auto`, `PengVIn`, `X11`, `Wayland`, `Off`); `Auto` prefers the portal on
Wayland and falls back to X11/XWayland. `max_width` is applied to both the game
frame and host-helper captures. The MCP `vise_screenshot` tool's `save_path` must
be a new `.png` file inside the tool's working directory (or
`VISE_SCREENSHOT_DIR`); existing files are never overwritten.

Composited capture (`vise_screenshot` with `scope="composited"`) needs
X11/Wayland access. On Wayland, authorize the xdg-desktop-portal ScreenCast
portal explicitly yourself:

```bash
python3 <repo>/tools/vise-mcp/vise_debug.py authorize-wayland --game-dir <game dir>
```

This is an interactive portal picker. It requires composited screen access,
and having the game open/window visible is recommended. MCP auto mode never
opens a portal picker. If you postpone it in `setup.sh`, the exact command is
printed for later. Set `mcp_screenshot_backend` to `Auto`, `PengVIn`, `X11`,
`Wayland`, or `Off` in VISE settings as needed.

## Doctor and standalone CLI

```bash
python3 tools/vise-mcp/vise_debug.py doctor --game-dir /path/to/mods
python3 tools/vise-mcp/vise_debug.py status
python3 tools/vise-mcp/vise_debug.py screenshot frame.png --scope composited
python3 tools/vise-mcp/vise_debug.py eval "vise.version()"
python3 tools/vise-mcp/vise_debug.py logs --level warn --grep "anim|vfs" --limit 100
```

Doctor reports reachability/auth/features and non-fatal guidance when the game
is closed or the bridge is disabled. See `README.upstream.md` for the MCP tool
list and older `vise.ini`/environment notes; on this fork use the ConfigApi
settings above.

## Agent setup procedure

When an agent is asked to configure MCP clients:

0. **Run the tools from a source checkout.** These scripts are not shipped in the
   installed `mods/vise/` package; use a megarepo/fork checkout. Then **ask the
   user for the PengVIn mods folder** (the directory containing
   `.pengvin/` and the installed `pengvin-vise-mod-fork` or `vise` mod folder,
   for example `/mnt/storage/PengVInMods`). This is **required**, not
   optional: PengVIn isolates the title's network namespace, and the MCP client
   needs this path as `VISE_GAME_DIR` to read
   `.pengvin/data/<mod-id>/devbridge.json` (actual port and game PID) so it can
   tunnel loopback HTTP through `nsenter -t <game-pid> -U -n
   --preserve-credentials`. It is also used for crash logs and the Wayland
   portal token. Do not guess or silently rely on auto-discovery; if the user
   does not know it, ask them to check the PengVIn Launcher Mods tab or
   `[title] mods` in `~/.config/PengVIn/config.toml`. The repo/project folder is
   not a substitute for the mods folder.
1. Run a read-only proposal first, always passing that folder:
   ```bash
   python3 tools/vise-mcp/configure.py --print-only --json --game-dir <mods folder>
   ```
   (Optionally pass `--client` and `--scope` if the user requested them.) The
   configured MCP entry must contain `"VISE_GAME_DIR": "<mods folder>"`.
2. Show the user the proposed entry/config path/diff and warnings from the JSON
   (or run `bash tools/vise-mcp/setup.sh --print-only`). If the game directory
   is ambiguous or multiple clients are detected, ask which one to configure
   and whether scope should be `project` or `global`.
3. Get explicit user confirmation **before** writing anything. Do not pass
   `--token-env` unless the user explicitly asks; if they do, prefer
   `--scope global` and never store tokens in the repository.
4. Only after confirmation, write:
   ```bash
   python3 tools/vise-mcp/configure.py --write --client <client> --scope <scope> --game-dir <game dir>
   ```
   (or `setup.sh --non-interactive --write ...`). Writes are merge-only with
   timestamped backups; never write `.pengvin/config` or `.pengvin/settings`,
   never install/build the mod, and never use `--install-mod`.
5. Run doctor:
   ```bash
   python3 tools/vise-mcp/vise_debug.py doctor --game-dir <game dir>
   ```
   If unreachable, that is expected while the game is closed or MCP bridge is
   disabled; do not fail the setup.
6. Remind the user to enable **Enable MCP bridge** (`mcp_enabled`) and, only if
   needed, **Allow Luau eval** (`mcp_allow_eval`) in the Launcher or in-game
   VISE settings, restart the game/MCP client as needed, and optionally run the
   Wayland helper:
   ```bash
   python3 <repo>/tools/vise-mcp/vise_debug.py authorize-wayland --game-dir <game dir>
   ```

## Tests and checks

```bash
python3 -m unittest discover -s tools/vise-mcp -p "test_configure.py" -v
bash -n tools/vise-mcp/setup.sh
python3 -m py_compile tools/vise-mcp/configure.py tools/vise-mcp/vise_mcp.py tools/vise-mcp/vise_debug.py tools/vise-mcp/wayland_capture.py
```

## Limitations

- Codex TOML editing is best-effort table replacement for
  `[mcp_servers.vise]` / `[mcp_servers.vise.env]`; dotted-key or inline
  `mcp_servers` layouts require manual paste (the script prints the block).
- JSON configs are re-serialized with 2-space indentation when a change is
  written (unrelated keys/values are preserved; unchanged configs are not
  rewritten).
- `--token-env` embeds the literal token in the chosen client config because
  MCP client `env` maps do not expand shell references; keep project configs
  out of version control if you use it.
- `setup.sh --json` does not run doctor or the Wayland portal picker; run them
  separately as shown above.
