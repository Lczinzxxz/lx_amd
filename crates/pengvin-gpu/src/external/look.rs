//! What makes the looks of real materials on the reflections Ray Reconstruction gets. With AMD Ray Regeneration its denoiser
//! runs the same shaders.
use std::borrow::Cow;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use super::rr::{Camera, Refusal};
use crate::vk::compute::{Access, Filter};
use crate::vk::dlssg::OwnImage;
use crate::vk::VkContext;

/// The words of `Frame::placed`.
pub(super) const PLACED: usize = 32;
const QUIET: u64 = 600;

pub(super) struct Kept {
    size: [u32; 2],
    pub images: Vec<Arc<OwnImage>>,
    pub camera: Option<Camera>,
}

struct State {
    kept: Option<Kept>,
    /// What was last told of it, and when.
    told: Option<(Option<Refusal>, u64)>,
}

pub(super) struct Look {
    name: &'static str,
    state: Mutex<State>,
    /// The frame after the last one with this look, or 0 where nothing is held.
    used: AtomicU64,
}

impl Look {
    pub const fn new(name: &'static str) -> Self {
        Self { name, state: Mutex::new(State { kept: None, told: None }), used: AtomicU64::new(0) }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Gives back the images. The card may still read them: `sync::hold` has them until it does not.
    pub fn release(&self) {
        if self.used.load(Ordering::Relaxed) == 0 || self.used.swap(0, Ordering::Relaxed) == 0 {
            return;
        }
        *self.state() = State { kept: None, told: None };
        tracing::info!("ray reconstruction: {} off", self.name);
    }

    /// Gives them back too once no frame used them for a while. Ray Reconstruction may miss single frames, as at a cut in a
    /// scene, and making the images anew each time would cost more than keeping them.
    pub fn expire(&self) {
        let used = self.used.load(Ordering::Relaxed);
        if used != 0 && (crate::frame::current() + 1).saturating_sub(used) > QUIET {
            self.release();
        }
    }

    /// Changes light that was just written. Without what `change` needs, that light stays as it is.
    pub fn apply(&self, change: impl FnOnce(&mut Option<Kept>) -> Result<(), Refusal>) {
        let mut state = self.state();
        let State { kept, told } = &mut *state;
        let why = change(kept).err();
        if why.is_some() && let Some(kept) = kept {
            kept.camera = None;
        }
        let now = crate::frame::current();
        self.used.store(now + 1, Ordering::Relaxed);
        let news = match told {
            None => true,
            Some((last, at)) => *last != why && now.saturating_sub(*at) >= QUIET,
        };
        if news {
            match &why {
                None => tracing::info!(size = ?kept.as_ref().map(|kept| kept.size), "ray reconstruction: {} active", self.name),
                Some(why) => tracing::warn!(%why, "ray reconstruction: {} skipped", self.name),
            }
            *told = Some((why, now));
        }
    }
}

/// The images for a picture of `size`, made anew when it changes.
pub(super) fn images(kept: &mut Option<Kept>, size: [u32; 2], make: impl FnOnce() -> Result<Vec<Arc<OwnImage>>, String>) -> Result<&mut Kept, Refusal> {
    if kept.as_ref().is_none_or(|kept| kept.size != size) {
        // The old ones go first, or both would be there at once.
        *kept = None;
        *kept = Some(Kept { size, images: make()?, camera: None });
    }
    kept.as_mut().ok_or(Cow::Borrowed("no images"))
}

pub(super) type Pass<const I: usize, const W: usize> = OnceLock<Result<Filter<I, W>, String>>;

pub(super) fn pass<const I: usize, const W: usize>(
    held: &'static Pass<I, W>,
    ctx: &'static VkContext,
    code: &[u8],
    label: &str,
    access: [Access; I],
) -> Result<&'static Filter<I, W>, Refusal> {
    held.get_or_init(|| Filter::new(ctx, code, label, access).map_err(|why| format!("{label}: {why}")))
        .as_ref()
        .map_err(|why| Cow::Owned(why.clone()))
}

pub(super) fn groups(size: [u32; 2], step: u32) -> [u32; 3] {
    [size[0].div_ceil(step), size[1].div_ceil(step), 1]
}
