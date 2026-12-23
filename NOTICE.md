# Credits and notices

LX AMD is free software under the GNU General Public License, version 3 or later.

- **Clancy 2.0.0** (ka1qux and contributors, https://github.com/ka1qux/clancy-larp/releases/tag/v2.0.0, GPL-3.0-or-later, 3e0c16d). Adapted the shadow atlas and matching replacement shaders, unordered-access barriers, Radeon budget sampling, safe texture allocation retry, XeSS frame generation resume and XeSS Super Resolution size/exposure handling, and AMD's Anti-Lag 2 integration.

- **Vodka 0.9.1** (skuza and contributors, https://git.vodka.build/skuza/vodka/releases/tag/v0.9.1, GPL-3.0-or-later): keep SDL at its normal polling rate with a connected pad, drain DirectStorage wait samples before applying the log filter, and publish atlas tile entries in four Wave32 shaders without racing a groupshared store (6c92d6c, 3336f7c, 2d97892).

- **Mothercore 0.4.0-rc7a** (motherforge and contributors, https://github.com/motherforge/mothercore/commit/2ed3694e46, GPL-3.0-or-later): order GPU readback copies with the enhanced barrier and drain the last callback of a serialized port before its worker ends.

- **Mothercore 0.3.6** (motherforge and contributors, https://github.com/motherforge/mothercore, GPL-3.0): release the GPU submission lock before waiting for space in the in-flight queue (f8e8b55c0e7d).

- **Clancy 1.9.9** (ka1qux and contributors, https://github.com/ka1qux/clancy-larp, GPL-3.0-or-later): streaming-pressure recovery for a full pool with available VRAM (6697b7ddc9af), cinematic bars and premultiplied HDR interface colors (7454a4a3042a), the distant-window ordering (af36e1977fcf) and opt-in device-removal diagnostics (ffbf0bb2cd62).

  - Adapted 1.9.9 photo row pitch (a963782), idle staging slot return (38f205f), host commit pressure (cbc35cb), script frame recovery (14749f4), dispatch bounds (84cb91f), temporal history (e942f82), native reset frames and DLSS HDR metadata (5538533, b8fab1e), driver cache warm-up and RT resource retirement (36fe69f), RTX 50 render targets (970adcc), and GPU failure diagnostics (b3c2885, 67f6798).

- **Clancy 1.9.8** (ka1qux and contributors, https://github.com/ka1qux/clancy-larp, tag v1.9.8, GPL-3.0-or-later): card identification, GPU stall and memory diagnostics, GPU resource lifetime, ray tracing output cleanup, script fault recovery and next-start graphics settings.
  - **LinkoArts-build** by linkoovosh (https://github.com/linkoovosh/LinkoArts-build, GPL-3.0, 2fd4e88 and 1af84a4): guarded script and entity recovery. Commits aaa1a95 and 03a5b27 identified the shadow and upscaler changes that require a restart.
  - **Vodka** by skuza (https://github.com/skuza-oss/vodka, GPL-3.0-or-later, ad61e45): reserve 8 MiB for pipeline worker stacks on Windows.
  - **LumeGX-RDNA1** by gabztoo (https://github.com/gabztoo/LumeGX-RDNA1, GPL-3.0, 5a31cc3): report device removal on a copy-back failure.
- **Vodka RDNA 1.4.2-pre.3** (VGLALALA and contributors, https://github.com/VGLALALA/vodka-rdna, tag v1.4.2-pre.3, GPL-3.0-or-later): ray tracing hold across real loads and avoiding duplicate speculative pipeline work.

- **The trainer** (`larp_hle::trainer`, F10 > Trainer), ported from Darner (06c8e662): **worldsmith by worldsmithh** and the worldsmith contributors, WorldSmithTrainerVI, `git.gtahub.st/WorldSmith/WorldSmithTrainerVI` (GPL-3.0-or-later): its options, the script functions each one calls with their arguments, flags and values, and the script-function hashes it names (each matched against build 1.0.2.1 here). Its attribution notice, kept as its section 7(b) additional term asks:
  > worldsmith (this menu, its features, its loader, its installer scripts, and the addresses, signatures and methods worked out for it) is by **worldsmithh and the worldsmith contributors** (<https://git.gtahub.st/WorldSmith/WorldSmithTrainerVI>). Banner, logo and menu theme art by **Cavs**. Licence: GPL-3.0-or-later. Code and facts it takes from other projects keep their own credits and licences, named in the code and in the README.
  >
  > Additional term (GPL-3.0 section 7(b): preservation of author attributions): every copy, fork, port, translation, adaptation or other work that takes code, addresses, signatures, methods or texts from this source must keep this notice and must visibly credit **"worldsmith by worldsmithh"** (and **Cavs** where the art is used) in its documentation and in its about / credits text, including any in-game credits screen.

  No art of it is used. The script-function hashes it lists come, by its own data file, from the VISE project's published natives list for build 1.0.2.1.
- **Xbox impulse triggers** (`larp_hle::impulse`): ImpulseTriggersVI by okone1995, `github.com/okone1995/ImpulseTriggersVI`, commit `5256d9d` (GPL-3.0); its call context layout is adapted there from gta6master (MIT, Copyright (c) 2026 gta6master contributors).

- **Clancy 1.10.0** (ka1qux and contributors, GPL-3.0-or-later). Local saves retry transient Windows file errors. Texture uploads recover their queue budget when a read fails. https://github.com/ka1qux/clancy-larp
- **Mothercore** (motherforge and contributors, GPL-3.0-or-later). Texture creation can retry when its allocator is still starting. https://github.com/motherforge/mothercore
- **Jaxe** (eikkapine and contributors). Rejected buffer views are cleared and texture readbacks respect writes recorded earlier in the active command list. https://github.com/eikkapine/jaxe
- **Vodka RDNA** (VGLALALA and contributors, GPL-3.0-or-later). A removed device cannot retire GPU work through the relay fence. https://github.com/VGLALALA/vodka-rdna

- **Clancy 1.11.0** (ka1qux and contributors, GPL-3.0-or-later). Validate the selected mip and sample counts before an MSAA resolve (9346b152), bound wide in-scattering dispatches (7ad9b8b7), and guard committed ray query hit reads in 13 replacement shaders (91ce41e6). https://github.com/ka1qux/clancy-larp
- **Mothercore 0.3.6.1** (motherforge and contributors, GPL-3.0-or-later). Changing the DualSense haptics option does not invalidate the warm pipeline manifest (00208eb6). https://github.com/motherforge/mothercore

- Vodka RDNA (VGLALALA and contributors, GPL-3.0-or-later). Optional smaller shared slabs for prebuilt ray tracing structures (09c65b1a0). https://github.com/VGLALALA/vodka-rdna
- **Clancy 1.11.0** (ka1qux and contributors, GPL-3.0-or-later). The optional streamed geometry chunk size follows Clancy's small chunks while preserving the LX defaults. https://github.com/ka1qux/clancy-larp/commit/0e62956379a78cfc47cf88a688ce79b297a260bb
- **Clancy 1.11.0** (ka1qux and contributors, GPL-3.0-or-later). Optional alias-pool packing trials with stricter sharing requirements (796324228). https://github.com/ka1qux/clancy-larp/commit/796324228d577c86b77926e0127f92ecea63bed2

LX DXR experimental gameplay preparation reuses Larp pipeline blob handling. The
smallest-fitting gap in the chosen placed-buffer heap follows the best-fit policy
used for streamed textures in Clancy 1.11 (d7ae279e47974b6158964663a34b2eed20fc41d7).

- **Vodka RDNA** (VGLALALA and contributors, GPL-3.0-or-later). The indexed shader and pipeline cache uses the cache-v06 store from v1.5.0-pre.2. LX groups existing files during explicit preparation and keeps the original cache available for older versions. https://github.com/VGLALALA/vodka-rdna/pull/217


- **Vodka RDNA** (VGLALALA and contributors, GPL-3.0-or-later). Split placed alias-pool heaps while preserving LX overlap rules. Separate pipeline, submission, and fence waits in optional hitch logging. https://github.com/VGLALALA/vodka-rdna/pull/441 and https://github.com/VGLALALA/vodka-rdna/pull/462
- **Clancy 1.11.0** (ka1qux and contributors, GPL-3.0-or-later). Release reloadable DXIL in slices after the startup pipeline queue drains. Use the configured video-memory budget when sizing placed heaps. https://github.com/ka1qux/clancy-larp/releases/tag/v1.11.0
- **LarpCity 1.4-rc.3** (larpcity and contributors, GPL-3.0-or-later). Skip speculative mip work under critical Windows commit pressure. https://git.larpcity.xyz/larpcity/larp/releases/tag/v1.4-rc.3
- **Darner** (TrustNo1 and contributors, GPL-3.0-or-later). Round the DLSS jitter phase count up while keeping the existing FSR and XeSS queries. https://git.gtahub.st/TrustNo1/Darner/releases/tag/v2026.12.20.01

- **Darner** (TrustNo1 and contributors, GPL-3.0-or-later). DXIL loop-invariant value motion and optimizer fixture, adapted for LX from commit `bfa3412`. https://git.gtahub.st/TrustNo1/Darner/releases/tag/v2026.12.22.01

- **Mothercore 0.4.0 RC7** (motherforge and contributors, GPL-3.0-or-later). Release retired staging copies when command lists return to the pool (9b385c7cf5). https://github.com/motherforge/mothercore/commit/9b385c7cf5

- **Darner** (TrustNo1, davetheshrew and contributors, GPL-3.0-or-later). Inspired the separate performance panel worker. LX retains its panel layout and counts frames at presentation (v2026.12.22.01). https://git.gtahub.st/TrustNo1/Darner/releases/tag/v2026.12.22.01

- **Darner** (TrustNo1 and contributors, GPL-3.0-or-later). Adapted the water reflection history resolve that supports both full and half resolution. Original work: Nerr (f73e22b), aqu1nex (Vodka #533), and PoolBoyVI (Vodka #1285). https://git.gtahub.st/TrustNo1/Darner/releases/tag/v2026.12.22.01

- **Leila 2.2.0** (tshado and contributors, GPL-3.0-or-later). Quiet-time driver-cache trimming adapted to the existing Radeon worker and host memory pressure. https://github.com/tshadofr/Leila/releases/tag/v2.2.0

- **Vodka 0.9.0** (skuza, Nik1313132 and contributors, GPL-3.0-or-later). Require an owned queue handle before returning a borrowed task port (8f6d27d, #5061). https://git.vodka.build/skuza/vodka/commit/8f6d27d95d472b1ef0fe767721c3f3b08842399e

### LX 2.0.3.43 compatibility changes

- Water binning HLSL adapted from Leila v2.2.0 (tshadofr), GPL-3.0-or-later, commit
  8c58ecf9ff15c9615b618f4cffc4d0be7b1da4df. Upstream:
  https://github.com/tshadofr/Leila/releases/tag/v2.2.0
- Descriptor pass completion recheck and NVIDIA DXCache inventory adapted from Vodka v0.9.0
  (skuza and contributors), GPL-3.0-or-later, commits 7e9185a and b968b0a:
  https://git.vodka.build/skuza/vodka
