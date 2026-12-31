//! The look of real clear coat on car paint.
use std::sync::OnceLock;

use super::look::{self, Kept, Look, PLACED, Pass, groups, pass};
use super::raw::{Layer, own};
use super::rr::{self, Inputs, Refusal, Role, Traced};
use crate::d3d12x::{backend, sync};
use crate::vk::compute::Access;
use crate::vk::dlssg::barrier;
use crate::vk::ffi::*;

pub(super) static LOOK: Look = Look::new("realistic car paint");

pub(super) fn wanted() -> bool {
    let paint = rr::paint();
    paint.on && paint.strength > 0.0
}

/// Changes the light `raw` just wrote.
pub(super) fn apply(cmd: VkCommandBuffer, global: u32, pass: u32, traced: Traced) {
    LOOK.apply(|kept| coat(cmd, kept, Inputs::read(global, pass, Role::Raw(Layer::Opaque), Some(traced))?));
}

/// The clear coat of paint is bumpy and scatters a little.
fn coat(cmd: VkCommandBuffer, kept: &mut Option<Kept>, input: Inputs) -> Result<(), Refusal> {
    use Access::{Sampled, Smooth, Storage};
    let ctx = backend::get().ok_or("no Vulkan device")?.ctx;
    static BARE: Pass<3, PLACED> = OnceLock::new();
    static PAINT: Pass<7, PLACED> = OnceLock::new();
    let bare = pass(&BARE, ctx, include_bytes!(concat!(env!("OUT_DIR"), "/car_paint_bare.raw.spv")), "car paint: reflections", [Storage, Sampled, Storage])?;
    let paint = pass(
        &PAINT, ctx, include_bytes!(concat!(env!("OUT_DIR"), "/car_paint_paint.raw.spv")), "car paint",
        [Smooth, Sampled, Sampled, Sampled, Sampled, Sampled, Storage],
    )?;
    let size = input.size;
    let kept = look::images(kept, size, || Ok(vec![own(size, VK_FORMAT_R16G16B16A16_SFLOAT, "car paint reflections")?]))?;
    let (frame, _) = input.frame(kept.camera.as_ref()).ok_or("its camera cannot be inverted")?;
    let shown = kept.images[0].clone();
    let [rays, _, depth, motion, normal, distance, _, surface] = frame.views();
    let push = frame.placed([rr::paint().strength, 0.0]);
    barrier(ctx, cmd, shown.to_general().as_slice());
    // SAFETY: `cmd` is recording, and `sync::hold` keeps the images until the card is done.
    unsafe {
        bare.dispatch(cmd, [input.output, depth, shown.view], push, groups(size, 8));
        barrier(ctx, cmd, &[]);
        paint.dispatch(cmd, [shown.view, surface, normal, distance, rays, motion, input.output], push, groups(size, 8));
    }
    barrier(ctx, cmd, &[]);
    sync::hold(cmd, (input.images, input.written, input.glare, shown));
    kept.camera = Some(input.camera);
    Ok(())
}
