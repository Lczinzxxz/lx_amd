# VISE DevBridge MCP Server & Debug CLI

Zero-dependency Python 3.10+ tools for connecting MCP-compatible coding clients
(Antigravity, Claude Code, Codex, Cursor, Windsurf, and others) or a terminal
directly to a running VI + VISE session via the loopback-only VISE DevBridge
HTTP API.

- [`vise_mcp.py`](vise_mcp.py) — stdio JSON-RPC 2.0 MCP server (newline-delimited and `Content-Length` framing)
- [`vise_debug.py`](vise_debug.py) — standalone CLI sharing the same HTTP client and crash parser
- [`test_vise_mcp.py`](test_vise_mcp.py) — self-contained `unittest` suite with an in-process mock DevBridge server

For full setup instructions, security notes, and debugging workflows, see
[docs/ai-debugging.md](../../docs/ai-debugging.md).

## 1. Enable VISE DevBridge (Opt-In, Loopback Only)

DevBridge is disabled by default and binds strictly to `127.0.0.1` (never exposed
to your LAN). Enable it in `vise.ini` inside your runner/game directory:

```ini
[dev_bridge]
enabled = true
port = 19660
token = ""
```

Or enable it for a single session via environment variables before launching the runner:

```powershell
$env:VISE_DEV_BRIDGE = "1"
# Optional overrides:
# $env:VISE_DEV_BRIDGE_PORT = "19660"
# $env:VISE_DEV_BRIDGE_TOKEN = "my-local-secret"
```

Verify connectivity at any time with:

```bash
python tools/vise-mcp/vise_debug.py doctor
```

## 2. Connect an MCP Client

Replace `/ABSOLUTE/PATH/TO/VISE` with your local clone path. Set
`VISE_DEV_BRIDGE_TOKEN` if you configured a non-empty `token` in `vise.ini`, and
optionally `VISE_GAME_DIR` for offline crash log inspection.

### Antigravity / Cursor (`.cursor/mcp.json` or MCP settings)

```json
{
  "mcpServers": {
    "vise": {
      "command": "python",
      "args": ["/ABSOLUTE/PATH/TO/VISE/tools/vise-mcp/vise_mcp.py"],
      "env": {
        "VISE_DEV_BRIDGE_URL": "http://127.0.0.1:19660",
        "VISE_DEV_BRIDGE_TOKEN": ""
      }
    }
  }
}
```

### Claude Code

```bash
claude mcp add vise -- python /ABSOLUTE/PATH/TO/VISE/tools/vise-mcp/vise_mcp.py
```

Or commit a project `.mcp.json`:

```json
{
  "mcpServers": {
    "vise": {
      "command": "python",
      "args": ["tools/vise-mcp/vise_mcp.py"],
      "env": {
        "VISE_DEV_BRIDGE_URL": "http://127.0.0.1:19660"
      }
    }
  }
}
```

### Codex (`~/.codex/config.toml`)

```toml
[mcp_servers.vise]
command = "python"
args = ["/ABSOLUTE/PATH/TO/VISE/tools/vise-mcp/vise_mcp.py"]

[mcp_servers.vise.env]
VISE_DEV_BRIDGE_URL = "http://127.0.0.1:19660"
```

## 3. MCP Tools

| Tool | Endpoint / Source | Purpose |
| --- | --- | --- |
| `vise_status` | `GET /v1/health`, `GET /v1/plugins` | Core version, build, FPS, tick count, subsystem readiness, loaded plugins |
| `vise_screenshot` | `GET /v1/screenshot` | Captures live DX12 frame and returns an MCP `image/png` block (+ optional `save_path`) |
| `vise_eval` | `POST /v1/eval` | Executes Luau expression or chunk safely on the game script tick thread |
| `vise_logs` | `GET /v1/logs` | Reads live ring-buffer logs (`since`, `level`, `limit`, plus client-side regex `grep`) |
| `vise_perf` | `GET /v1/perf` | Frame timing, hitch counts, and top per-plugin/subsystem budget offenders |
| `vise_scripts` | `GET /v1/scripts` | Lists active/watched Luau scripts, memory usage, and last error |
| `vise_reload` | `POST /v1/reload` | Triggers an immediate hot-reload of watched Luau scripts |
| `vise_inspect_player` | `POST /v1/eval` | Reads player ped coords, heading, model hash, health, wanted level, and vehicle |
| `vise_inspect_anim` | `POST /v1/eval` | Inspects anim dict existence, load state, playback state, pose API, and custom `.zcd` packs |
| `vise_crash_report` | Local disk (`vise.log`, crash logs) | Works offline: extracts exception code, faulting module+RVA, stack frames, and log tail |

## 4. Standalone CLI (`vise_debug.py`)

```bash
python tools/vise-mcp/vise_debug.py doctor
python tools/vise-mcp/vise_debug.py status
python tools/vise-mcp/vise_debug.py screenshot frame.png --max-width 1280
python tools/vise-mcp/vise_debug.py eval "vise.version()"
python tools/vise-mcp/vise_debug.py logs --level warn --grep "anim|vfs" --limit 100
python tools/vise-mcp/vise_debug.py perf --top 10 --sort max_us
python tools/vise-mcp/vise_debug.py scripts
python tools/vise-mcp/vise_debug.py reload
python tools/vise-mcp/vise_debug.py crash --game-dir "C:\path\to\runner"
```

Pass `--url`, `--token`, `--timeout`, or `--json` on any subcommand.

## 5. Run Tests

```bash
python tools/vise-mcp/test_vise_mcp.py
```
