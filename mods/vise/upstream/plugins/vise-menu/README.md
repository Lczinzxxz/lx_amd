# VISE Menu (`vise-menu.asi`)

First-party, clean-room MIT trainer plugin for **VI (1.0.2.1)** built strictly against **VISE C ABI 1.1**.

## Highlights

- **Picture Previews** — Highlight supported models and items to see artwork from the local game's UI store. Toggle it under Settings. Missing pictures leave the panel hidden. Variants can share a base model, species or category icon as indicated on the card. The reader uses Kerosene's port of [bcpack-rs](https://github.com/Ahmet-Dedeler/bcpack-rs) by Ahmet Dedeler. See [credits and licenses](PREVIEW_NOTICES.md).
- **100% Verified 1.0.2.1 Natives** — Every feature calls verified native hashes from `src/natives.hpp` through `vise_host_api_v1::invoke_native` on the game script thread. Zero raw memory offsets and zero game-pointer dereferences.
- **Classic VMenuBase-Style Overlay** — Pure `ImDrawList` transparent, click-through D3D11 overlay (`OverlayD3D11`) that never steals input focus from the game, with 5 built-in themes (`Classic Blue`, `Vice Dusk`, `Crimson`, `Emerald`, `Midnight`), smooth selection animation, toast notifications, and an optional digital speedometer HUD.
- **Safe Lifecycle & Crash-Guard Persistence** — Automatically suppresses the overlay in offline hosts (`has_natives() == false`), restores player/entity/world states cleanly on unload, and protects `%LOCALAPPDATA%\VISE\vise-menu.json` with a 60-second `config.applying` crash-guard marker.

## Gameplay input

Use the D-pad to navigate. The left stick remains available to freecam. **Settings > Lock Game Input** defaults to on and suppresses gameplay actions each script tick while the trainer is visible. Turn it off to move while browsing. Menu navigation keys and buttons stay reserved.

To override the saved profile, add `lock_game_input = true` or `lock_game_input = false` under `[vise]` in `vise.ini`. When the key exists, changing the toggle updates it too.

## Opening the menu from another plugin

Emit `vise.menu.open` on the existing VISE event bus. For example, a C++ plugin
with a `vise::Host` can call `api.emit_event("vise.menu.open", "{}")`, and a
Luau script can call `vise.events.emit("vise.menu.open")`.
The live menu ignores the payload and opens on the next overlay input pass.
Repeated requests leave an open menu on its current page. Requests made or
processed in the background are discarded. Offline hosts have no listener.
Successful emission confirms dispatch or queueing. Use `is_menu_open` on a
later tick to check the host's menu state.

## Controls

| Key | Action |
| :--- | :--- |
| `F4` / `Insert` | Open / Hide menu (configurable in Settings) |
| `Arrow Keys` / `Numpad 8 2 4 6` | Navigate rows & adjust sliders/choices |
| `Enter` / `Numpad 5` | Activate / Toggle / Enter submenu |
| `Backspace` / `Numpad 0` | Back / Close menu |
| `F6` | Quick Teleport to active map waypoint |
| `W A S D` / `Space` / `Ctrl` / `Shift` / `Alt` | Noclip or Freecam flight (works even while menu is open) |
| `I J K L` / `Q E` / `R` | Freecam pitch/yaw look, roll tilt, and level horizon |
| `E` (in vehicle) | Horn Boost when enabled |
| `Ctrl+K` (menu open) | Bind the highlighted row to a key |

## Row Key Bindings

Action, toggle, slider, and choice rows can run from a key or a `Ctrl` / `Alt` / `Shift` chord while the menu is closed. Bindings are **empty and off by default**.

- Highlight a row, press `Ctrl+K`, and press the key or chord. Use `Esc` to cancel or `Delete` to remove the binding. The prompt stays open until the key is released to prevent accidental menu navigation. Binding a row again replaces its key. The per-object and nearby-NPC pages use positions in changing lists, so their rows are unavailable for binding.
- Turn on bindings in **Settings → Key Bindings**. Press `Enter` on a binding to cycle **Always / On foot only / In a vehicle only**. Use `F7`, `X`, or `Square` to remove it. Press **Remove All Key Bindings** twice to clear the list.
- A binding performs the same action as `Enter` on the row. Toggles flip, sliders apply their current value, and choices step to the next option. Submenus, searches, and text prompts are unavailable for binding.
- Bindings run once per press when the menu and prompts are closed, the game has focus, and the script thread is live. A bare `F9` binding works while holding `Shift`, and `Ctrl+F9` takes precedence over `F9` while `Ctrl` is held. `Alt` must match the binding exactly. The game also receives the keystroke.
- `Alt+F4`, keys used by Quick Hotkeys, and chords assigned to another row are reserved. The menu opens with `Insert` by default. Choosing `F4` keeps `Insert` as a secondary key. Menu keys require `Alt` in a row binding, with a warning. `Esc`, `Enter`, and `Delete` are reserved for prompts. Plain letters, digits, `Space`, `Tab`, supported mouse buttons, and `F2` (vise-mnk) are allowed with a warning.
- `vise-menu-settings.json` stores up to 64 bindings under `"row_key_bindings"`, using text chords such as `"Ctrl+F9"`. Stable row IDs such as `"self/god_mode"` use the page ID and untranslated label (or registered extension command ID for C++ plugins and Luau `custom_menu.json` items). Bindings survive language changes, and missing rows appear as `N/A`.
- **Opt-In Local Control Pipe (Stream Deck / Macro Pads):** Disabled by default (`"control_pipe_enabled": false`). Enable under **Settings → Key Bindings → Local Control Pipe (Stream Deck)** to accept line-delimited JSON commands (`ping`, `status`, `list_rows`, `list_binds`, `invoke`, `toggle`) over `\\.\pipe\VISE-Menu-Control` with a current-user-only DACL and zero open TCP ports. See [docs/menu-keybinds-and-control-pipe.md](../../docs/menu-keybinds-and-control-pipe.md).

## Menu Tree

- **Self Menu**: Protagonist Switcher (Jason <-> Lucia), **Criminal Profile** submenu (`self_criminal_profile`: Jason / Lucia / current protagonist tier and score, Apply a target tier from Professional to Irredeemable, optional Lock; changes the story save), **Jason & Lucia Relationship** submenu (`self_relationship`: read value `0`–`100` / tier / lock, set value in steps of `5` with an explicit Apply that widens bounds, sets, and clears bounds, one-way Lock via `PLAYER::_LOCK_PROTAGONIST_RELATIONSHIP_LEVEL`; changes the story save, unconfirmed on 1.0.2.1), **Scenarios & Emotes** submenu (`self_scenarios`: 742 live-registry-verified 1.0.2.1 NPC scenarios across 10 searchable categories via `TASK::TASK_START_SCENARIO_IN_PLACE_HASH`), **Bodyguards & Companions** submenu (`self_bodyguards`), God Mode, Infinite Health, Bulletproof / Fireproof / Explosionproof / Meleeproof, No Ragdoll, Invisible (visibility + alpha with clean restore), Low / Zero Gravity (with Spacebar float), Super Jump, Fast Run (`1.0x`–`3.0x`), Infinite Stamina, Noclip + Speed (`5`–`150 m/s`), Heal & Full Armor (all 6 armor zones), Clean Ped, Add Cash (`+$1K` / `+$10K` / `+$100K` / `+$1M`), typed Add / Remove / Set Amount, Transfer Money between Wallet / Bank / Stash (with rollback), Unstick / Rescue Self.
- **Wanted Level**: Never Wanted, Police Ignore Player, Everyone Ignore Player, Crimes Add No Stars, Set Wanted Level (`0`–`6`), Max Wanted Level (`0`–`6`), Clear Wanted Level Now, and a **Criminal Record & Heat** sub-page (Clear Crime Record, Absolve Crimes / Witnesses / Recognition, Wipe All Heat & ID, Timed Law Exemption `30 s` / `1 min` / `5 min` + Revoke, live law pursuer count, Auto-suppress Witness Reports).
- **Vehicle Menu**: Categorized Spawner (110 binary-verified 1.0.2.1 models across 14 categories: Super, Sports, Sports Classics, Muscle, SUVs, Off-Road, Coupes & Sedans, Motorcycles, Boats, Helicopters, Planes, Emergency, Military, Utility & Vans) + Spawn by Name / 0xHash + Spawn Options, Vehicle God Mode, Bulletproof Tyres, Auto-Clean, Auto-Flip Upright, Vehicle No Gravity, Repair & Wash, Speed Boost, Horn Boost, Fill Nitrous Now / Infinite Nitrous (`VEHICLE::_SET_NITROUS_LEVEL`), Top Speed Multiplier, Flip Upright, Engine On/Off, Lock Doors, Speedometer HUD (`Off` / `KM/H` / `MPH`), Delete Current Vehicle.
- **Weapon Menu**: Categorized Give Weapons (68 binary-verified `weaponspec_*` weapons across 9 classes: Pistols, Revolvers, SMGs, Shotguns, Assault & Tactical Rifles, Snipers, Heavy & Launchers, Thrown & Melee, Tools & Sports + Give All / Give Category), Infinite Ammo, No Reload, Explosive Ammo, Teleport Gun, Explosion Gun, Airstrike Gun, Explosion Type selector (`0`–`67` verified `eExplosionTag`), Refill Current Ammo, Remove All Weapons.
- **Teleport Menu**: Safe Multi-Frame Waypoint Teleport, Nearest Road, **Quick Teleport Presets** (`tp_presets`: 27 Leonida landmarks, sky overlooks, and `+1km` cardinal hops), **World POIs & Shops** (`tp_pois`: 2,757 verified Leonida shops, safehouses, gun stores, Pay 'n' Sprays, gyms, tattoo parlors, banks, venues, bars, districts, and landmarks across 16 searchable categories with official `en-US` labels — coordinates & hashes credited to [shyncf-source/gta6-runtime-hashes](https://github.com/shyncf-source/gta6-runtime-hashes)), Undo Last Teleport, Teleport Forward (`5`–`100m`), Teleport Up (`10`–`500m`), Teleport to Space (`4000m`), Saved Locations & Bookmarks.
- **Camera & Freecam**: 6-DoF Cinematic Freecam (`CAMERA::CREATE_CAMERA_WITH_PARAMS`, 4-cell `SET_CAM_COORD`, 5-cell `SET_CAM_ROT`, `RENDER_SCRIPT_CAMS` with streaming focus & clean restore), Freecam Speed (`5`–`150 m/s`), Live Freecam FOV (`20`–`120 deg`), Look Sensitivity (`30`–`180 deg/s`), Motion Blur (`0.0`–`1.0`), Freeze Player in Freecam, Sync FOV from Gameplay Cam, Level Horizon, Teleport Player to Camera, Gameplay Shake Amplitude (`0.0x`–`2.0x`), Reset Gameplay Camera.
- **World & Time**: Live/Preset Weather via 4-arg `MISC::SET_CURR_WEATHER_STATE`, Restore Original Weather, Force Lightning Flash, **Surface Wetness Override** (`0.0`–`1.0` + Clear via `0xA0A82DD5D52BBF6E` / `0xA117AF47CF2C2E11`, replacing orphaned `MISC::SET_RAIN`), Wind Speed floor, **Ocean & Water** submenu (`Ocean Wave Intensity (Beaufort)` `-1` Auto / `0` Glassy Calm – `12` Hurricane via `WATER::_OVERRIDE_OCEAN_BEAUFORT_SCALE`, `Global Water Height Offset (Flood)` `-10.0m`..`+100.0m` + `Reset Water Level (0m)` via `WATER::_SET_GLOBAL_WATER_HEIGHT_OFFSET`, `Calmed Wave Height Scaler` `0.1x`–`5.0x` via `WATER::SET_CALMED_WAVE_HEIGHT_SCALER`, Reset All Water Overrides), **Visual FX & Timecycles** submenu (Night Vision, Thermal Vision, Blackout, Timecycle Strength `0.0`–`2.0`, Clear / Fade Out Timecycle, 7 binary-verified Timecycle Presets, Freeze/Stop AnimPostFX, Reset All Visual FX), **Population & Traffic** submenu (Traffic / Parked Vehicle / Pedestrian / Scenario Ped density multipliers `0.0x`–`2.0x`, Disable Road Population, Random Boats / Trains / Cops toggles, Clear Vehicles & Peds `50m` / `150m` / `300m`, Clear Ambient Traffic / Peds, Instantly Repopulate World, Ghost Town Preset, Reset Population Defaults), 6 Time Presets + `+1h` / `-1h` via 4-arg `CLOCK::SET_CLOCK_TIME`, Freeze Time, Clock Speed, Time Scale / Slow-Mo (`0.05x`–`1.00x`), Blackout, Clear Area (`50m` / `150m`), Gravity Well Pulse.
- **Misc & Radio**: Next Radio Track, Hide HUD, Hide Minimap, Clear Timecycle Modifier, Pause Game.
- **Settings**: Theme, Menu Width, Position X/Y, Toggle Key, Save / Load / Reset Defaults (`%LOCALAPPDATA%\VISE\vise-menu.json`).

## Building & Testing

Built as part of the root VISE CMake project on Windows x64 when `-DVISE_BUILD_PLUGINS=ON` (with offline smoke test `vise.offline.menu_plugin_smoke` enabled when `-DVISE_BUILD_HOSTS=ON`).

```powershell
cmake -S . -B build -DVISE_BUILD_PLUGINS=ON -DVISE_BUILD_HOSTS=ON
cmake --build build --config Release --target vise_menu_asi vise_menu_offline_smoke vise_menu_picture_tests
ctest --test-dir build -C Release -R "vise.offline.menu_(plugin_smoke|pictures_unit)" --output-on-failure
```

The picture test checks the catalog mappings and missing-store behavior offline.
To also test decoding and scrolling against a local game install, set `VISE_GAME_DIR` to the folder containing `data` and run `build/plugins/vise-menu/Release/vise_menu_picture_tests.exe --check-store`. This optional check reads the local UI store without launching the game.
