"""Apply the LX Vulkan visual layer to the current DX12 engine and story menu."""

from pathlib import Path
import shutil
import sys

package = Path(__file__).resolve().parent
source = package.parents[2]


def portion(content, start, end):
    first = content.index(start)
    return content[first : content.index(end, first + len(start))]


def replace(content, old, new):
    if content.count(old) != 1:
        raise ValueError(f"Unexpected source near {old[:60]!r}")
    return content.replace(old, new, 1)


def edit(path, edits):
    content = path.read_text(encoding="utf-8-sig")
    for old, new in edits:
        content = replace(content, old, new)
    path.write_text(content, encoding="utf-8", newline="\n")


def update_menu(tree):
    shared = source / "mods/lx-menu/classic/lif/src"
    native = tree / "lif/src"
    vulkan = (shared / "menu.cpp").read_text(encoding="utf-8")
    menu = (native / "menu.cpp").read_text(encoding="utf-8-sig")
    bounds = ("enum HitKind", "void drawToasts()")
    edit(native / "menu.cpp", [
        (portion(menu, *bounds), portion(vulkan, *bounds)),
        ("#include <mutex>\n", "#include <mutex>\n#include <numeric>\n"),
        ('#include "gfx.hpp"\n', '#include "gfx.hpp"\n#include "pengvin_ui.hpp"\n'),
    ])
    base_gfx = (native / "gfx.hpp").read_text(encoding="utf-8-sig")
    vulkan_gfx = (shared / "gfx.hpp").read_text(encoding="utf-8")
    edit(native / "gfx.hpp", [
        (portion(base_gfx, "inline void round(", "// size: text height"),
         portion(vulkan_gfx, "// Paint only disjoint strips", "// size: text height")),
    ])
    shutil.copyfile(shared / "pengvin_ui.hpp", native / "pengvin_ui.hpp")


def copy_hud(tree):
    """Reuse the Vulkan raster code and choose DX12 metrics at the overlay boundary."""
    vk = source / "crates/pengvin-vk/src/hud"
    overlay = tree / "crates/larp-gpu/src/overlay"
    hud = overlay / "lx_hud"
    hud.mkdir(exist_ok=True)
    canvas = source / "crates/pengvin-canvas/src"
    for file in ("font.rs", "font.bin", "paint.rs"):
        shutil.copyfile(canvas / file, hud / file)
    shutil.copyfile(source / "crates/pengvin-gui/assets/fonts/inter/OFL.txt", hud / "OFL-Inter.txt")
    shutil.copyfile(vk / "theme.rs", hud / "theme.rs")
    shutil.copyfile(package / "Hud.rs", overlay / "lx_hud.rs")
    model = (vk / "model.rs").read_text(encoding="utf-8")
    bench = (source / "crates/pengvin-core/src/bench_stats.rs").read_text(encoding="utf-8")
    lows = portion(bench, "pub fn lows_from_sorted_intervals(", "/// The mirror of the 1% low")
    model = replace(model, "use pengvin_core::bench_stats::lows_from_sorted_intervals;", lows.rstrip())
    (hud / "model.rs").write_text(model, encoding="utf-8", newline="\n")

    layout = (vk / "layout.rs").read_text(encoding="utf-8")
    layout = portion(layout, "/// Memory reported by the host", "pub(crate) fn frame_number_row_bounds")
    layout = replace(layout, "pengvin_core::LX_AMD_VERSION.trim()", "super::super::perf::version()")
    layout = replace(layout, "pub framegen: Option<(FrameGen, u64)>,",
                     "pub framegen: Option<(&'static str, u64)>,")
    layout = replace(layout, "pub cpu: Option<Cpu>,", "pub cpu_process_percent: Option<f32>,")
    native = portion(layout, "/// The name a thread was given", "fn bar_start")
    layout = layout.replace(native, "")
    native = portion(layout, "        let generation = match (stats.framegen", '        amount(&mut c, &mut y, "Frame gen active"')
    layout = layout.replace(native, '        let generation = stats.framegen.map_or("-", |(state, _)| state);\n')
    native = portion(layout, "        if let Some(cpu) = &stats.cpu {", '        } else {\n            amount(&mut c, &mut y, "Process and threads"')
    layout = layout.replace(native, """        if let Some(percent) = stats.cpu_process_percent {
            amount(&mut c, &mut y, "Process", &short(percent), " %", TEXT);
""")
    native = portion(layout, '                c.text(ix, y + px(13.0), Font::Label, "Tracked allocations"', "            }\n            if stats.evicted")
    layout = layout.replace(native, """                if stats.vram_parts.iter().any(|&bytes| bytes != 0) {
""" + "".join("    " + line if line.strip() else line for line in native.splitlines(keepends=True)) + "                }\n")
    (hud / "layout.rs").write_text(
        """//! Layout shared with the Vulkan F3 panel.
use super::super::perf::Level;
use super::font::{Atlas, Font};
use super::model::Times;
use super::paint::{Align, Canvas, Colour};
use super::theme::{ACCENT, DISABLED, LINE, MUTED, OK, PAGE, TEXT, WARN, WELL};

const SLICES: usize = 5;

""" + layout, encoding="utf-8", newline="\n",
    )


def update_engine(tree):
    copy_hud(tree)
    if tree.name.endswith("-geforce"):
        edit(tree / "crates/larp-gpu/src/host.rs", [
            ("pub(crate) fn product_name() -> &'static str {\n    if host().is_some_and(|host| host.adapter_vendor() == Some(0x10de)) {",
             'pub(crate) fn product_name() -> &\'static str {\n    if std::env::var_os("LX_VERSION").is_some() {\n        return "LX AMD";\n    }\n    if host().is_some_and(|host| host.adapter_vendor() == Some(0x10de)) {'),
        ])
        edit(tree / "crates/larp-hle/src/modules/lifecycle.rs", [
            ('/// See [`CreateWindowExW`].',
             '/// Brand the title\'s main decorated window when started by the LX launcher.\nfn lx_caption(parent: HWND, style: u32, width: i32, height: i32) -> bool {\n    parent.is_null() && style & wm::WS_CAPTION == wm::WS_CAPTION && width >= 640 && height >= 360\n        && std::env::var_os("LX_VERSION").is_some()\n}\n\n/// See [`CreateWindowExW`].'),
            ('        wm::CreateWindowExW(\n            ex_style, class, name, style, x, y, width, height, parent, menu, instance, param,\n        )',
             '        let caption = if lx_caption(parent, style, width, height) { w!("LX AMD") } else { name };\n        wm::CreateWindowExW(\n            ex_style, class, caption, style, x, y, width, height, parent, menu, instance, param,\n        )'),
            ('        wm::CreateWindowExA(\n            ex_style, class, name, style, x, y, width, height, parent, menu, instance, param,\n        )',
             '        let caption = if lx_caption(parent, style, width, height) { windows_sys::core::s!("LX AMD") } else { name };\n        wm::CreateWindowExA(\n            ex_style, class, caption, style, x, y, width, height, parent, menu, instance, param,\n        )'),
        ])
    edit(tree / "crates/larp-gpu/src/pipeline/make.rs", [
        (
            "    pending.is_some_and(|p| if disk { queue_measured_play_disk(&p) } else { queue_compute_lookahead(&p, true) })",
            """    let Some(pending) = pending else { return false };
    if disk {
        queue_measured_play_disk(&pending)
    } else {
        // A speculative PSO can force paging even when Windows has commit
        // available. Keep physical headroom for assets and on-demand work.
        avail_memory_headroom().is_some_and(|(commit, physical)| commit >= 3 << 30 && physical >= 1536 << 20)
            && queue_compute_lookahead(&pending, true)
    }""",
        ),
    ])
    edit(tree / "crates/larp-hle/src/settings/look.rs", [
        ("(0x25, 0x25, 0x25)", "(0x28, 0x0e, 0x15)"),
        ("(0x11, 0x11, 0x11);\nconst PLUM_TR", "(0x0d, 0x0c, 0x0e);\nconst PLUM_TR"),
        ("(0x32, 0x32, 0x32)", "(0x54, 0x16, 0x25)"),
        ("(0x17, 0x17, 0x17)", "(0x19, 0x17, 0x1a)"),
    ])
    parent = tree / "crates/larp-gpu/src/overlay.rs"
    edit(parent, [
        ("mod font;\n", "mod font;\nmod lx_hud;\n"),
        ("pub fn hide() {", """pub(crate) fn show_corner_painted(painter: Painter) {
    put_content(Place::Corner, Content::Painted(painter));
}

pub fn hide() {"""),
        ("Some((number, squeeze(picture, squeeze_by.0, squeeze_by.1), 0))", """let inset = if place == Place::Corner { (24.0 * output.1 as f32 / 1080.0 * lx_hud::scale()).round() as u32 } else { 0 };
            let (fx, fy) = squeeze_by;
            let scale = if place == Place::Corner {
                lx_hud::scale().min(output.0 as f32 / (width + inset) as f32)
                    .min(output.1 as f32 / (height + inset) as f32)
            } else { 1.0 };
            Some((number, squeeze(picture, fx * scale, fy * scale), inset))"""),
        ("((w as f32 * fx).round() as usize).clamp(1, w.max(1))",
         "((w as f32 * fx).round() as usize).max(1)"),
        ("((h as f32 * fy).round() as usize).clamp(1, h.max(1))",
         "((h as f32 * fy).round() as usize).max(1)"),
        ("    use super::{Look, PLACES", "    use super::{lx_hud, Look, PLACES"),
        ("        let sq = squeeze_of(width, height);", "        lx_hud::output(width, height);\n        let sq = squeeze_of(width, height);"),
        ("            Place::Corner => (inset, inset),", "            Place::Corner => corner(width, height, f.Width, f.Height, inset),"),
        ("            Place::Corner => (d.inset, d.inset),", "            Place::Corner => corner(width, height, f.Width, f.Height, d.inset),"),
        ("    /// The painted picture in", """    fn corner(width: u32, height: u32, panel_w: u32, panel_h: u32, inset: u32) -> (u32, u32) {
        static PLACEMENT: std::sync::OnceLock<(u8, bool)> = std::sync::OnceLock::new();
        let (side, bottom) = *PLACEMENT.get_or_init(|| {
            let value = std::env::var("LARP_PANEL_CORNER").unwrap_or_default();
            let side = if value.ends_with("-right") { 2 } else if value.ends_with("-middle") { 1 } else { 0 };
            (side, value.starts_with("bottom-"))
        });
        let available = width - panel_w;
        let x = match side {
            1 => available / 2,
            2 => available - inset,
            _ => inset,
        };
        let y = if bottom { height - panel_h - inset } else { inset };
        (x, y)
    }

    /// The painted picture in"""),
    ])
    perf = tree / "crates/larp-gpu/src/overlay/perf.rs"
    edit(perf, [
        ("use super::{Band", "use super::lx_hud;\nuse super::{Band"),
        ("enum Level {", "pub(super) enum Level {"),
        ("static NATIVE_FRAMES:", "static DIAGNOSTICS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);\nstatic NATIVE_FRAMES:"),
        ("pub fn toggle() {\n    switch(Level::Full);", "pub fn toggle() {\n    DIAGNOSTICS.store(true, Ordering::Release);\n    switch(Level::Full);"),
        ("pub fn toggle_small() {\n    switch", "pub fn toggle_small() {\n    DIAGNOSTICS.store(false, Ordering::Release);\n    switch"),
        ("pub fn cycle() {\n    change_level", "pub fn cycle() {\n    DIAGNOSTICS.store(false, Ordering::Release);\n    change_level"),
        ("struct Sampler {\n    last: Instant,", "struct Sampler {\n    last: Instant,\n    started: Instant,\n    lx_frames: lx_hud::Frames,"),
        ("        last: now,\n        history:", "        last: now,\n        started: now,\n        lx_frames: lx_hud::Frames::default(),\n        history:"),
        ("    state.frames = sample.native;", """    let age = now.saturating_duration_since(state.started).as_nanos().min(u64::MAX as u128) as u64;
    let shown = (sample.output[1] != 0).then(|| sample.output[0].saturating_add(sample.output[1]));
    state.lx_frames.frame(age, shown, None);
    state.frames = sample.native;"""),
        ("""    let panel = if level == Level::Mini { state.small(rates) } else { state.panel(rates, level) };
    super::show_in_corner(panel);""", """    if DIAGNOSTICS.load(Ordering::Acquire) || crate::pipeline::holding_input() {
        let panel = if level == Level::Mini { state.small(rates) } else { state.panel(rates, level) };
        super::show_in_corner(panel);
    } else {
        let stats = state.lx_stats(level, rates.as_ref().is_some_and(|rates| rates.with_fg.is_some()), sample);
        super::show_corner_painted(lx_hud::painter(level, &mut state.lx_frames, stats, sample.native));
    }"""),
        ("fn build() -> &'static str {", """pub(super) fn version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(lx_version)
}

fn build() -> &'static str {"""),
        ("impl Sampler {\n    fn panel", """impl Sampler {
    fn lx_stats(&self, level: Level, generating: bool, sample: Sample) -> lx_hud::Stats {
        let mut stats = lx_hud::Stats::default();
        if level < Level::Frame { return stats; }
        let host = crate::host::host();
        let reading = super::sensors::latest().unwrap_or_default();
        stats.card_busy_percent = reading.gpu.map(|value| value.round() as u32);
        stats.card_mhz = reading.gpu_mhz.map(|value| value.round() as u32);
        stats.cpu_process_percent = reading.cpu_game;
        stats.adapter = host.and_then(|host| host.adapter_info()).map_or(String::new(), |(name, _)| name);
        if level < Level::Full { return stats; }
        let upscaler = if crate::dlss::on() { "DLSS" } else if crate::xefg::takes_over() { "XeSS" }
            else if larp_core::TITLE_SCENE_NATIVE.load(Ordering::Relaxed) { "Off" } else { "Title" };
        stats.upscaler_configured = upscaler;
        stats.upscaler = Some(lx_hud::Upscaler { name: upscaler.into(), ..Default::default() });
        stats.hdr = std::env::var("LARP_HDR").is_ok_and(|value| value == "1");
        stats.ram_used = crate::host::private_resident();
        if let Some(groups) = host.and_then(|host| host.video_memory_groups()) {
            stats.vram_used = groups[0][1];
            stats.vram_total = groups[0][0];
        }
        stats.framegen_configured = crate::dlssfg::requested() || crate::xefg::takes_over();
        if stats.framegen_configured || generating {
            let state = if generating { "Generating" } else { "Idle" };
            stats.framegen = Some((state, sample.output[1]));
        }
        stats
    }

    fn panel"""),
    ])


if __name__ == "__main__":
    action, *paths = sys.argv[1:]
    for target in paths:
        {"engine": update_engine, "menu": update_menu}[action](Path(target))
