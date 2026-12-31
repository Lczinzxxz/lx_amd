use super::*;
use std::sync::Arc;

/// A lens (a weapon's scope, binoculars) the title draws flat over its finished scene. Frame generation reads the scene
/// without it, and it is drawn again over each frame shown, at that frame's own time.
pub trait Lens: Send + Sync {
    /// The title's scene before the lens; `None` when the lens cannot be drawn over frames of this size, and the title's
    /// own picture, lens and all, is to be used.
    fn scene(&self, size: [u32; 2]) -> Option<&NativeImage>;

    /// `source` (in GENERAL) seen through the lens, at `t` between the last title frame (0) and this one (1); the view's
    /// image is in GENERAL, and is written again by the next call.
    fn over(&self, cmd: VkCommandBuffer, source: VkImage, size: [u32; 2], t: f32) -> Option<VkImageView>;
}

/// The lens over a presented scene image, by title frame, as [`super::floating::Generated`] keeps the HUD's.
#[derive(Default)]
pub(crate) struct Presented([Option<(u64, Arc<dyn Lens>)>; 6]);

pub fn publish(scene: &NativeImage, frame: u64, lens: Option<Arc<dyn Lens>>) {
    if lens.is_none() && scene.lens.get().is_none() {
        return;
    }
    let mut shown = scene.lens.get_or_init(Default::default).lock().unwrap();
    let slot = frame as usize % shown.0.len();
    shown.0[slot] = lens.map(|lens| (frame, lens));
}

pub(crate) fn of(scene: &NativeImage, frame: u64) -> Option<Arc<dyn Lens>> {
    let shown = scene.lens.get()?.lock().unwrap();
    let (tag, lens) = shown.0[frame as usize % shown.0.len()].as_ref()?;
    (*tag == frame).then(|| lens.clone())
}
