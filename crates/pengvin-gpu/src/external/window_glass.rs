//! The look of real window glass.
use std::sync::{Arc, OnceLock};

use super::look::{self, Kept, Look, PLACED, Pass, groups, pass};
use super::raw::{Layer, own};
use super::rr::{self, Inputs, Refusal, Role, Traced};
use crate::d3d12x::{backend, sync};
use crate::vk::compute::Access;
use crate::vk::dlssg::{OwnImage, barrier};
use crate::vk::ffi::*;

pub(super) static LOOK: Look = Look::new("realistic window glass");

pub(super) fn wanted() -> bool {
    let glass = rr::glass();
    glass.on && glass.strength > 0.0
}

/// Changes the light `raw` just wrote.
pub(super) fn apply(cmd: VkCommandBuffer, global: u32, pass: u32, traced: Traced, guide: &Arc<OwnImage>) {
    LOOK.apply(|kept| glaze(cmd, kept, Inputs::read(global, pass, Role::Raw(Layer::Glass), Some(traced))?, guide));
}

fn eighth(size: [u32; 2]) -> [u32; 2] {
    size.map(|side| side.div_ceil(8))
}

macro_rules! shader {
    ($name:literal) => {
        include_bytes!(concat!(env!("OUT_DIR"), "/window_glass_", $name, ".raw.spv"))
    };
}

/// Real glass is not flat, and not clean.
fn glaze(cmd: VkCommandBuffer, kept: &mut Option<Kept>, input: Inputs, guide: &Arc<OwnImage>) -> Result<(), Refusal> {
    use Access::{Sampled, Smooth, Storage};
    let ctx = backend::get().ok_or("no Vulkan device")?.ctx;
    static PANES: Pass<4, PLACED> = OnceLock::new();
    static FROST: Pass<2, 2> = OnceLock::new();
    static GLAZING: Pass<5, PLACED> = OnceLock::new();
    static HAZE: Pass<2, 2> = OnceLock::new();
    static WINDOW: Pass<10, PLACED> = OnceLock::new();
    let panes = pass(&PANES, ctx, shader!("panes"), "window glass: reflections", [Storage, Sampled, Sampled, Storage])?;
    let frost = pass(&FROST, ctx, shader!("frost"), "window glass: small", [Sampled, Storage])?;
    let glazing = pass(&GLAZING, ctx, shader!("glazing"), "window glass: panes", [Sampled, Storage, Storage, Sampled, Sampled])?;
    let haze = pass(&HAZE, ctx, shader!("haze"), "window glass: haze", [Sampled, Storage])?;
    let window = pass(
        &WINDOW, ctx, shader!("window"), "window glass",
        [Smooth, Smooth, Smooth, Smooth, Smooth, Storage, Sampled, Sampled, Sampled, Sampled],
    )?;
    let size = input.size;
    let kept = look::images(kept, size, || {
        let small = |format| own(eighth(size), format, "window glass");
        Ok(vec![
            own(size, VK_FORMAT_R16G16B16A16_SFLOAT, "window glass reflections")?,
            small(VK_FORMAT_R16G16B16A16_SFLOAT)?,
            small(VK_FORMAT_R16G16B16A16_SFLOAT)?,
            small(VK_FORMAT_R16G16B16A16_SFLOAT)?,
            small(VK_FORMAT_R16G16B16A16_SFLOAT)?,
            small(VK_FORMAT_R32G32B32A32_SFLOAT)?,
        ])
    })?;
    let (frame, _) = input.frame(kept.camera.as_ref()).ok_or("its camera cannot be inverted")?;
    let held = kept.images.clone();
    let fresh: Vec<_> = held.iter().filter_map(|image| image.to_general()).collect();
    let [shown, small, across, spread, slow, arcs] = held.iter().map(|image| image.view).collect::<Vec<_>>()[..] else {
        return Err("no images".into());
    };
    let [rays, _, scene, distance, _, motion, ..] = frame.views();
    let glass = rr::glass();
    let push = frame.placed([glass.strength, glass.meters]);
    let output = input.output;
    barrier(ctx, cmd, &fresh);
    // SAFETY: `cmd` is recording, and `sync::hold` keeps the images until the card is done.
    unsafe {
        panes.dispatch(cmd, [output, guide.view, rays, shown], push, groups(size, 8));
        barrier(ctx, cmd, &[]);
        frost.dispatch(cmd, [shown, small], [push[30], push[31]], groups(size, 16));
        glazing.dispatch(cmd, [shown, slow, arcs, scene, motion], push, groups(size, 64));
        barrier(ctx, cmd, &[]);
        haze.dispatch(cmd, [small, across], [1, 0], groups(size, 64));
        barrier(ctx, cmd, &[]);
        haze.dispatch(cmd, [across, spread], [0, 1], groups(size, 64));
        barrier(ctx, cmd, &[]);
        window.dispatch(cmd, [shown, small, spread, slow, arcs, output, distance, scene, motion, rays], push, groups(size, 8));
    }
    barrier(ctx, cmd, &[]);
    sync::hold(cmd, (input.images, input.written, input.glare, held, guide.clone()));
    kept.camera = Some(input.camera);
    Ok(())
}
