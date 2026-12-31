# VISE

Core scripting runtime required by VISE plugins and Luau mods on PengVIn.

## VISE 1.2.0 on PengVIn

Based on [upstream v1.2.0](https://github.com/letilav0/VISE/tree/bfa75e3b29f73e7f7b43ed05271ce52b6970d03d) under the bundled MIT license.

- **VISE Settings** opens native General and Advanced tabs when the title's Settings hooks are available. The overlay remains available as a fallback. PengVIn uses the gradient backdrop and its own renderer and controller input. The Windows frame generation and intro video switches are omitted from the native page.
- **My Garage** saves the factory preset and kit alongside installed parts. Existing saves still load. With **Lock Game Input** enabled, closing VISE Menu restores player control.
- Phone UI scripts can composite a frame into one picture with `vise.gameui.raster_frame` and inspect the shared 400-sprite limit with `vise.gameui.sprite_budget`.
- VFS supports raw layouts such as non-resource `.zmt` files and checks the stock slot before replacing it.

## What it provides

- Hosts Luau 0.748 scripts and native VISE C/C++ plugins (ABI 1.11).
- Shared in-title phone **Apps** folder for phone-based mods, plus native 3D phone contacts, Messages app 2-way SMS/calls (`PhoneComms`), shared Social Feed (`VISE::_SOCIAL_*`), and up to 64 shared UI pictures.
- The title's own phone notifications (including light SMS bubbles that open straight into the sender's chatroom on `[↑]`), incoming calls (`[↑]` answers), live phone tile notification dots (`vise.gameui.phone.app_dot`), and handset tasks with their sounds, for scripts that use `PhoneComms`. Where the title's notification can't be used, VISE draws a notice card instead.
- Two `vise.ini` switches for when another mod needs the same hooks: `game_ui_phone = false` leaves the title's phone alone, `game_ui_text = false` its text lookup.
- Bank charges for script shops (`VISE::_BANK_DEBIT`, used by `WardrobeShop`), `vise.anim.pose.set_many` to pose many bones in one call, and `VISE::_START_GPS_ROUTE_TO_BLIP` for scripted mission GPS routes.
- Text label overrides, single UI pictures, picture asset overrides, HUD gradients/clipping/canvases, supplemental `ui_kit` Unicode glyph atlas rasterization (via bundled/system Linux fonts), callable phone contacts, phone select watch, standalone custom weapon registration (`vise.weapon.register`), live TimeCycle (`vise.timecycle.*`), Weapon Ballistics (`vise.weapon.tuning.*`), ModShop (`vise.modshop.*`), Vehicle Durability (`vise.vehicle.durability.*`), Story VM Script Launcher (`vise.story.*`), `vise:vehicle_shop` events, `vise.screen` RGBA-to-PNG export, full ViceHook 0.34.0 compatibility (351 bridged exports including `hookInstall`/`hookRemove`, `drawBlur`, `catalogGet*`/`thumbGet*`, `vehiclePartValue`/`vehicleSirenTraffic`/`vehicleWheels`, `weaponStat*`, `pedAmmo*`/`pedsDressed`/`pedWorn*`/`pedBody*`, `award*`, `updates*`, `hudTextCard*`, `phoneContacts`/`phoneSims`/`phoneSimThreads`/`phoneCall`, plus `layer*`, `inputOwner*`, `entityOwner*`, `radioStation*`, `phoneScreen*`/`phoneHome*`/`phoneThreads`/`phoneMessages`/`phoneAppBadge`, `pedBoneTransform*`/`pedBonesSet`, `pauseRow*`, `alert*`, `settings*`, `itemInfo*`/`itemPrice*`/`wardrobeItems`/`wheelItem*`, `vehicleHandling*`/`vehiclePlate*`/`vehiclePedal`/`paintNearest`, `drawGradient`/`clipBegin`/`textStyleCreate`/`drawGameText`/`getTextHeight`, `worldToScreen`/`worldGetNear`/`raycast`, `gameState`, `keyIsDown`/`holdGamePad`, `config*`/`modLog*`, `holdPauseSave`/`saves*`, `animScene*`, `phoneReminders`, `vehicleModFits`), and 166 built-in `VISE::_*` natives (including `VISE::_VEHICLE_KIT_ADD`, vehicle handling/mod-kits/plates/paints/light-groups/part-params, guarded entity pools and world doors, weather/snow/wetness/wind/clock overrides, law/wanted, ped bone poses, weapon info, tracked async spawns, and native wardrobe/clothing-store/subtitle/fragment-breaking natives).
- Unified one-folder mod packages (`.pengvin/data/vise/packages/<id>/vise.mod.json`) across Luau, VFS, and Textures (survives VISE updates), plus `scripts/lib/` helpers (`body_rig.luau`, `door_helpers.luau`, `pose_helpers.luau`, `vehicle_helpers.luau`, `weapon_helpers.luau`, `world_helpers.luau`).
- **VISE Menu**, upstream's trainer menu (v1.2.0), drawn through PengVIn's overlay with high-DPI/4K font rasterization density: every page (including Animal Controls and World Chaos), keyboard and D-pad controller navigation with optional gameplay input lock, filter search, picture previews, sounds, 10 locale packs (including expanded Simplified Chinese `zh-CN`, Vietnamese with Latin Extended Additional glyphs, Korean, Russian, and CJK), saved vehicles and prop sets, Current-Vehicle Preset Scanner, and the rows Luau scripts and other plugins add. **Insert** or **RB + D-Pad Left** opens it, along with the script and plugin settings windows. To change or clear either bind: Pause menu → PengVIn → Mods → VISE → Hotkeys → Toggle VISE Menu. *(If you previously rebound the keyboard key in an older version, set or reset the controller bind there.)*
- **Native console**, upstream's developer console (`vise-console`): call any native by name with Tab completion, `find`, `hash`, `peek` memory and command history. It is off by default, as in upstream's Windows package. Turn it on with the **Native console (`)** setting (Pause menu → PengVIn → Mods → VISE); the change applies at once. Then **`** (the key left of 1) opens and closes it, and Esc closes it. While it is open, the game and other mods' hotkeys do not get your typing.
  - Options go in `plugins/vise-console.ini` inside the VISE mod folder (create it): `toggle_vk=` (key code, default `0xC0`), `log_calls=0` to stop logging, `show_log=0` to start with VISE's log lines hidden, `max_output_lines=` (1–256). Read when the console starts.
  - `peek` knows only `module` (the game executable) as a module name.
  - Native names come from `profiles/1.0.2.1.json` and `profiles/natives.1.0.2.1.json` in the mod folder.
  - Calls are logged to `vise_console.log` in VISE's data folder.
- **vise-vfs**, upstream's file override plugin, built in. Its folders are inside the VISE mod folder:
  - `mods/<mount>/…` replaces a file the title opens by path: `mods/common/data/handling.meta` is read in place of `common:/data/handling.meta`, and `mods/audio/sfx/…` in place of `audio:/sfx/…`. Files directly in `mods/` are ignored. Sibling PengVIn mods registering a `vfs` folder via `vise:register_vfs` have their `<mount>/` overrides and `patches/` registered directly with `vise-vfs` before startup files load (user files in `mods/` and `packages/` still take precedence).
  - `mods/stream/…` adds streaming assets (models, textures, animations and the rest), as upstream's `mods/stream` does. `.zcd`, `.mrf`, `.zfd` and `.zmmd` files there also fill the custom animation catalog that Luau's `vise.anim.list_custom` / `vise.anim.graph.*` and VISE Menu read.
  - Animation files other PengVIn mods stage into `stream/` through VISE (`vise:register_vfs`) are in the same catalog, and announced with `vise.vfs.anim_registered` (and `vise.vfs.animgraph_registered` for an `.mrf`).
  - A file's full path on disk must fit in 250 bytes as the game sees it, or the file is skipped and counted in VISE's log.
  - `mods/patches/…` (and `mods/<mod>/patches/…` inside VISE's own `mods/` folder) apply layered `.vpatch.json` XML/PSIN patches and `preset.json` presets via `vise-vfs` (with Luau `scripts/lib/xml_patch.luau` helpers).
  - A mod that writes `packages/<id>/` (or files in `mods/`) after VISE started should emit the `vise:rescan` event (payload ignored) once all writes finish: before the first script tick `vise-vfs` rescans immediately and arms early attach, and once ticks are running it rescans on its next script tick (including removed or changed packages, though files the title already read during startup stay stock until the next launch), while `vise-textures` reloads synchronously in the event callback without coalescing until the title opens a planned texture pool (after which texture changes apply from the next launch).
  - Options go in an optional `vise-vfs.ini` in the mod folder or its `plugins/` folder, as on Windows. Relative `packages_dir` resolves against `.pengvin/data/vise/` (while `mods_dir` and `stream_dir` stay under VISE's mod folder; `vise-textures` always scans `.pengvin/data/vise/packages/`).
  - Needs PengVIn's mod ABI 1.6 (title paths, memory regions and detours). On an older PengVIn the plugin still loads and lists the files, but overrides nothing and says why in the log and in VISE Menu.
- Texture packs (`vise-textures`): `.dgtex` files in `mods/textures` inside the VISE mod folder add their textures to the title (title version 1.0.2.1 only) with base-mip residency requests.
  - Another PengVIn mod's `mods/textures` works too: VISE links its `.dgtex` files into that folder while it runs, as it does with `mods/stream`, and takes them out again when it closes (or at the next start, after a crash). A file of yours with the same name is kept and used instead. `.pengvin-staged-textures` there lists the linked files.
  - Textures have to be there before the title opens the texture file they add to. Any that come later apply from the next launch, and the log says so.
- Settings tabs native plugins draw with Dear ImGui 1.91.6: they get VISE's context from `vise_core_get_imgui_context()` (`port/vise_imgui_port.h`).
- Plugin entries in the title's pause menu, including the native left-sidebar **VISE Plugins** submenu (or top-level entries with `pause_plugins_submenu = false` in `vise.ini`) and built-in **VISE Settings** page.
- VISE Menu's installed add-on list reads `.pengvin/data/vise/VehicleForge/addons.tsv` (or `VehicleSDKStudio/addons.tsv`), where Windows reads `%LOCALAPPDATA%`. Add-on models still register through vise-vfs's `stream/addon/`.
- On Windows the mods folder itself is the one place: `.asi` plugins and `.luau` scripts directly in it, and `scripts/`, `textures/`, `stream/` and `packages/` there instead of the folders named below.
- Your own Luau scripts go in `.pengvin/data/vise/user-scripts/` in the mods folder. VISE makes the folder when it starts, and updates leave it alone.
  - Don't keep them in `mods/vise/scripts/`, which every VISE update replaces, or `.pengvin/data/vise/scripts/`, which VISE empties at every start (except `.data`, the scripts' saved data).
  - If you kept scripts in `mods/vise/scripts/` and updated, look in `.pengvin/data/vise/recovered-scripts/`. The first time this version starts, it moves there the scripts from your last launch that no installed mod has. Nothing runs from that folder: move yours to `user-scripts`. Edits to VISE's or a mod's own files are not saved, and neither is anything if you already launched `0.9.7-pengvin.10` after updating.
  - Modules for `require` go in its `lib/` folder.
  - VISE Menu's **Create Starter Script** saves its script there.
  - Where VISE or a mod has a file of the same name, theirs is used and the log says so. Give yours another name.
  - `user-scripts` can itself be a link to a folder elsewhere; links inside it are skipped.
- Live script editing: save a script in `user-scripts` or a mod's `scripts` folder and the running game loads it.
- The update reminder: at start VISE asks GitHub once for its latest release (through PengVIn's HTTP call for mods) and shows the "Outdated VISE" watermark bottom right when a newer one exists. `update_reminder = false` in `vise.ini` or VISE Menu's reminder row turns it off. Needs a PengVIn with the HTTP call; on an older one nothing is fetched and the log says so.
- **DevBridge / MCP developer tooling**: loopback HTTP debug server with live Luau eval, fixed read-only player/animation inspection, logs, perf, plugins, script listing and hot-reload, plus `POST /v1/menu/action` to drive VISE Menu. Requests enforce a loopback `Host`, reject any `Origin`, require JSON POST bodies, and use a per-session bearer token written to `devbridge.json` (mode 0600).
- **Host-side screenshot helpers** in the repository at `tools/vise-mcp/`: clean game frames via PengVIn `card_grab` (`scope: "game"`) and composited game-window frames with VISE/mod overlays via X11/XWayland or Wayland portal ScreenCast (`scope: "composited"`). These tools are source-only and are **not** copied into the built/installed `mods/vise/` package.

## Not ported

- Custom script fonts, `vise.ui.draw_game_atlas`, and early plugin startup (`vise_plugin_start_early`).
- In VISE Menu, these say they are unavailable instead of acting: Quit Game, Reload Eligible Plugins, the Fast Run speed hook (Fast Run uses its scripted path), freecam right-mouse look and mouse-button hotkeys, tattoo and icon previews. Korean needs a system font with Hangul (Noto Sans CJK, Source Han Sans KR or Nanum Gothic); without one, boxes are drawn instead.
- vise-vfs's Windows-only private mount probe, Windows Named Pipe (`\\.\pipe\VISE-Menu-Control`), Windows Bink intro-video skip, `vise.screen.capture_png` live window capture (RGBA-to-PNG export works), ViceHook `captureScreen` WIC frame capture, ViceHook `textureSwapAdd`/`textureReplace` DirectStorage IAT hooks, ViceHook `holdGamePad` arbitrary per-button title suppression (`blockGameInput(VH_BLOCK_PAD_NAV)` works), ViceHook `cameraViewMode`/`cameraViewModeSet` live hook patching, and ViceHook's `vehicleModFits` Windows catalog lookup (returns `-1` / unknown on Linux). ViceHook `savesBackup`/`savesRestore` require `VISE_SAVES_DIR` or `ViceHook.ini [saves] folder=` on Linux.

## DevBridge / MCP settings

VISE registers live settings in the Launcher and in-game `Pause → Settings → PengVIn → Mods`:

| Setting | Type | Default | Notes |
| --- | --- | --- | --- |
| `Enable MCP bridge` (`mcp_enabled`) | bool | `false` | Starts/stops the loopback DevBridge HTTP server. |
| `MCP port` (`mcp_port`) | choice | `19660` | Presets `19660`, `19661`, `19662`, `19670`, `19680`, `20000`; busy ports fall back automatically. |
| `Allow Luau eval` (`mcp_allow_eval`) | bool | `false` | Gates only arbitrary `vise_eval` / `/v1/eval`; fixed inspect tools stay available. |
| `Screenshot backend` (`mcp_screenshot_backend`) | choice | `Auto` | `Auto`, `PengVIn`, `X11`, `Wayland`, `Off`. |

Upstream's `vise.ini` switch works too, with its own port and token (no fallback; without a token the bridge takes no auth, as upstream):

```ini
[dev_bridge]
enabled = true
port = 19660
token =
```

Eval still needs `Allow Luau eval` either way.

The game runs in a network of its own, so PengVIn opens the listener on the machine's `127.0.0.1` for VISE (mod interface 1.6, and `network = true` in VISE's `mod.toml`). Without them VISE logs `DevBridge failed to start:` and the reason. The actual bound port, game PID, `"listener": "host_loopback"` and the session's bearer token go to `.pengvin/data/<mod-id>/devbridge.json` (mode 0600); the MCP client reads that file via `VISE_GAME_DIR` and connects to the port directly.

## MCP client setup

Python 3.10+ tools live in this repository at [`tools/vise-mcp/`](tools/vise-mcp/README.md)
and are **not shipped in the installed mod package**. Run them from a clone/download of the
repository; `VISE_GAME_DIR` still points at the PengVIn mods folder (directory containing
`.pengvin/`) so the client can discover `devbridge.json`, the game PID and the session token.

- `configure.py` / `setup.sh` configure MCP clients (OpenCode, Claude, Cursor, Codex, Windsurf, generic JSON) with backups; they need the PengVIn mods folder (`--game-dir`). Tools are never installed into the mods folder.
- `vise_mcp.py` is the stdio MCP server; `vise_debug.py` is a standalone CLI (`doctor`, `status`, `screenshot`, `eval`, `logs`, `perf`, `scripts`, `reload`, `authorize-wayland`, `crash`).
- `x11_capture.py` / `wayland_capture.py` / `capture_image.py` are host-side composited screenshot helpers; never loaded into the game process.

Quick start (from the repository checkout, e.g. `cd vise`):

```bash
export VISE_GAME_DIR=/path/to/PengVInMods
python3 tools/vise-mcp/configure.py --client auto --game-dir "$VISE_GAME_DIR" --print-only --json
python3 tools/vise-mcp/vise_debug.py doctor --game-dir "$VISE_GAME_DIR"
```

On Wayland, authorize the xdg-desktop-portal ScreenCast window picker once for exact
window capture:

```bash
python3 tools/vise-mcp/vise_debug.py authorize-wayland --game-dir "$VISE_GAME_DIR"
```

`scope: "game"` screenshots are the frame the game presented, without VISE's own windows and VISE Menu (on Windows they include them); `scope: "composited"` ones come from the helpers above.

## Luau eval safety

`vise_eval` / `POST /v1/eval` runs on the Luau script tick thread. A native call that
faults inside a chunk (for example a raw `buffer` passed where a script-array out-parameter
is expected) raises a Lua error there (`vise.native.call failed: internal`); PengVIn turns
a native off for the session after its third fault. If the title itself stops on an error (a
fail-fast), it still closes. A blocking native
call can block that thread until the game/VISE restarts; the eval timeout cannot
interrupt a native call already in progress. Lock acquisition is bounded and later evals
return HTTP 503 `Luau runtime busy` instead of hanging. `/v1/health` reports
`luau_plugin_faulted`, `luau_eval_active`, `luau_eval_queued`, `luau_eval_elapsed_ms`,
`luau_eval_stalled`, `luau_script_tick_stalled`, `luau_script_tick_age_ms`, and sets
`luau_eval_ready=false` while the plugin is faulted or the runtime is stalled.
`/v1/plugins` reports `loaded` and `faulted`; `vise_status` prints a quarantined plugin
as `[faulted]`. The MCP client distinguishes request timeouts from transport failures,
probes `/v1/health` on timeout, and reports when the bridge is reachable but the request
stalled.

## Game watchdog

`stop_game_watchdog = true` in `vise.ini` stops the game's 30-second hang watchdog, as on Windows. PengVIn's own `dev.hold_watchdog` patches the same watchdog, so only one of the two is needed.

## Third-party

- Dear ImGui 1.91.6 (MIT), `third_party/imgui/LICENSE.txt`.
- Liberation Sans 2.1.5 (SIL OFL 1.1), `menu/fonts/LICENSE-LiberationSans-OFL.txt`.
- Selawik (SIL OFL 1.1), `menu/fonts/LICENSE-Selawik-OFL.txt`.
- Noto Sans CJK SC 2.004, a subset (SIL OFL 1.1), `menu/fonts/LICENSE-NotoSansCJK-OFL.txt`.

## Credits

Made by [letilav0](https://github.com/letilav0/VISE) and contributors.
