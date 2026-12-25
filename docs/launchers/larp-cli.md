# `larp.exe` operator subcommands

Reference for the read-only utility subcommands a launcher or an operator
runs between game sessions. Each one is opt-in and does not change the
title's behaviour on its own; new runtime knobs live under `LARP_*` env
vars described alongside.

Built by Lucas.

## `larp.exe bcpack-warm`

Open the BCPack decoded-result cache without starting the title.

| Flag                | What it does                                                                                                                                      |
|---------------------|---------------------------------------------------------------------------------------------------------------------------------------------------|
| (no flag)           | Opens the cache, waits for the background read of `index.bin`, prints `state`, `entries`, `data`, `cap`, `full`, `writing`, `queued`.             |
| `--cap-gb N`        | Overrides `LARP_DSTORAGE_CACHE_GB` for this process (1..=4096).                                                                                   |
| `--wait SECONDS`    | Caps the wait on the background read (default 30 s).                                                                                              |
| `--list <GAME_DIR>` | Scans the folder and prints one line per candidate extension (`.bcpk`, `.dds`, `.bin`, `.tex`, …) with file count and bytes. Does not touch the cache. |

Reads only. New entries come from real runs — a title's BCPack request off
a file source writes the decoded bytes back.

## `larp.exe verify-vendors`

SHA-256 the upscaler and frame-generation DLLs this install would load.

| Family     | Env folder                | Basenames                                                      |
|------------|---------------------------|----------------------------------------------------------------|
| DLSS       | `LARP_DLSS_PATH`          | `nvngx_dlss.dll`                                               |
| XeSS       | `LARP_XESS_PATH`          | `libxess.dll`, `libxess_dx12.dll`                              |
| FSR 4      | `LARP_FIDELITYFX_DIR`     | `amd_fidelityfx_upscaler_dx12.dll`, `amd_fidelityfx_dx12.dll`  |
| DittoSR    | `LARP_DITTOSR_PATH`       | `dittosr.dll`                                                  |
| Streamline | `LARP_STREAMLINE_DIR`     | `sl.interposer.dll`, `sl.dlss_g.dll`                           |
| OptiScaler | `LARP_OPTISCALER_DIR`     | `OptiScaler.dll`, `OptiScaler.asi`, `nvngx.dll`, `dlss-enabler.dll` |

Roots per family: the env folder (when set), the folder holding `larp.exe`,
each `--dir DIR` passed on the command line (may be repeated).

Flags:

| Flag              | What it does                                                                                                                                      |
|-------------------|---------------------------------------------------------------------------------------------------------------------------------------------------|
| `--dir DIR`       | Extra folder to scan (may be repeated).                                                                                                           |
| `--verbose`       | Print a line even when a family has no hits (shows the roots it looked in).                                                                       |
| `--expect FILE`   | Compare every hash against an allow-list. Lines `basename sha256hex` (plus `#` comments and blank lines). Mismatches print `FAIL` and exit 1.     |

Example allow-list:

```
# vendors.allow.txt
nvngx_dlss.dll  e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855
libxess.dll     ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad
```

Hashes are inline FIPS 180-4 SHA-256 so the subcommand adds no new
dependency.

## `LARP_SHADER_REPLACE_FALLBACK=<folder>`

Last-resort shader-replacement folder. The normal discovery order is kept:

1. `LARP_SHADER_REPLACE=<folder>` (if set),
2. `<exe_dir>\shader-replace`,
3. `<exe_dir>\..\..\shader-replace` (build tree),
4. `LARP_SHADER_REPLACE_FALLBACK=<folder>` (new).

Only kicks in when none of the first three exist. A distribution can ship a
default `shader-replace` the player's own folder silently overrides,
without the layer having to merge two sets.

## Controller glyph families (`LX_DXR_CONTROL_GLYPHS_*_FILE`)

The runtime can replace the title's native controller glyph movie with an
original drop. The glyph art lives in one of two forms:

- A combined movie file hinted at `LX_DXR_CONTROL_GLYPHS_FILE=<file>`,
  patched at runtime by `live::initial_movie` for the active family.
- Three per-family files, one each for Xbox, PlayStation and keyboard:

  | Env override                                | File discovered next to `larp.exe` |
  |---------------------------------------------|------------------------------------|
  | `LX_DXR_CONTROL_GLYPHS_XBOX_FILE`           | `lx-controles-xbox.gfx`            |
  | `LX_DXR_CONTROL_GLYPHS_PLAYSTATION_FILE`    | `lx-controles-playstation.gfx`     |
  | `LX_DXR_CONTROL_GLYPHS_KEYBOARD_FILE`       | `lx-controles-keyboard.gfx`        |

Discovery order:

1. `LX_DXR_CONTROL_GLYPHS_FILE` (the combined drop),
2. `LX_DXR_CONTROL_GLYPHS_<FAMILY>_FILE`,
3. `LX_DXR_CONTROL_GLYPHS_DIR\lx-controles-<family>.gfx`,
4. `<exe_dir>\lx-controles-<family>.gfx`.

`LX_DXR_CONTROL_GLYPHS_AUTO=1` keeps the live family switch: the running
family (Xbox / PlayStation / Keyboard) follows real pad vs. keyboard
activity, and the movie served is re-patched for each family on the fly
through the combined drop, or re-read from the per-family file when that
family has one.
