# Read-only LX recommendation

Run `lx_dxr recommend` to print a starting point and the source of each recommendation. The command uses read-only DXGI and Windows display queries. It has no apply mode and leaves the title, settings and launchers to the player.

The adapter line identifies an `LX_DXR_ADAPTER` match or the high-performance DXGI candidate. Family labels require a matching PCI vendor and reported model. The memory figure is dedicated VRAM. A launcher that DXGI cannot verify produces no recommendation. The DXGI result describes a candidate; the renderer can still choose a different adapter after its feature checks.

- The launcher starting point uses the [LX quickstart table](setup-and-quickstart.md#step-4--choose-series-scmd-or-series-xcmd-by-vram) for recognized GeForce RTX and Radeon RX families with 6–12 or 16–32 GiB.
- The stream-budget reference uses LX's sized default in `crates/larp-gpu/src/pager.rs`. The live title budget can take precedence, and launch overrides are resolved when the title starts.
- On a primary desktop at 1920×1080 or 2560×1440, the Series X suggestion can include a matching optional output size. This uses the existing [Series X resolution option](faq.md#2-is-ray-tracing-on-by-default-what-resolution-does-series-s-vs-series-x-run-at). The primary mode is a desktop signal, so use it only when that is the display you intend to play on.

In F10, select **PC recommendation** on **Picture** in the classic panel or **Display → Menu** in the new look, then press Confirm. The first request reads the same desktop facts as the CLI and caches the calculated report for the process. Later visits show the same estimates and sources inline. The row leaves console, streaming and output settings to the player. The display result refers to the primary desktop mode, and the DXGI candidate remains advisory.
