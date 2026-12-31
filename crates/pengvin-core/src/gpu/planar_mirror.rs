//! Shared contract between `pengvin-game`'s planar mirror hooks and `pengvin-gpu`'s Vulkan
//! multi-tile pre-TAA mirror atlas copy, in-band mirror CB patch, and `Step::Missed` composite pass.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;

/// Live vehicle-local mirror plane & angular footprint measured from GPU mirror pixels.
/// Bucket 0 = Center rearview, 1 = Left side mirror, 2 = Right side mirror.
#[derive(Clone, Copy, Debug, Default)]
pub struct LiveMirror {
    /// Approximate on-screen pixel count (scaled from subsampled atomics).
    pub count: u32,
    /// Mean mirror glass center in vehicle-local coordinates `(right, fwd, up)` in meters.
    pub pos: [f32; 3],
    /// Mean mirror glass normal in vehicle-local coordinates `(right, fwd, up)` (unit-ish).
    pub nrm: [f32; 3],
    /// Measured horizontal slope bounds `u = dot(ray, -right) / dot(ray, -fwd)`.
    pub u_min: f32,
    pub u_max: f32,
    /// Measured vertical slope bounds `v = dot(ray, +up) / dot(ray, -fwd)`.
    pub v_min: f32,
    pub v_max: f32,
}

static LIVE_MIRRORS: Mutex<[LiveMirror; 3]> = Mutex::new([
    LiveMirror { count: 0, pos: [0.0; 3], nrm: [0.0; 3], u_min: 0.0, u_max: 0.0, v_min: 0.0, v_max: 0.0 },
    LiveMirror { count: 0, pos: [0.0; 3], nrm: [0.0; 3], u_min: 0.0, u_max: 0.0, v_min: 0.0, v_max: 0.0 },
    LiveMirror { count: 0, pos: [0.0; 3], nrm: [0.0; 3], u_min: 0.0, u_max: 0.0, v_min: 0.0, v_max: 0.0 },
]);

pub fn publish_live(mirrors: [LiveMirror; 3]) {
    *LIVE_MIRRORS.lock().unwrap_or_else(|e| e.into_inner()) = mirrors;
}

pub fn read_live() -> [LiveMirror; 3] {
    *LIVE_MIRRORS.lock().unwrap_or_else(|e| e.into_inner())
}

static ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn set_active(active: bool) {
    ACTIVE.store(active, Ordering::Release);
}

pub fn is_active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

static PROBE_COUNT: AtomicU32 = AtomicU32::new(0);

pub fn publish_probe_count(count: u32) {
    PROBE_COUNT.store(count, Ordering::Release);
}

pub fn read_probe_count() -> u32 {
    PROBE_COUNT.load(Ordering::Acquire)
}

/// Commands emitted by `pengvin-game` to `pengvin-gpu` on the render thread.
#[derive(Clone, Copy, Debug)]
pub enum Ask {
    /// Deactivate planar car mirror replacement cleanly (on foot or interior bathroom mirror).
    Deactivate,
    /// Vehicle camera has no visible mirrors: keep `ray_binning.comp` tracing stock RT reflections
    /// while counting mirror pixels in `worklist.count` to wake planar mirrors as soon as any mirror
    /// glass enters view.
    ProbeOnly,
    /// In-band GPU patch of `DAT_148fcf800`'s `0x1ec`-byte mirror CB slice at `offset` (`0x148`),
    /// so every per-tile deferred lighting, shadow, and volumetric sky pass sees its own camera.
    PatchMirrorCb {
        list: usize,
        cb_resource: usize,
        cb_va: u64,
        offset: u64,
        data: [u8; 0x1ec],
    },
    /// Copy a finished mirror tile (`src_rect = [x, y, w, h]`) from `mirror_raw_hdr`
    /// (`DAT_1476585e8`) into `pengvin-gpu`'s persistent `mirror_atlas` at `dst_offset = [dx, dy]`.
    CopyTile {
        list: usize,
        mirror_raw_hdr: usize,
        src_rect: [u32; 4],
        dst_offset: [u32; 2],
    },
    /// Arm `Step::Missed` composite for the current frame with up to 3 active optical mirror tiles.
    Commit {
        active_mask: u32,
        mvp: [[f32; 16]; 3],
        tile_rect: [[f32; 4]; 3],
        veh_right: [f32; 4],
        veh_fwd: [f32; 4],
        veh_up: [f32; 4],
        veh_pos_rel: [f32; 4],
    },
}

impl Default for Ask {
    fn default() -> Self {
        Self::Deactivate
    }
}
