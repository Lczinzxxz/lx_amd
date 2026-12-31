#!/usr/bin/env bash
# Interactive/non-interactive setup wizard for the VISE DevBridge MCP server.
#
# This script never installs/builds the mod and never writes .pengvin/config
# or .pengvin/settings. It prepares MCP client configs via configure.py (which
# only edits files with --write and creates timestamped backups), optionally
# runs the interactive Wayland portal authorization helper, and runs doctor.
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
PYTHON_BIN="${PYTHON:-python3}"

usage() {
  cat <<'EOF'
Usage: vise/tools/vise-mcp/setup.sh [options] (or tools/vise-mcp/setup.sh in the fork checkout)

Interactive wizard by default. All configuration writes go through
configure.py and require confirmation (or --write + --yes/--non-interactive).

Options:
  --client auto|opencode|claude|cursor|codex|windsurf|generic
  --scope project|global
  --print-only              Only show the proposal; never write
  --write                   Allow configure.py to write (in non-interactive mode)
  --json                    Machine-readable configure.py JSON on stdout (non-interactive)
  --game-dir PATH           PengVIn mods folder (directory containing .pengvin/; required
                            unless VISE_GAME_DIR is set; ask the user if unknown)
  --project-dir PATH        Project directory for project-scope configs
  --url URL                 Explicit DevBridge URL (otherwise devbridge.json discovery)
  --token-env NAME          Read bearer token from env var NAME (prefer global scope)
  --no-verify               Skip vise_debug.py doctor
  --authorize-wayland now|later|skip
                            Wayland ScreenCast portal authorization step
  --non-interactive         Never prompt; requires --write to modify files
  --yes, -y                 Skip the interactive write confirmation
  -h, --help                Show this help

Non-interactive invocations (including --json/--print-only or non-TTY stdin)
never modify files unless --write is passed.
EOF
}

CLIENT=""
SCOPE=""
GAME_DIR=""
URL=""
PROJECT_DIR=""
TOKEN_ENV=""
PRINT_ONLY=0
WRITE=0
JSON=0
NO_VERIFY=0
AUTHORIZE_WAYLAND=""
AUTHORIZE_SET=0
NON_INTERACTIVE=0
ASSUME_YES=0

require_value() {
  if [[ $# -lt 2 || -z "${2:-}" ]]; then
    echo "Error: $1 requires a value." >&2
    exit 2
  fi
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --client)
      require_value "$@"; CLIENT="$2"; shift 2 ;;
    --client=*) CLIENT="${1#*=}"; shift ;;
    --scope)
      require_value "$@"; SCOPE="$2"; shift 2 ;;
    --scope=*) SCOPE="${1#*=}"; shift ;;
    --print-only|--dry-run)
      PRINT_ONLY=1; shift ;;
    --write)
      WRITE=1; shift ;;
    --json)
      JSON=1; shift ;;
    --game-dir)
      require_value "$@"; GAME_DIR="$2"; shift 2 ;;
    --game-dir=*) GAME_DIR="${1#*=}"; shift ;;
    --project-dir)
      require_value "$@"; PROJECT_DIR="$2"; shift 2 ;;
    --project-dir=*) PROJECT_DIR="${1#*=}"; shift ;;
    --url)
      require_value "$@"; URL="$2"; shift 2 ;;
    --url=*) URL="${1#*=}"; shift ;;
    --token-env)
      require_value "$@"; TOKEN_ENV="$2"; shift 2 ;;
    --token-env=*) TOKEN_ENV="${1#*=}"; shift ;;
    --no-verify)
      NO_VERIFY=1; shift ;;
    --authorize-wayland)
      require_value "$@"; AUTHORIZE_WAYLAND="$2"; AUTHORIZE_SET=1; shift 2 ;;
    --authorize-wayland=*)
      AUTHORIZE_WAYLAND="${1#*=}"; AUTHORIZE_SET=1; shift ;;
    --non-interactive)
      NON_INTERACTIVE=1; shift ;;
    --yes|-y)
      ASSUME_YES=1; shift ;;
    -h|--help)
      usage; exit 0 ;;
    *)
      echo "Error: unknown option: $1" >&2
      usage >&2
      exit 2 ;;
  esac
done

if [[ -n "$CLIENT" ]]; then
  case "$CLIENT" in
    auto|opencode|claude|cursor|codex|windsurf|generic) ;;
    *) echo "Error: invalid --client '$CLIENT'." >&2; exit 2 ;;
  esac
fi
if [[ -n "$SCOPE" ]]; then
  case "$SCOPE" in
    project|global) ;;
    *) echo "Error: invalid --scope '$SCOPE' (expected project or global)." >&2; exit 2 ;;
  esac
fi
if [[ "$AUTHORIZE_SET" -eq 1 ]]; then
  case "$AUTHORIZE_WAYLAND" in
    now|later|skip) ;;
    *) echo "Error: invalid --authorize-wayland '$AUTHORIZE_WAYLAND' (expected now, later, or skip)." >&2; exit 2 ;;
  esac
fi

# 1. Python >= 3.10 check.
if ! command -v "$PYTHON_BIN" >/dev/null 2>&1; then
  echo "Error: $PYTHON_BIN was not found. Python 3.10+ is required." >&2
  exit 1
fi
if ! "$PYTHON_BIN" -c 'import sys; raise SystemExit(0 if sys.version_info >= (3, 10) else 1)'; then
  echo "Error: Python 3.10+ is required (found: $("$PYTHON_BIN" --version 2>&1))." >&2
  exit 1
fi

# Non-interactive if explicitly requested, JSON/print-only, or stdin is not a TTY.
INTERACTIVE=1
if [[ "$NON_INTERACTIVE" -eq 1 || "$JSON" -eq 1 || "$PRINT_ONLY" -eq 1 || ! -t 0 ]]; then
  INTERACTIVE=0
fi

# --json: pure machine-readable pass-through to configure.py. Doctor/Wayland
# picker are interactive extras and are intentionally skipped in JSON mode.
if [[ "$JSON" -eq 1 ]]; then
  JSON_ARGS=()
  [[ -n "$CLIENT" ]] && JSON_ARGS+=(--client "$CLIENT")
  [[ -n "$SCOPE" ]] && JSON_ARGS+=(--scope "$SCOPE")
  [[ -n "$GAME_DIR" ]] && JSON_ARGS+=(--game-dir "$GAME_DIR")
  [[ -n "$PROJECT_DIR" ]] && JSON_ARGS+=(--project-dir "$PROJECT_DIR")
  [[ -n "$URL" ]] && JSON_ARGS+=(--url "$URL")
  [[ -n "$TOKEN_ENV" ]] && JSON_ARGS+=(--token-env "$TOKEN_ENV")
  if [[ "$WRITE" -eq 1 && "$PRINT_ONLY" -eq 0 ]]; then
    exec "$PYTHON_BIN" "$SCRIPT_DIR/configure.py" "${JSON_ARGS[@]}" --write --json
  else
    exec "$PYTHON_BIN" "$SCRIPT_DIR/configure.py" "${JSON_ARGS[@]}" --print-only --json
  fi
fi

# Resolve a default game directory (flag > VISE_GAME_DIR > discovery) without
# hardcoding a single machine-specific path.
if [[ -z "$GAME_DIR" && -n "${VISE_GAME_DIR:-}" ]]; then
  GAME_DIR="$VISE_GAME_DIR"
fi
if [[ -z "$GAME_DIR" ]]; then
  GAME_DIR="$("$PYTHON_BIN" - "$SCRIPT_DIR" "${PROJECT_DIR:-$PWD}" <<'PY' 2>/dev/null || true
import sys
from pathlib import Path
sys.path.insert(0, sys.argv[1].replace("\\", "/"))
import configure
found = configure.discover_game_dir(Path(sys.argv[2]).expanduser())
print(str(found) if found else "")
PY
)"
fi

if [[ "$INTERACTIVE" -eq 1 ]]; then
  echo "VISE DevBridge MCP setup"
  echo "This only configures MCP clients; it does not install/build the mod or edit VISE settings."
  echo
  if [[ -n "$GAME_DIR" ]]; then
    read -r -p "PengVIn game/mod directory [$GAME_DIR]: " input || true
    if [[ -n "${input:-}" ]]; then GAME_DIR="$input"; fi
  else
    while [[ -z "$GAME_DIR" ]]; do
      read -r -p "PengVIn game/mod directory (folder containing .pengvin): " input || {
        echo "Error: a game/mod directory is required." >&2
        exit 2
      }
      GAME_DIR="${input:-}"
    done
  fi
  if [[ ! -d "$GAME_DIR" ]]; then
    read -r -p "Warning: '$GAME_DIR' does not exist. Continue anyway? [y/N]: " cont || true
    [[ "${cont:-}" =~ ^[Yy] ]] || exit 2
  fi

  if [[ -z "$SCOPE" ]]; then
    read -r -p "Config scope [project] (project|global): " input || true
    SCOPE="${input:-project}"
  fi
  case "$SCOPE" in
    project|global) ;;
    *) echo "Error: invalid scope '$SCOPE'." >&2; exit 2 ;;
  esac

  if [[ -z "$CLIENT" ]]; then
    "$PYTHON_BIN" - "$SCRIPT_DIR" "${PROJECT_DIR:-$PWD}" "$SCOPE" <<'PY'
import sys
from pathlib import Path
sys.path.insert(0, sys.argv[1].replace("\\", "/"))
import configure
project = Path(sys.argv[2]).expanduser()
scope = sys.argv[3]
detected = configure.detect_clients(project, scope)
if not detected:
    print("Detected MCP clients: none (generic JSON fallback available)")
else:
    print("Detected MCP clients:")
    for info in detected:
        print(
            f"  - {info['id']} ({info['name']}): config={info['config_path']} "
            f"exists={str(info['config_exists']).lower()}; "
            f"executable={info['executable'] or 'not found'}"
        )
PY
    read -r -p "Client [auto] (auto|opencode|claude|cursor|codex|windsurf|generic): " input || true
    CLIENT="${input:-auto}"
  else
    echo "Using client: $CLIENT"
  fi
  case "$CLIENT" in
    auto|opencode|claude|cursor|codex|windsurf|generic) ;;
    *) echo "Error: invalid client '$CLIENT'." >&2; exit 2 ;;
  esac
else
  CLIENT="${CLIENT:-auto}"
  SCOPE="${SCOPE:-project}"
fi

CONFIGURE_ARGS=()
[[ -n "$CLIENT" ]] && CONFIGURE_ARGS+=(--client "$CLIENT")
[[ -n "$SCOPE" ]] && CONFIGURE_ARGS+=(--scope "$SCOPE")
[[ -n "$GAME_DIR" ]] && CONFIGURE_ARGS+=(--game-dir "$GAME_DIR")
[[ -n "$PROJECT_DIR" ]] && CONFIGURE_ARGS+=(--project-dir "$PROJECT_DIR")
[[ -n "$URL" ]] && CONFIGURE_ARGS+=(--url "$URL")
[[ -n "$TOKEN_ENV" ]] && CONFIGURE_ARGS+=(--token-env "$TOKEN_ENV")

# 2. Show the proposed configuration without writing anything.
set +e
"$PYTHON_BIN" "$SCRIPT_DIR/configure.py" "${CONFIGURE_ARGS[@]}" --print-only
PROPOSAL_RC=$?
set -e
if [[ "$PROPOSAL_RC" -ne 0 ]]; then
  exit "$PROPOSAL_RC"
fi

# 3. Decide whether to write. Non-interactive mode requires --write; interactive
# mode always asks first unless --yes was passed.
DO_WRITE=0
if [[ "$INTERACTIVE" -eq 1 ]]; then
  if [[ "$ASSUME_YES" -eq 1 ]]; then
    DO_WRITE=1
  else
    read -r -p "Write these MCP client configuration changes? [y/N]: " answer || true
    if [[ "${answer:-}" =~ ^[Yy] ]]; then
      DO_WRITE=1
    fi
  fi
else
  if [[ "$WRITE" -eq 1 && "$PRINT_ONLY" -eq 0 ]]; then
    DO_WRITE=1
  fi
fi

if [[ "$DO_WRITE" -eq 1 ]]; then
  "$PYTHON_BIN" "$SCRIPT_DIR/configure.py" "${CONFIGURE_ARGS[@]}" --write
else
  if [[ "$INTERACTIVE" -eq 1 ]]; then
    echo "No MCP client config files were written."
  fi
fi

# 4. Optional Wayland ScreenCast portal authorization (explicit human step).
if [[ "$INTERACTIVE" -eq 1 && "$AUTHORIZE_SET" -eq 0 ]]; then
  read -r -p "Configure Wayland ScreenCast portal authorization now or later? [now/later/skip] (default: later): " wl || true
  case "${wl:-later}" in
    now|NOW|Now) AUTHORIZE_WAYLAND="now" ;;
    skip|SKIP|Skip) AUTHORIZE_WAYLAND="skip" ;;
    later|LATER|Later|"") AUTHORIZE_WAYLAND="later" ;;
    *)
      echo "Unrecognized choice '${wl}'; postponing (later)."
      AUTHORIZE_WAYLAND="later" ;;
  esac
  AUTHORIZE_SET=1
fi
if [[ -z "$AUTHORIZE_WAYLAND" ]]; then
  AUTHORIZE_WAYLAND="skip"
fi

case "$AUTHORIZE_WAYLAND" in
  now)
    echo
    echo "Running Wayland portal authorization helper (interactive portal picker;"
    echo "composited screen access is required; game open/window visible recommended)..."
    set +e
    "$PYTHON_BIN" "$SCRIPT_DIR/vise_debug.py" authorize-wayland --game-dir "$GAME_DIR"
    WAYLAND_RC=$?
    set -e
    if [[ "$WAYLAND_RC" -ne 0 ]]; then
      echo "Wayland authorization did not complete (cancelled or portal unavailable)."
      echo "Retry later with:"
      printf '  %s "%s" authorize-wayland --game-dir "%s"\n' \
        "$PYTHON_BIN" "$SCRIPT_DIR/vise_debug.py" "$GAME_DIR"
    fi
    ;;
  later)
    echo
    echo "Wayland portal authorization postponed. Run this when ready"
    echo "(interactive portal picker; composited screen access required;"
    echo "game open/window visible recommended):"
    printf '  %s "%s" authorize-wayland --game-dir "%s"\n' \
      "$PYTHON_BIN" "$SCRIPT_DIR/vise_debug.py" "$GAME_DIR"
    ;;
  skip)
    ;;
esac

# 5. Verify DevBridge connectivity unless --no-verify. Doctor handles a closed
# game gracefully (reports unreachable and returns non-zero).
if [[ "$NO_VERIFY" -eq 0 ]]; then
  echo
  echo "Checking DevBridge with vise_debug.py doctor..."
  DOCTOR_ARGS=(doctor --game-dir "$GAME_DIR")
  [[ -n "$URL" ]] && DOCTOR_ARGS+=(--url "$URL")
  set +e
  "$PYTHON_BIN" "$SCRIPT_DIR/vise_debug.py" "${DOCTOR_ARGS[@]}"
  DOCTOR_RC=$?
  set -e
  if [[ "$DOCTOR_RC" -ne 0 ]]; then
    echo "Doctor could not reach DevBridge yet (normal if the game is closed or the bridge is disabled)."
  fi
else
  echo
  echo "Skipping doctor (--no-verify)."
fi

# 6. Next steps.
cat <<EOF

Next steps:
  1. In the Launcher or in-game VISE settings, enable "Enable MCP bridge" (mcp_enabled).
     Optional: enable "Allow Luau eval" (mcp_allow_eval; default off) only if you need vise_eval.
     mcp_port presets: 19660, 19661, 19662, 19670, 19680, 20000.
     mcp_screenshot_backend: Auto/PengVIn/X11/Wayland/Off.
  2. Start or resume VI + VISE. DevBridge is loopback-only and writes
     .pengvin/data/<mod-id>/devbridge.json (mode 0600, with a per-session token);
     clients use VISE_GAME_DIR to discover it.
  3. Restart your MCP client if it was already running so it reloads its configuration.
  4. Verify connectivity:
       $PYTHON_BIN "$SCRIPT_DIR/vise_debug.py" doctor --game-dir "$GAME_DIR"${URL:+ --url "$URL"}
  5. Settings are runtime ConfigApi-managed; setup did not write .pengvin/config or
     .pengvin/settings and did not install/build the mod. Never store tokens in the repo.
EOF
