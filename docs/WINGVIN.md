# What WingVIn changes in PengVIn

WingVIn is a Windows port and fork of PengVIn. It plays your own dump of the Xbox Series title on a Windows PC. It follows PengVIn (Radicle project `rad:z2K8fticzSEZb5PF9YDFk2GHY3V3b`) up to commit `d5df33ff`. This page lists what differs from that commit.

Measurements below were made on a Radeon RX 7800 XT unless another card is named. RDNA 4 (RX 9000) has been played on, but its own paths were not measured.

## Changes

### Windows port: program, memory, threads, files

- **Windows stand-ins for Linux parts** (memory, faults, futexes, clocks, processor layout, files, network, programs, priority). `crates/pengvin-linux/src/*_windows.rs`, `winapi.rs`, `file_at.rs`, `mem.rs`, `mem/table.rs`.
- **The title's Windows layer** (threads, pausing, time, locks, saves, window, sockets, C runtime, media thread class). `crates/pengvin-win32`.
- **Loading the title:** thread storage goes through a `TlsAlloc` slot and the title's reads of it are rewritten; checksums of title code still see the shipped bytes; exception handling on Windows. `crates/pengvin-loader`.
- **Title patches and hooks** work on Windows (gate store, checks of title code, haptics, pads, resolution and others). `crates/pengvin-game`, `apps/pengvin/src/title`, `stream_pager`.
- **Card memory at the title's addresses:** large write-combined pools are card memory the processor writes into. `vk/placed.rs`, `mem_windows.rs`, `vk/arena.rs`. Off for comparison: `PENGVIN_ARENA_NO_BAR=1`.
- **Descriptor tables in card memory** on cards that are not NVIDIA's (`dev.gpu.tables_on_card`), with exact readbacks on by default on Windows. `xmem.rs`, `core/src/switch.rs`.
- **Faster feeding of the card:** only changed places of the address table are read again; ranges are found by search; written ranges are sorted in at once. `vk/feed.rs`, `mem/table.rs`, `mem_windows.rs`.
- **Faster waits:** sleep and wake with the system calls under `WaitOnAddress`. `futex_windows.rs`. As before: `PENGVIN_TEST_PLAIN_WAITS=1`.
- **Work handed on without sleep:** processors with one cache and 12 threads or more use PengVIn's job queue for two caches, with a short look-out before a worker sleeps. `vk/topology.rs`, `native_jobs/ready`. Off: `PENGVIN_TEST_SPLIT=0`.
- **Threads that serve the card** and the one that shows generated frames go first, as on Linux. `thread_windows.rs`, `vk/dlssg.rs`. Off: `PENGVIN_TEST_PRIORITIES=0`, `PENGVIN_TEST_PACER=0`.
- **Waits with an end** are given to Windows in steps of 100 ns, not rounded up to a millisecond. `futex_windows.rs`, `clock_windows.rs`.
- **Faster way into a save:** PengVIn reads ahead what the last load read; here through the handles of the streaming threads. `dstorage/ahead.rs`, `file_at.rs`.
- **Unpacked game data** is no longer kept a second time on processors with more than six cores, except on cards below 14 GB while they are short of memory. `dstorage/blocks.rs`. As in PengVIn: `PENGVIN_TEST_KEEPS=15`.
- **Saving:** a save's folder is flushed the way Windows wants it; a save 0.1.9 to 0.1.11 wrote but could not finish is kept. `xgamesave.rs`.
- **Start-up fixes:** addresses kept free for the title and the allocator; first card memory placed in 80 ms instead of 8 to 16 s. `mem_windows.rs`, `native_loader.rs`, `apps/pengvin/build.rs`.
- **Clean end:** the card is waited for, then the process ends itself without the clean-up of its libraries, which could wait for ever and keep the game in memory. The launcher goes on if Windows still holds an ended game. A save lock left by such a process is moved aside. `sys_windows.rs`, `run/child.rs`, `psm.rs`.
- **Own allocator:** mimalloc for the program, segment heap in the manifest. Gain not measured. `main.rs`, `build/windows_resources.rs`.
- **Random numbers and processor layout** come from Windows. `core/src/random.rs`, `cpu_windows.rs`.

### Window, HDR, sound, input

- **Window:** native window, borderless fullscreen (on by default) at the main screen's real size, raw mouse and keyboard, HDR brightness queries. `window_windows.rs`.
- **The launcher and the game open in front**, and the launcher opens where it was left. `window_windows.rs`, `gui/window_place.rs`.
- **HDR** with the included driver: HDR10 is offered while Windows has HDR on for the window's screen. `patches/windows/mesa.patch`, `window_windows.rs`.
- **Controllers:** Xbox, PlayStation and Nintendo pads through SDL 3 (`SDL3.dll` beside the program), with DualSense triggers, light bar, haptics and speaker; without that file Xbox pads through XInput. `input_windows.rs`, `input/sdl_windows.rs`.
- **Mods' web requests, listeners and helper programs:** `host_fetch_windows.rs`, `host_sockets_windows.rs`, `programs_windows.rs`.
- **Sound:** WASAPI shared mode, follows the default output, speaker layout from the output. `audio/sink_wasapi.rs`, `speakers_windows.rs`, `wasapi.rs`.
- **Mouse in the title's menus and map:** the map follows, drags and zooms; tabs, options, switches, sliders, cards, tiles, prompts and the map's lists take clicks. `pengvin_menu/pointer.rs`, `page/drag.rs`, `hle/src/menu_pointer.rs`.
- **Keys changed inside the game:** the pause menu's keyboard tab lists the title's actions; a press sets a key, saved in `input.key_binds`. Restore default not tried. `runtime/src/rebind.rs`, `rico`, `pengvin_menu/page/keys.rs`, `key_rows.rs`, `gui/bindings.rs`.
- **Mouse sensitivity** applies at once. `pengvin-hle`.
- **PengVIn's own hotkeys** (F3, Shift+F3, Shift+F9, F6) work as in PengVIn.

### Graphics driver and drawing

- **PengVIn's Mesa driver on Windows** for AMD cards. It is used when a one-time check in a separate process makes a device with it; else AMD's driver is used. Built from PengVIn's `mesa.patch`, Mesa 26.3.3, the WDDM2 part of Mesa merge request 47299 and own changes. `run/driver_windows.rs`, `run/driver.rs`, `setup/mesa.rs`, `setup/mesa_windows.rs`. Falling back to AMD's driver is not tested.
- **With that driver** the processor and card share one address, shaders use the card's own descriptors, and the console's machine code is given to the card. `vk/host.rs`, `pengvin-shader/src/recode`, `um.rs`.
- **Driver fixes on Windows** (`patches/windows`): more swapchain images, so frame generation shows its frames; fewer kernel waits; smaller graphics lists. Presentation for RDNA 4 is written.
- **Path for AMD's own driver:** an arena over ordinary Vulkan, texel views for formatted loads and stores, AMD shader shapes. `vk/arena.rs`, `pengvin-shader/src/spirv`, `host/driver/amd.rs`, `d3d12x/lean.rs`. Switches: `PENGVIN_NO_ARENA_TEXELS`, `PENGVIN_NO_ARENA_STORES`, `PENGVIN_FULL_FORMATS`, `PENGVIN_NO_CONSTANT_LOADS`.
- **Hang on AMD's driver mended:** 64 KiB of zeros are bound at the arena's start. `vk/arena.rs`.
- **Unset draw state** is now set once per command buffer. `draw_state.rs`.
- **Crash with indirect draws on AMD's driver:** they go by buffer. `vk/ffi/address_buffers.rs`, `ffi/draw.rs`.
- **AMD shader compiler limits** are lowered in memory: one large shader from 278 s to 1.9 s. `vk/compiler_limits.rs`. Off: `PENGVIN_NO_COMPILER_LIMITS=1`. Where not found, a shader rewrite is used instead (`ir/quads.rs`, off: `PENGVIN_NO_QUAD_SHUFFLES=1`).
- **Shader preparation:** the same full set as on Linux is made before play. Driver shader files are kept in `cache\driver-shaders` and split before 4 GiB. `core/src/driver_cache.rs`, `run/precompile.rs`, `d3d12x/precompile.rs`, `object_store`.
- **Faster shader translation (all platforms):** a title shader is put into the card's own code in about half the time, with the same result. `pengvin-shader/src/recode`, `gfx10`.
- **Depth pictures** are not shared with the transfer queue, so AMD's driver keeps its quick rejection of hidden pixels. `vk/image.rs`.
- **Scopes and binoculars in generated frames:** the lens is drawn again over each shown frame. Not tried with FSR or XeFG. Not used with Frame Warp or neural rendering. `d3d12x/list/lens.rs`, `vk/compose/lens.rs`.
- **Frame generation set up early**, and its shaders kept on disk, so that a loaded game comes up without a pause. `vk/dlssg.rs`, `pengvin-win32/src/apex_shaders.rs`.
- **No pauses with Apex NR (all platforms, Mesa's RADV only):** two of its shaders add up in shared memory by trying again until nobody was in the way, which could hold the whole game for up to 0.15 s. After one failed try the card now adds itself. `win32/src/float_sums.rs`. Off: `PENGVIN_TEST_SUMS=0`.
- **Raw texture readback** lands rows as on the console. `list.rs`, `textures.rs`. Off: `PENGVIN_RAW_READBACK=1`.

### Ray tracing

- **Hardware ray tracing on Windows**, with structures in card memory. `host_rt`, `vk`.
- **Ray tracing quality** setting `display.ray_tracing_quality`: Console (default), High, Ultra. Ultra was seen to work; High was not tried.
- **Repairs to the title's Ultra ray tracing**, always on (empty ranges, dot grid on cars, tile lists freed twice). `pengvin_menu/rt_guards.rs`.
- **AMD Ray Regeneration on Windows:** the bridge is built for Windows; AMD's DLL is fetched from AMD. An RX 6900 XT hung in it once (0.1.21, cause not known): on the RX 6000 series the log names the pass after a hang. `setup/rr.rs`, `setup/rr/dx12.hpp`, `external/rr.rs`.

### Frame generation and upscaling

- **FSR 4 on Windows:** the card's family is asked from AMD's kernel driver, so AMD's library picks FSR 4. `drm_windows.rs`.
- **FSR multi-frame generation (3x to 5x):** built for Windows; travels as its differences from AMD's DLL and is put together on the player's PC. `setup/mfg.rs`, `setup/mfg/windows.patch.zst`.
- **Components** chosen in the settings are installed before launch. `curl.exe` is found. `setup`, `run/plan.rs`.
- **Debug view** of generated frames only: `PENGVIN_FG_ONLY_GENERATED=1` (off). `vk/framegen.rs`.

### Menus, launcher, branding

- **WingVIn** name, logo and icon on the program, windows, launcher and start screen. About and credits still say what it is built from. `build/wingvin.ico`, `assets`, `pengvin-gui`.
- **Only what works is shown:** settings that need Linux parts are hidden; PengVIn's community links and problem reports are removed. `settings/layout.rs`, `gui`, `pengvin-gui/ui`, `pengvin-link`.
- **Launcher on Windows**, with platform parts, card list through DXGI, install step, crash reports and crash handling. `gui/*_windows.rs`, `launch_windows.rs`, `install_windows.rs`, `crash_report_windows.rs`, `diagnostics`, `core/src/gpu`.
- **Portable folders:** settings, saves, logs and cache lie beside the program. `settings.rs`, `core/src/paths.rs`.
- **Overlay:** card load read from AMD's library. `hud/card_load_windows.rs`.
- **Diagnostics:** Save report puts the newest logs, the settings and a capture in one ZIP file, without user or PC names. The launcher warns of what slows the title down on this PC. `gui/saved_report.rs`, `gui/platform_windows.rs`, `run/pc_windows.rs`.
- **Heavy ray tracing settings** carry a warning. The cheat menu shows WINGVIN.
- **Discord presence** works over Windows pipes; the icon shown is Discord's. `presence.rs`, `presence/pipe_windows.rs`.

### Mods

- **One place for all mods: the `mods` folder beside `WingVIn.exe`.** `.dll` mods, `.asi` plugins and `.luau` scripts go directly into it, by hand or with Add a mod. `.asi` and `.luau` files need VISE switched on. VISE's folders `scripts`, `textures`, `stream` and `packages` belong there too. Every 64-bit `.dll` there is loaded, as other loaders do, and can be switched off on the Mods page; PengVIn's own kind of mod waits until it is switched on. Files that stand in for Windows' to load mods (`version.dll`, `dinput8.dll` and the like) are not needed and are left alone.
- **Mods work on Windows:** `.dll` mods, Windows builds of the mod services (network, HTTP, audio decoding, fibers), and mods can be switched on. `runtime/src/mods`, `mod_browser`, `mod_builds.rs`, `mods_folder.rs`, `pengvin-mod`.
- **Spotify Radio on Windows:** Windows media controls and capture of one program's sound. `mods/spotify-radio/backend/windows`.
- **Cheat Menu and Villain Wear** adapted to Windows. `mods/cheat-menu`, `mods/villain-wear`.

### Updates and packaging

- **Updates** come over HTTPS from the project's releases on Gtahub, or from its Radicle project when that does not answer or has nothing newer, without Radicle or a key on the player's PC. The file list is signed (Ed25519); replaced files are kept for going back. `crates/pengvin-update`, `scripts/publish-update-windows.sh`. Two channels, Stable and Nightly (Updates page): a nightly is in the same project under `nightly/` and only offered to those who chose it.
- **Updates that cannot finish** wait for a virus scanner, then put the old version back. If the launcher cannot open, it says why and keeps it in `logs/launcher.txt`.
- **Build and source:** `build-windows.ps1`, `Cargo.toml`, `Cargo.lock`, `.gitattributes`, `README.md`, `patches/windows`.

### Stability and diagnosis (all platforms)

- **The title's addresses are kept free while the graphics drivers start** (Windows). On a Radeon RX 6800 they were taken, in memory and on the card, and the title closed as it started. Tried with the same reservation made on purpose on an RX 7800 XT, not yet on an RX 6000 card. `crates/pengvin-linux/src/mem_windows.rs` (`HIGH`), `patches/windows/mesa.patch` (`radv_wddm2_wsi.c`). Test: `PENGVIN_TEST_BIG_DRIVER`, `PV_TEST_BIG_DRIVER`.
- **Reads of a buffer that is not there give zeros** (AMD on Windows), as on Linux. The title makes such reads; the driver mapped nothing below 2 GiB for them, so Windows could reset the graphics driver. `patches/windows/mesa.patch` (`radv_wddm2_map_under_title`). Test: `PV_NO_UNDER=1` (the old way).
- **WingVIn's own driver or none** on AMD cards: it is handed to the Vulkan loader directly, so it is used as administrator too; without it, a message says so and the title does not start. `vk/own_driver.rs`.
- **A speed line in the log** every half minute: frame rate, 1% low, pauses, card, processor, memory. `pengvin-vk/src/speed_log.rs`.
- **Title pool watch:** logs the title's streaming pools and warns from 90% full. Pool sizes stay as shipped. `runtime/src/pool_watch*`.
- **Model reference diagnosis:** `PENGVIN_MODEL_REFS=1` (off). `runtime/src/model_refs.rs`.
- **Profiler and performance records** read and written on Windows. `pengvin-profile`, `core/src/diagnostics`.

### Measuring and test tools

- **Self-check** of the Windows parts, with card, memory, draw, picture and shader compile tests. `apps/pengvin-check`, `vk/*_speed.*`, `vk/raw_descriptors.*`, `probe.rs`.
- **Benchmark on Windows.** `benchmark`. `PENGVIN_STRESS=traffic=N,crowd=N` adds city load. `script_hook.rs`.
- **Card and frame timing:** `PENGVIN_CARD_TIMES`, `PENGVIN_CARD_KINDS`, `PENGVIN_CARD_COUNTERS`, `PENGVIN_TEST_FRAMES`, `PENGVIN_READ_COUNTS`. `d3d12x/card_times.rs`, `vk/kinds.rs`, `counters.rs`, `read_counts.rs`.
- **Debug probes**, all off by default: draw probe, marks, shader samples, test pad, scene steps, texture tools. `draw_probe.rs`, `marks.rs`, `shader_sample.rs`, `ready_code.rs`, `config/scenes/downtown.txt`, examples.

## Parts from other projects

No other project's compiled files are used for the parts below.

| Project | Commit | What | Our files | Licence |
|---|---|---|---|---|
| PengVIn | `d5df33ff` | Everything else | the whole tree | GPL-3.0-or-later |
| k7Ysh5A41/pengvin-windows | `520c028` | Base of the Windows files (sections and placeholders, write tracking by exceptions, buffers for AMD's limit), self-check, indirect draws by buffer, portable paths | `*_windows.rs` (changed heavily since), `windows.rs`, `check.rs`, `address_buffers.rs`, `settings.rs` | GPL-3.0-or-later |
| CLANCY | `abcfd73c` | Three places where the title uses what it has just given up | `freed_too_soon.rs` | GPL-3.0-or-later |
| Darner | `c87806e6` (test of denormals: `b62a449a`) | Card memory at the title's addresses (`rebar_pool.rs`); map pointer by way of VODKA | `vk/placed.rs`, `mem_windows.rs`, `vk/host.rs`, `pointer.rs`, `win32/src/thread.rs` | GPL-3.0-or-later |
| VODKA | `0f331e08` (note on cache writes: `34f5be75`) | Mouse in menus and map (`mouselook.rs`, `menumouse.rs`); use of mimalloc | `pointer.rs`, `hle/src/menu_pointer.rs`, `title_writes.rs` | GPL-3.0-or-later |
| Larp More Better | not stated | Ray tracing quality steps and Ultra repairs (`rtultra.rs`) | ray tracing quality setting, `rt_guards.rs` | GPL-3.0-or-later |
| larp (with its `kerosene`) | not stated | Trainer's way of holding traffic and crowd; flight clock and weather for comparisons | `script_hook.rs`, `route/flight.rs` | GPL-3.0 |
| larpcity, Whiplash | not stated | Idea of using mimalloc | `main.rs` | GPL-3.0 |
| KittenSX | driver patches as of 27 Dec 2026 | Compressed memory on RX 9000 cards, guards against lost command lists and damaged stored shaders, a frame queue that empties gently | the Windows driver, `vk/frame_pacer.rs` | MIT (Mesa changes), GPL-3.0-or-later |
| ReVISE (J5stln) | 0.2.2 to 0.2.5 (`acaaacb`) | Its changes to VISE after 1.2.0; free memory near the title for mods' own hooks; the title in the list of loaded modules, so that mods find it | `mods/vise`, `mods/plugin_memory.rs`, `mem_windows.rs` | GPL-3.0 |
| sc-haptics | not stated | How the 2026 Steam Controller's grips are written on Windows | `linux/src/input/steam_windows.rs` | GPL-3.0-or-later |
| Mesa | 26.3.1 to 26.3.3; merge request 47299 at `030fbf2e` | RADV and its unfinished WDDM2 part | the Windows driver | MIT |
| mimalloc | crate 0.1.52 | Memory allocator | `apps/pengvin` | MIT |
| MetroHash64 (J. Andrew Rogers) | not stated | Hash used in a driver test | `d3d12x/ready_code.rs` | see its author's project |
| AMD FidelityFX libraries | not stated | Fetched from AMD; frame generation shaders are patched on the player's PC | `setup/mfg.rs`, `setup/rr.rs` | AMD's own, in `deps/fsr4/license.md` |

## Left out or off on Windows

| What | Why |
|---|---|
| DLSS upscaler and DLSS frame generation, their settings | PengVIn runs them through Linux libraries |
| Neural rendering and its settings | Its component is built with Linux tools |
| DLSS, DLSSG, Nouveau and Mesa components to install | Built with Linux tools; the driver comes with WingVIn |
| Choice of Vulkan driver by name (`driver.vulkan`), Nouveau | Linux drivers |
| Window system and monitor choice | Wayland and X11; a Windows monitor choice is not written |
| MangoHud settings | A Linux program; the own performance overlay stays |
| Memory and swap limits | Linux control groups |
| DualSense haptics and controller speaker over Bluetooth | They need the USB cable |
| Community links, problem reports and their key, privacy page | PengVIn's own community and servers cannot help with this port |
| Experiments page | Uses Landlock, seccomp and Wayland |
| PengVIn's earlier builds page | WingVIn ships a finished package; the one version before can be gone back to |
| Application menu and Steam entries | Linux desktop entries |
| CPU priority service | A Linux scheduler |
| Thread priorities as on Linux | Measured worse on Windows |
| Keeping shader code resident, the plain pool | Stand on Linux calls; effect not measured |
| RDNA 4 with the included driver (works, but not measured) | Played on by one player; not measured |

Mods from PengVIn's catalog that are Linux builds do not run on Windows. A mod has to be built for Windows from source or be a `.dll`.
