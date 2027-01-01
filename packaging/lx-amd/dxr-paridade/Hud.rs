//! DirectX 12 adapter for the LX Vulkan performance display.
mod font;
mod layout;
mod model;
mod paint;
mod theme;

pub(super) use layout::{Stats, Upscaler};
pub(super) use model::Frames;
use super::{Painter, perf::Level};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

static OUTPUT: AtomicU64 = AtomicU64::new(0);

pub(super) fn output(width: u32, height: u32) {
    OUTPUT.store((u64::from(width) << 32) | u64::from(height), Ordering::Relaxed);
}

fn current_output() -> (u32, u32) {
    let size = OUTPUT.load(Ordering::Relaxed);
    if size == 0 { (1920, 1080) } else { ((size >> 32) as u32, size as u32) }
}

fn setting(key: &str, min: f32, max: f32, default: f32) -> f32 {
    std::env::var(key).ok().and_then(|value| value.parse::<f32>().ok())
        .filter(|value| value.is_finite()).map_or(default, |value| value.clamp(min, max))
}

pub(super) fn scale() -> f32 {
    static SCALE: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *SCALE.get_or_init(|| setting("LARP_PANEL_SCALE", 0.5, 2.0, 1.0))
}

pub(super) fn painter(level: Level, frames: &mut Frames, mut stats: Stats, frame: u64) -> Painter {
    use layout::{frame_number, lay_out};
    let output = current_output();
    if stats.output.0 == 0 { stats.output = output; }
    let atlas = font::atlas_for_rows(output.1);
    let times = frames.times();
    let mut layout = lay_out(level, atlas, &times, &stats);
    if let Some(graph) = layout.graph {
        graph.draw(&mut layout.canvas, &frames.columns(graph.columns()), &times, layout.scale);
    }
    if let Some(at) = layout.frame_at {
        frame_number(&mut layout.canvas, at, layout.tracking_64, frame);
    }
    let opacity = setting("LARP_PANEL_ALPHA", 0.0, 1.0, if level == Level::Ultra { 0.9 } else { 1.0 });
    let background = setting("LARP_PANEL_BACKGROUND", 0.0, 1.0, 1.0);
    let canvas = layout.canvas;
    let pixels = canvas.pixels.iter().enumerate().map(|(at, &[r, g, b])| {
        let alpha = layout.alpha.as_ref().map_or(1.0, |alpha| f32::from(alpha[at]) / 255.0);
        let surface = canvas.surface.as_ref().map_or(0.0, |surface| f32::from(surface[at]) / 255.0);
        [r, g, b, (255.0 * opacity * alpha * (1.0 - surface * (1.0 - background))).round() as u8]
    }).collect::<Vec<_>>();
    let (width, height) = (canvas.width as u32, canvas.height as u32);
    Arc::new(move |_, _| Some((width, height, pixels.clone())))
}
