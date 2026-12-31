use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use pengvin_probe::Mutex;

use super::dlss::guides;
use super::{DXGI_R16G16B16A16_FLOAT, fresh_image};
use crate::d3d12x::{backend, sync};
use crate::vk::NativeImage;
use crate::vk::compute::Storage;
use crate::vk::ffi::*;

const GROUP: u32 = 8;
const SPV: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/steady.raw.spv"));
const SPV_SANITIZED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/steady_sanitized.raw.spv"));
const SPV_STRANDS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/steady_strands.raw.spv"));

type Pass = Storage<3, 0, 0, 2>;
type StrandsPass = Storage<5, 0, 0, 4>;

pengvin_core::switch!(
    STEADY_LIGHTS = "dev.gpu.steady_lights", Always, Live,
    "Upscalers get a light smaller than a pixel held down as the title's own TAAU does, so distant lights stay steady."
);

static SMOOTHER_HAIR: AtomicBool = AtomicBool::new(false);

/// Whether FSR 4 gets hair with the dots it is drawn with blended along the strands, so it stays smooth in motion.
pub fn smoother_hair(on: bool) {
    SMOOTHER_HAIR.store(on, Ordering::Relaxed);
}

/// What tells hair apart and how it moves, from the surfaces drawn with `depth` and `motion`.
pub(super) struct Hair {
    surface: Arc<NativeImage>,
    motion: Arc<NativeImage>,
}

impl Hair {
    pub(super) fn of(color: &NativeImage, depth: VkImage, motion: VkImage) -> Option<Self> {
        if !SMOOTHER_HAIR.load(Ordering::Relaxed) {
            return None;
        }
        guides::ask();
        let size = [color.desc.width, color.desc.height];
        let [surface, _, _, motion] = guides::lighting_materials(crate::frame::current(), Some(depth), Some(motion), size)?;
        Some(Self { surface, motion })
    }
}

pub(super) struct Lights {
    color: Arc<NativeImage>,
    exposure: Arc<NativeImage>,
    pub(super) steadied: Arc<NativeImage>,
    target: VkImageView,
    pub(super) sanitized: bool,
}

impl Lights {
    pub(super) fn of(color: &Arc<NativeImage>, exposure: Option<&Arc<NativeImage>>, sanitize: bool) -> Option<Self> {
        let exposure = exposure.filter(|_| STEADY_LIGHTS.on())?;
        let sampled = |image: &NativeImage| {
            image.default_view != 0 && image.desc.samples <= 1 && image.effective_usage & VK_IMAGE_USAGE_SAMPLED_BIT != 0
        };
        if !sampled(color) || !sampled(exposure) {
            return None;
        }
        let steadied = image(color.desc.width, color.desc.height)?;
        let target = steadied.typed_storage_view().ok()?;
        Some(Self { color: Arc::clone(color), exposure: Arc::clone(exposure), steadied, target, sanitized: sanitize })
    }

    pub(super) fn record(&self, cmd: VkCommandBuffer, hair: Option<Hair>) -> Result<(), String> {
        let ctx = backend::get().ok_or("no Vulkan backend")?.ctx;
        let d = &self.steadied.desc;
        let groups = [d.width.div_ceil(GROUP), d.height.div_ceil(GROUP), 1];
        if let Some(Hair { surface, motion }) = hair.filter(|_| self.sanitized) {
            static PASS: OnceLock<Result<StrandsPass, String>> = OnceLock::new();
            let pass = PASS
                .get_or_init(|| Storage::new(ctx, SPV_STRANDS, "steady distant lights, smooth hair").map_err(|why| why.to_string()))
                .as_ref()
                .map_err(Clone::clone)?;
            let views =
                [self.color.default_view, self.exposure.default_view, surface.default_view, motion.default_view, self.target];
            sync::memory_barrier(cmd);
            unsafe { pass.dispatch(cmd, views, [], [], groups) };
            sync::memory_barrier(cmd);
            sync::hold(cmd, (Arc::clone(&self.color), Arc::clone(&self.exposure), Arc::clone(&self.steadied), surface, motion));
            return Ok(());
        }
        static PASSES: [OnceLock<Result<Pass, String>>; 2] = [const { OnceLock::new() }; 2];
        let pass = PASSES[usize::from(self.sanitized)]
            .get_or_init(|| {
                let (code, label) = if self.sanitized {
                    (SPV_SANITIZED, "steady distant lights, sanitized")
                } else {
                    (SPV, "steady distant lights")
                };
                Storage::new(ctx, code, label).map_err(|why| why.to_string())
            })
            .as_ref()
            .map_err(Clone::clone)?;
        sync::memory_barrier(cmd);
        unsafe { pass.dispatch(cmd, [self.color.default_view, self.exposure.default_view, self.target], [], [], groups) };
        sync::memory_barrier(cmd);
        sync::hold(cmd, (Arc::clone(&self.color), Arc::clone(&self.exposure), Arc::clone(&self.steadied)));
        Ok(())
    }
}

fn image(width: u32, height: u32) -> Option<Arc<NativeImage>> {
    static STEADIED: Mutex<Option<Arc<NativeImage>>> = Mutex::new(None);
    let mut steadied = STEADIED.lock().unwrap_or_else(|e| e.into_inner());
    if steadied.as_ref().is_none_or(|image| [image.desc.width, image.desc.height] != [width, height]) {
        *steadied = Some(fresh_image(width, height, DXGI_R16G16B16A16_FLOAT, "the upscaler's colour with steady lights")?);
    }
    steadied.clone()
}
