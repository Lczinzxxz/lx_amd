//! The title settles its traced light over the last frames of a place. What something moving has just uncovered has none,
//! and shows the light of a few rays: dark blots on the ground around a car in the shade. Such a place takes light from
//! the surface around it, less with every frame the title knows it. The title goes on from that light.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use pengvin_probe::Mutex;

use super::rr::{Refusal, bound};
use super::{constants, fresh_image, words};
use crate::d3d12x::{backend, sync};
use crate::vk::NativeImage;
use crate::vk::compute::Storage;
use crate::vk::ffi::*;

const GROUP: u32 = 8;
const WORDS: usize = 12;
const DXGI_R11G11B10_FLOAT: u32 = 26;
const SPV: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/uncovered.raw.spv"));

type Pass = Storage<5, 0, WORDS, 3>;

static ON: AtomicBool = AtomicBool::new(false);

/// Whether what something moving has just uncovered takes its traced light from around it, instead of showing the noise of
/// a few rays.
pub fn set(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

pub(super) fn wanted() -> bool {
    ON.load(Ordering::Relaxed)
}

fn image(size: [u32; 2]) -> Option<Arc<NativeImage>> {
    static SPREAD: Mutex<Option<Arc<NativeImage>>> = Mutex::new(None);
    let mut spread = SPREAD.lock().unwrap_or_else(|e| e.into_inner());
    if spread.as_ref().is_none_or(|image| [image.desc.width, image.desc.height] != size) {
        *spread = Some(fresh_image(size[0], size[1], DXGI_R11G11B10_FLOAT, "the light around what was just uncovered")?);
    }
    spread.clone()
}

fn sampled(table: u32, slot: u64, formats: &[u32], size: [u32; 2], what: &str) -> Result<Arc<NativeImage>, Refusal> {
    let image = bound(table, slot).ok_or_else(|| format!("its {what} is not bound"))?;
    let d = &image.desc;
    if !formats.contains(&d.dxgi_format)
        || [d.width, d.height] != size
        || d.samples > 1
        || image.default_view == 0
        || image.effective_usage & VK_IMAGE_USAGE_SAMPLED_BIT == 0
    {
        return Err(format!("its {what} is {}x{} in format {}, not {}x{} in one of {formats:?}", d.width, d.height, d.dxgi_format, size[0], size[1]).into());
    }
    Ok(image)
}

fn smooth(cmd: VkCommandBuffer, global: u32, table: u32) -> Result<bool, Refusal> {
    let ctx = backend::get().ok_or("no Vulkan device")?.ctx;
    let view = constants(table, 0).and_then(words::<19>).ok_or("its projection is not bound")?.map(f32::from_bits);
    let [packed] = constants(table, 28).and_then(|at| words(at + 0x2c)).ok_or("its settings are not bound")?;
    // It writes its light elsewhere before there is a world to light.
    if packed == 0 {
        return Ok(false);
    }
    let size = [view[17] as u32, view[18] as u32];
    let whole = view[17].fract() == 0.0 && view[18].fract() == 0.0;
    // The distance is scale / (shift + 1 - depth). Its sign is the same for every depth from 0 to 1, and has to be positive.
    let [scale, shift] = [view[2], view[3]];
    let ahead = scale * shift > 0.0 && scale * (shift + 1.0) >= 0.0;
    if !view.iter().all(|v| v.is_finite()) || !ahead || !whole || size.iter().any(|side| !(1..=16384).contains(side)) {
        return Err(format!("its projection is not one of a {}x{} view: depth scale {scale}, shift {shift}", view[17], view[18]).into());
    }
    let light = sampled(table, 23, &[42], size, "light")?;
    let frames = sampled(table, 17, &[62], size, "count of frames")?;
    let depth = sampled(global, 86, &[20], size, "scene depth")?;
    let surface = sampled(table, 2, super::raw::SURFACE, size, "surface")?;
    let spread = image(size).ok_or("no image for the light around")?;
    let written = |image: &NativeImage| image.typed_storage_view().map_err(|why| format!("its light cannot be written: {why}"));
    let views = [frames.default_view, depth.depth_view.unwrap_or(depth.default_view), surface.default_view, written(&spread)?, written(&light)?];
    static PASS: OnceLock<Result<Pass, String>> = OnceLock::new();
    let pass = PASS.get_or_init(|| Pass::new(ctx, SPV, "uncovered light").map_err(|why| why.to_string())).as_ref().map_err(Clone::clone)?;
    let groups = [size[0].div_ceil(GROUP), size[1].div_ceil(GROUP), 1];
    let geometry = [4, 5, 6, 2, 7, 8, 9, 3, 10, 11, 12].map(|at| view[at].to_bits());
    for last in [0, 1] {
        let mut push = [last; WORDS];
        push[..geometry.len()].copy_from_slice(&geometry);
        sync::memory_barrier(cmd);
        unsafe { pass.dispatch(cmd, views, [], push, groups) };
    }
    sync::memory_barrier(cmd);
    sync::hold(cmd, (light, frames, depth, surface, spread));
    Ok(true)
}

/// Whether the light the title has just settled was smoothed.
pub(super) fn record(cmd: VkCommandBuffer, global: u32, table: u32) -> bool {
    smooth(cmd, global, table).unwrap_or_else(|why| {
        static REFUSED: std::sync::Once = std::sync::Once::new();
        REFUSED.call_once(|| tracing::warn!(%why, "uncovered light: left as it is"));
        false
    })
}
