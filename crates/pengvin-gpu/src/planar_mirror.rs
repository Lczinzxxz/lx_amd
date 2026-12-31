//! Multi-tile pre-TAA `Render Phase 43` mirror atlas copy + in-band mirror CB patching +
//! `Step::Missed` reflection composite pass.
//!
//! 1. `Ask::PatchMirrorCb`: updates `DAT_148fcf800`'s `0x1ec`-byte mirror constant buffer slice
//!    in-band on the Vulkan command list so each optical mirror tile's deferred lighting, shadow,
//!    and volumetric sky passes run with its exact virtual camera and projection parameters.
//! 2. `Ask::CopyTile`: copies completed tiles out of `mirror_raw_hdr` (`DAT_1476585e8`) into a
//!    dedicated persistent `1232x624` Vulkan atlas (`mirror_atlas`) with zero TAA smear, zero
//!    30 Hz ping-pong flashing, and zero ESRAM clobber.
//! 3. `Ask::Commit` + post-denoise/post-settling/post-TAA passes: dispatches `planar_mirror.comp`
//!    indirectly to write crisp per-mirror rasterized radiance directly into the specular reflection
//!    buffer (preserving native Fresnel, mirror tint, glass dirt, sunlight glare, and cast shadows)
//!    and bypasses TAA2 temporal blending on mirror glass pixels via `planar_mirror_taa.comp`.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use pengvin_core::gpu::planar_mirror::{Ask, LiveMirror, publish_live, publish_probe_count, set_active};

use crate::d3d12x::{backend, list, rq_null_tlas, sync, textures};
use crate::object::This;
use crate::vk::compute::Storage;
use crate::vk::ffi::*;
use crate::vk::{NativeImage, VkBufferAlloc};

const MAX_ENTRIES: u64 = 262_144;
const HEADER_BYTES: u64 = 32;
const ENTRY_BYTES: u64 = 32;
const WORKLIST_BYTES: u64 = HEADER_BYTES + MAX_ENTRIES * ENTRY_BYTES;

pub const ATLAS_W: u32 = 1232;
pub const ATLAS_H: u32 = 624;

/// `TAA2:CS_TAA2_Resolve_dcad0c81_Wrapped` (root signature `rs5999`).
pub(crate) const TAA2_RESOLVE: u32 = 0x7b1e_86f0;

const MIN_INIT: i32 = 0x7fff_0000;
const MAX_INIT: i32 = -0x7fff_0000;

static SHADER_CODE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/planar_mirror.raw.spv"));
static TAA_RGBA16F_CODE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/planar_mirror_taa_rgba16f.raw.spv"));
static TAA_R11F_CODE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/planar_mirror_taa_r11f.raw.spv"));
static TAA_R32UI_CODE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/planar_mirror_taa_r32ui.raw.spv"));

// 2 images (1 sampled mirror_atlas + 1 storage refl_lit), 1 buffer (FrameBuf), 1 push word (collect_stats).
type Pass = Storage<2, 1, 1, 1>;
// 2 images (1 sampled pre_taa_tex + 1 storage dst_img), 0 buffers, 2 push words (wl_lo, wl_hi).
type TaaPass = Storage<2, 0, 2, 1>;

const PRE_RASTERIZATION: VkPipelineStageFlags2 = 1 << 38;
const MIRROR_CB_STAGES: VkPipelineStageFlags2 =
    PRE_RASTERIZATION | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT | VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT;

#[repr(C)]
#[derive(Clone, Copy)]
struct FrameBuf {
    wl_lo: u32,
    wl_hi: u32,
    atlas_w: u32,
    atlas_h: u32,
    active_mask: u32,
    scale_lo: u32,
    scale_hi: u32,
    pad_m2: u32,
    mvp: [[f32; 16]; 3],
    tile_rect: [[f32; 4]; 3],
    veh_right: [f32; 4],
    veh_fwd: [f32; 4],
    veh_up: [f32; 4],
    veh_pos_rel: [f32; 4],
    written: u32,
    oob: u32,
    pad0: u32,
    pad1: u32,
    b_cnt: [i32; 3],
    b_px: [i32; 3],
    b_py: [i32; 3],
    b_pz: [i32; 3],
    b_nx: [i32; 3],
    b_ny: [i32; 3],
    b_nz: [i32; 3],
    b_umin: [i32; 3],
    b_umax: [i32; 3],
    b_vmin: [i32; 3],
    b_vmax: [i32; 3],
    b_su: [i32; 3],
    b_sv: [i32; 3],
    pad_end: [u32; 3],
}

const _: () = assert!(size_of::<FrameBuf>() == 520);

impl Default for FrameBuf {
    fn default() -> Self {
        Self {
            wl_lo: 0,
            wl_hi: 0,
            atlas_w: ATLAS_W,
            atlas_h: ATLAS_H,
            active_mask: 0,
            scale_lo: 0,
            scale_hi: 0,
            pad_m2: 0,
            mvp: [[0.0; 16]; 3],
            tile_rect: [[0.0; 4]; 3],
            veh_right: [1.0, 0.0, 0.0, 0.0],
            veh_fwd: [0.0, 1.0, 0.0, 0.0],
            veh_up: [0.0, 0.0, 1.0, 0.0],
            veh_pos_rel: [0.0; 4],
            written: 0,
            oob: 0,
            pad0: 0,
            pad1: 0,
            b_cnt: [0; 3],
            b_px: [0; 3],
            b_py: [0; 3],
            b_pz: [0; 3],
            b_nx: [0; 3],
            b_ny: [0; 3],
            b_nz: [0; 3],
            b_umin: [MIN_INIT; 3],
            b_umax: [MAX_INIT; 3],
            b_vmin: [MIN_INIT; 3],
            b_vmax: [MAX_INIT; 3],
            b_su: [0; 3],
            b_sv: [0; 3],
            pad_end: [0; 3],
        }
    }
}

#[derive(Clone, Copy)]
struct PendingCommit {
    active_mask: u32,
    mvp: [[f32; 16]; 3],
    tile_rect: [[f32; 4]; 3],
    veh_right: [f32; 4],
    veh_fwd: [f32; 4],
    veh_up: [f32; 4],
    veh_pos_rel: [f32; 4],
}

#[derive(Clone, Copy)]
struct SettlingArmed {
    target_image: VkImage,
    cur_slot: usize,
}

const FRAME_RING: usize = 4;

struct SlotSync {
    submitted: AtomicU64,
    completed: Arc<AtomicU64>,
}

impl SlotSync {
    fn new() -> Self {
        Self {
            submitted: AtomicU64::new(0),
            completed: Arc::new(AtomicU64::new(0)),
        }
    }

    fn arm(&self, cmd: VkCommandBuffer, ticket: u64) {
        self.submitted.store(ticket, Ordering::Release);
        sync::hold(cmd, SlotDone { completed: self.completed.clone(), ticket });
    }

    fn is_ready(&self, epoch: u64) -> bool {
        let sub = self.submitted.load(Ordering::Acquire);
        sub > epoch && self.completed.load(Ordering::Acquire) >= sub
    }
}

struct SlotDone {
    completed: Arc<AtomicU64>,
    ticket: u64,
}

impl Drop for SlotDone {
    fn drop(&mut self) {
        self.completed.fetch_max(self.ticket, Ordering::Release);
    }
}

#[derive(Default)]
struct TaaProbe {
    dims: [u32; 2],
    format: u32,
    frames_seen: u32,
    uav_images: smallvec::SmallVec<[VkImage; 4]>,
    src_slot: Option<u64>,
}

struct State {
    pass: Pass,
    taa_rgba16f: TaaPass,
    taa_r11f: TaaPass,
    taa_r32ui: TaaPass,
    worklist: VkBufferAlloc,
    frame_bufs: [VkBufferAlloc; FRAME_RING],
    frame_sync: [SlotSync; FRAME_RING],
    probe_buf: VkBufferAlloc,
    probe_sync: [SlotSync; FRAME_RING],
    mirror_atlas: Mutex<Option<Arc<NativeImage>>>,
    pending: Mutex<Option<PendingCommit>>,
    settling: Mutex<Option<SettlingArmed>>,
    taa_probe: Mutex<TaaProbe>,
}

const MODE_OFF: u32 = 0;
const MODE_ACTIVE: u32 = 1;
const MODE_PROBE_ONLY: u32 = 2;

static STATE: OnceLock<Option<State>> = OnceLock::new();
static ACTIVE: AtomicU32 = AtomicU32::new(MODE_OFF);
static PROBE_FRAME: AtomicU32 = AtomicU32::new(0);
static FRAME_TICKET: AtomicU64 = AtomicU64::new(0);
static FRAME_EPOCH: AtomicU64 = AtomicU64::new(0);
static PROBE_TICKET: AtomicU64 = AtomicU64::new(0);
static PROBE_EPOCH: AtomicU64 = AtomicU64::new(0);
static LOGGED_ATLAS: AtomicBool = AtomicBool::new(false);
static LOGGED_COMP: AtomicBool = AtomicBool::new(false);
static LOGGED_TAA: AtomicBool = AtomicBool::new(false);
static LOGGED_CB_OK: AtomicBool = AtomicBool::new(false);
static LOGGED_CB_ERR: AtomicBool = AtomicBool::new(false);
static LOGGED_ERR: AtomicBool = AtomicBool::new(false);
static FRAME_COUNT: AtomicU32 = AtomicU32::new(0);

fn state(vk: &backend::VkBackend) -> Option<&'static State> {
    STATE
        .get_or_init(|| {
            let pass = match Pass::new(vk.ctx, SHADER_CODE, "planar car mirror composite") {
                Ok(p) => p,
                Err(why) => {
                    tracing::warn!(reason = %why, "planar_mirror: shader unavailable");
                    return None;
                }
            };
            let taa_rgba16f = match TaaPass::new(vk.ctx, TAA_RGBA16F_CODE, "planar mirror taa bypass rgba16f") {
                Ok(p) => p,
                Err(why) => {
                    tracing::warn!(reason = %why, "planar_mirror: taa rgba16f shader unavailable");
                    return None;
                }
            };
            let taa_r11f = match TaaPass::new(vk.ctx, TAA_R11F_CODE, "planar mirror taa bypass r11f") {
                Ok(p) => p,
                Err(why) => {
                    tracing::warn!(reason = %why, "planar_mirror: taa r11f shader unavailable");
                    return None;
                }
            };
            let taa_r32ui = match TaaPass::new(vk.ctx, TAA_R32UI_CODE, "planar mirror taa bypass r32ui") {
                Ok(p) => p,
                Err(why) => {
                    tracing::warn!(reason = %why, "planar_mirror: taa r32ui shader unavailable");
                    return None;
                }
            };
            let usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT
                | VK_BUFFER_USAGE_TRANSFER_SRC_BIT
                | VK_BUFFER_USAGE_TRANSFER_DST_BIT
                | VK_BUFFER_USAGE_INDIRECT_BUFFER_BIT;
            let worklist = match vk.ctx.create_shared_buffer(
                WORKLIST_BYTES,
                usage,
                VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
                true,
            ) {
                Ok(b) => b,
                Err(why) => {
                    tracing::warn!(reason = %why, "planar_mirror: worklist allocation failed");
                    return None;
                }
            };
            let host_props = VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
            let mut bufs = Vec::with_capacity(FRAME_RING);
            for _ in 0..FRAME_RING {
                match vk.ctx.create_buffer(
                    size_of::<FrameBuf>() as u64,
                    VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                    host_props,
                    false,
                ) {
                    Ok(b) => bufs.push(b),
                    Err(why) => {
                        tracing::warn!(reason = %why, "planar_mirror: frame_buf allocation failed");
                        return None;
                    }
                }
            }
            let Ok(frame_bufs) = <[VkBufferAlloc; FRAME_RING]>::try_from(bufs) else {
                return None;
            };
            let probe_buf = match vk.ctx.create_buffer(
                (FRAME_RING * size_of::<u32>()) as u64,
                VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                host_props,
                false,
            ) {
                Ok(b) => {
                    if !b.mapped.is_null() {
                        unsafe { std::ptr::write_bytes(b.mapped, 0, FRAME_RING * size_of::<u32>()) };
                    }
                    b
                }
                Err(why) => {
                    tracing::warn!(reason = %why, "planar_mirror: probe_buf allocation failed");
                    return None;
                }
            };
            rq_null_tlas::write_planar_mirror_va(worklist.device_address);
            Some(State {
                pass,
                taa_rgba16f,
                taa_r11f,
                taa_r32ui,
                worklist,
                frame_bufs,
                frame_sync: std::array::from_fn(|_| SlotSync::new()),
                probe_buf,
                probe_sync: std::array::from_fn(|_| SlotSync::new()),
                mirror_atlas: Mutex::new(None),
                pending: Mutex::new(None),
                settling: Mutex::new(None),
                taa_probe: Mutex::new(TaaProbe::default()),
            })
        })
        .as_ref()
}

pub(crate) fn reset_worklist(vk: &backend::VkBackend, cmd: VkCommandBuffer) -> bool {
    if !crate::settings::settings().planar_car_mirrors {
        return false;
    }
    let Some(st) = state(vk) else {
        return false;
    };
    let active_flag = ACTIVE.load(Ordering::Acquire);
    let init_hdr: [u32; 8] = [0, 1, 1, 0, active_flag, 0, 0, 0];
    let pre = VkMemoryBarrier2::between(
        (
            VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT,
            VK_ACCESS_2_SHADER_READ_BIT
                | VK_ACCESS_2_SHADER_WRITE_BIT
                | VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT,
        ),
        (
            VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT,
            VK_ACCESS_2_TRANSFER_READ_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT,
        ),
    );
    let post = VkMemoryBarrier2::between(
        (VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT, VK_ACCESS_2_TRANSFER_WRITE_BIT),
        (
            VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT,
            VK_ACCESS_2_SHADER_READ_BIT | VK_ACCESS_2_SHADER_WRITE_BIT,
        ),
    );
    unsafe {
        vk.ctx.barriers(cmd, &[pre], &[], &[]);
        if active_flag == MODE_PROBE_ONLY {
            let pf = PROBE_FRAME.fetch_add(1, Ordering::Relaxed);
            let cur = (pf as usize) % FRAME_RING;
            let read = (pf.wrapping_add(1) as usize) % FRAME_RING;
            let epoch = PROBE_EPOCH.load(Ordering::Acquire);
            if !st.probe_buf.mapped.is_null() && st.probe_sync[read].is_ready(epoch) {
                let cnt = *((st.probe_buf.mapped as *const u32).add(read));
                publish_probe_count(cnt);
            }
            let copy = VkBufferCopy {
                srcOffset: 12,
                dstOffset: (cur * size_of::<u32>()) as u64,
                size: size_of::<u32>() as u64,
            };
            (vk.ctx.dev.cmd_copy_buffer)(cmd, st.worklist.buffer, st.probe_buf.buffer, 1, &copy);
            let mid = VkMemoryBarrier2::between(
                (VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT, VK_ACCESS_2_TRANSFER_READ_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT),
                (
                    VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT | VK_PIPELINE_STAGE_2_HOST_BIT,
                    VK_ACCESS_2_TRANSFER_WRITE_BIT | VK_ACCESS_2_HOST_READ_BIT,
                ),
            );
            vk.ctx.barriers(cmd, &[mid], &[], &[]);
            let ticket = PROBE_TICKET.fetch_add(1, Ordering::Relaxed) + 1;
            st.probe_sync[cur].arm(cmd, ticket);
        }
        (vk.ctx.dev.cmd_update_buffer)(
            cmd,
            st.worklist.buffer,
            0,
            size_of_val(&init_hdr) as u64,
            init_hdr.as_ptr().cast(),
        );
        vk.ctx.barriers(cmd, &[post], &[], &[]);
    }
    true
}

fn is_list(list: *const c_void) -> bool {
    !list.is_null() && {
        let table = unsafe { *list.cast::<*const ()>() };
        table == list::FUNCTIONS.0.as_ptr().cast() || table == list::NEWER_FUNCTIONS.0.as_ptr().cast()
    }
}

fn lookup_image(resource: usize, what: &str) -> Result<(u64, Arc<NativeImage>), String> {
    let made = crate::resource::made((resource as *const c_void).cast())
        .ok_or_else(|| format!("{what}: not one of the title's resources ({resource:#x})"))?;
    let (_, native) = textures::lookup_kept(&made).ok_or_else(|| format!("{what}: no kept image"))?;
    Ok((made.address, native))
}

fn ensure_mirror_atlas(vk: &backend::VkBackend, st: &State, raw: &NativeImage) -> Result<Arc<NativeImage>, String> {
    let mut guard = st.mirror_atlas.lock().unwrap_or_else(|e| e.into_inner());
    let need = match guard.as_ref() {
        Some(img) => {
            img.desc.width != ATLAS_W
                || img.desc.height != ATLAS_H
                || img.desc.dxgi_format != raw.desc.dxgi_format
        }
        None => true,
    };
    if need {
        let desc = crate::resource::ResourceDesc {
            dimension: 3,
            alignment: 0,
            width: u64::from(ATLAS_W),
            height: ATLAS_H,
            depth_or_array_size: 1,
            mip_levels: 1,
            format: raw.desc.dxgi_format,
            sample_count: 1,
            sample_quality: 0,
            layout: 0,
            flags: 0x4, // unordered access
        };
        let (img, _) = vk
            .create_native_image(&desc, None, false)
            .ok_or("failed to allocate dedicated planar mirror atlas image")?;
        sync::init_image(img.clone());
        *guard = Some(img);
    }
    Ok(guard.as_ref().unwrap().clone())
}

fn handle_patch_cb(
    list_addr: usize,
    cb_resource: usize,
    cb_va: u64,
    offset: u64,
    data: &[u8; 0x1ec],
) -> Result<(), String> {
    let list_ptr = list_addr as *const c_void;
    if !is_list(list_ptr) {
        return Err("PatchMirrorCb: not a title command list".into());
    }
    let vk = backend::get().ok_or("PatchMirrorCb: no Vulkan backend")?;
    let base_va = if cb_resource != 0 {
        crate::resource::made((cb_resource as *const c_void).cast())
            .map(|m| m.address)
            .ok_or_else(|| format!("PatchMirrorCb: invalid cb_resource {cb_resource:#x}"))?
    } else if cb_va != 0 {
        cb_va
    } else {
        return Err("PatchMirrorCb: null cb address".into());
    };

    let target_va = base_va + offset;
    let (buffer, buf_off) = crate::um::title_buffer_at(target_va, data.len() as u64)
        .ok_or_else(|| format!("PatchMirrorCb: title_buffer_at({target_va:#x}) failed"))?;

    let recorded = list::record_foreign(list_ptr.cast::<crate::object::Object>() as This, *b"PMCB", 0, |cmd| {
        let pre = VkMemoryBarrier2::between(
            (MIRROR_CB_STAGES, VK_ACCESS_2_UNIFORM_READ_BIT | VK_ACCESS_2_SHADER_READ_BIT),
            (VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT, VK_ACCESS_2_TRANSFER_WRITE_BIT),
        );
        let post = VkMemoryBarrier2::between(
            (VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT, VK_ACCESS_2_TRANSFER_WRITE_BIT),
            (MIRROR_CB_STAGES, VK_ACCESS_2_UNIFORM_READ_BIT | VK_ACCESS_2_SHADER_READ_BIT),
        );
        unsafe {
            vk.ctx.barriers(cmd, &[pre], &[], &[]);
            (vk.ctx.dev.cmd_update_buffer)(
                cmd,
                buffer,
                buf_off,
                data.len() as u64,
                data.as_ptr().cast(),
            );
            vk.ctx.barriers(cmd, &[post], &[], &[]);
        }
    });
    if recorded.is_none() {
        return Err("PatchMirrorCb: command list is not recording".into());
    }
    if !LOGGED_CB_OK.swap(true, Ordering::Relaxed) {
        tracing::info!(
            "planar_mirror: in-band mirror CB patch active! va={target_va:#x} (res={cb_resource:#x}) len={:#x}",
            data.len(),
        );
    }
    Ok(())
}

fn handle_copy_tile(
    list_addr: usize,
    mirror_raw_hdr: usize,
    src_rect: [u32; 4],
    dst_offset: [u32; 2],
) -> Result<(), String> {
    let list_ptr = list_addr as *const c_void;
    if !is_list(list_ptr) {
        return Err("CopyTile: not a title command list".into());
    }
    let vk = backend::get().ok_or("CopyTile: no Vulkan backend")?;
    let st = state(vk).ok_or("CopyTile: planar_mirror pipeline unavailable")?;

    let (_, raw_img) = lookup_image(mirror_raw_hdr, "mirror_raw_hdr")?;
    let atlas_img = ensure_mirror_atlas(vk, st, &raw_img)?;

    let rw = raw_img.desc.width;
    let rh = raw_img.desc.height;
    let sx = src_rect[0].min(rw.saturating_sub(1));
    let sy = src_rect[1].min(rh.saturating_sub(1));
    let dx = dst_offset[0].min(ATLAS_W.saturating_sub(1));
    let dy = dst_offset[1].min(ATLAS_H.saturating_sub(1));
    let cw = src_rect[2].min(rw.saturating_sub(sx)).min(ATLAS_W.saturating_sub(dx));
    let ch = src_rect[3].min(rh.saturating_sub(sy)).min(ATLAS_H.saturating_sub(dy));
    if cw == 0 || ch == 0 {
        return Err("CopyTile: empty copy extent".into());
    }

    let layers = VkImageSubresourceLayers::single(VK_IMAGE_ASPECT_COLOR_BIT, 0, 0);
    let region = VkImageCopy2 {
        sType: VK_STRUCTURE_TYPE_IMAGE_COPY_2,
        pNext: std::ptr::null(),
        srcSubresource: layers,
        srcOffset: VkOffset3D { x: sx as i32, y: sy as i32, z: 0 },
        dstSubresource: layers,
        dstOffset: VkOffset3D { x: dx as i32, y: dy as i32, z: 0 },
        extent: VkExtent3D { width: cw, height: ch, depth: 1 },
    };

    let recorded = list::record_foreign(list_ptr.cast::<crate::object::Object>() as This, *b"PMCP", 0, |cmd| {
        let pre = VkMemoryBarrier2::between(
            (
                VK_PIPELINE_STAGE_2_ALL_GRAPHICS_BIT | VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT,
                VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT | VK_ACCESS_2_SHADER_WRITE_BIT,
            ),
            (
                VK_PIPELINE_STAGE_2_COPY_BIT,
                VK_ACCESS_2_TRANSFER_READ_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT,
            ),
        );
        let post = VkMemoryBarrier2::between(
            (VK_PIPELINE_STAGE_2_COPY_BIT, VK_ACCESS_2_TRANSFER_WRITE_BIT),
            (
                VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_ALL_GRAPHICS_BIT,
                VK_ACCESS_2_SHADER_READ_BIT | VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT,
            ),
        );
        unsafe {
            vk.ctx.barriers(cmd, &[pre], &[], &[]);
            vk.ctx.copy_image(
                cmd,
                (raw_img.image, VK_IMAGE_LAYOUT_GENERAL),
                (atlas_img.image, VK_IMAGE_LAYOUT_GENERAL),
                &[region],
            );
            vk.ctx.barriers(cmd, &[post], &[], &[]);
        }
        sync::hold(cmd, (raw_img.clone(), atlas_img.clone()));
    });
    if recorded.is_none() {
        return Err("CopyTile: command list is not recording".into());
    }

    if !LOGGED_ATLAS.swap(true, Ordering::Relaxed) {
        tracing::info!(
            "planar_mirror: multi-tile atlas active! raw={}x{} (fmt={}) atlas={ATLAS_W}x{ATLAS_H} first_tile=({sx},{sy},{cw},{ch}) at ({dx},{dy})",
            rw,
            rh,
            raw_img.format_info.vk_format,
        );
    }
    Ok(())
}

fn record_inner(ask: &Ask) -> Result<(), String> {
    match ask {
        Ask::Deactivate => {
            ACTIVE.store(MODE_OFF, Ordering::Release);
            set_active(false);
            FRAME_EPOCH.store(FRAME_TICKET.load(Ordering::Acquire), Ordering::Release);
            PROBE_EPOCH.store(PROBE_TICKET.load(Ordering::Acquire), Ordering::Release);
            publish_probe_count(0);
            publish_live([LiveMirror::default(); 3]);
            if let Some(vk) = backend::get()
                && let Some(st) = state(vk)
            {
                *st.pending.lock().unwrap_or_else(|e| e.into_inner()) = None;
                *st.settling.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            Ok(())
        }
        Ask::ProbeOnly => {
            FRAME_EPOCH.store(FRAME_TICKET.load(Ordering::Acquire), Ordering::Release);
            PROBE_EPOCH.store(PROBE_TICKET.load(Ordering::Acquire), Ordering::Release);
            publish_probe_count(0);
            publish_live([LiveMirror::default(); 3]);
            if let Some(vk) = backend::get()
                && let Some(st) = state(vk)
            {
                *st.pending.lock().unwrap_or_else(|e| e.into_inner()) = None;
                *st.settling.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            ACTIVE.store(MODE_PROBE_ONLY, Ordering::Release);
            set_active(false);
            Ok(())
        }
        Ask::PatchMirrorCb { list, cb_resource, cb_va, offset, data } => {
            match handle_patch_cb(*list, *cb_resource, *cb_va, *offset, data) {
                Ok(()) => Ok(()),
                Err(why) => {
                    if !LOGGED_CB_ERR.swap(true, Ordering::Relaxed) {
                        tracing::warn!(%why, "planar_mirror: mirror CB patch skipped");
                    }
                    Err(why)
                }
            }
        }
        Ask::CopyTile { list, mirror_raw_hdr, src_rect, dst_offset } => {
            handle_copy_tile(*list, *mirror_raw_hdr, *src_rect, *dst_offset)
        }
        Ask::Commit { active_mask, mvp, tile_rect, veh_right, veh_fwd, veh_up, veh_pos_rel } => {
            let vk = backend::get().ok_or("Commit: no Vulkan backend")?;
            let st = state(vk).ok_or("Commit: planar_mirror pipeline unavailable")?;
            *st.pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(PendingCommit {
                active_mask: *active_mask,
                mvp: *mvp,
                tile_rect: *tile_rect,
                veh_right: *veh_right,
                veh_fwd: *veh_fwd,
                veh_up: *veh_up,
                veh_pos_rel: *veh_pos_rel,
            });
            PROBE_EPOCH.store(PROBE_TICKET.load(Ordering::Acquire), Ordering::Release);
            publish_probe_count(0);
            ACTIVE.store(MODE_ACTIVE, Ordering::Release);
            set_active(true);
            Ok(())
        }
    }
}

pub fn record_for_hook(ask: &Ask) -> bool {
    match record_inner(ask) {
        Ok(()) => true,
        Err(why) => {
            if !LOGGED_ERR.swap(true, Ordering::Relaxed) {
                tracing::warn!(%why, "planar_mirror: hook action skipped");
            }
            false
        }
    }
}

fn unpack_live(prev: &FrameBuf) -> [LiveMirror; 3] {
    let mut out = [LiveMirror::default(); 3];
    for i in 0..3 {
        let c = prev.b_cnt[i];
        if c > 0 {
            let inv = 1.0 / (c as f32 * 1024.0);
            let mean_u = prev.b_su[i] as f32 * inv;
            let mean_v = prev.b_sv[i] as f32 * inv;
            let u_valid = prev.b_umin[i] < prev.b_umax[i] && prev.b_umin[i] > MAX_INIT && prev.b_umax[i] < MIN_INIT;
            let v_valid = prev.b_vmin[i] < prev.b_vmax[i] && prev.b_vmin[i] > MAX_INIT && prev.b_vmax[i] < MIN_INIT;
            // Reject outlier bevel pixels by clamping raw min/max to a sane angular envelope around the mean ray.
            let u_min = if u_valid { (prev.b_umin[i] as f32 / 1024.0).max(mean_u - 0.45) } else { 0.0 };
            let u_max = if u_valid { (prev.b_umax[i] as f32 / 1024.0).min(mean_u + 0.45) } else { 0.0 };
            let v_min = if v_valid { (prev.b_vmin[i] as f32 / 1024.0).max(mean_v - 0.30) } else { 0.0 };
            let v_max = if v_valid { (prev.b_vmax[i] as f32 / 1024.0).min(mean_v + 0.30) } else { 0.0 };
            out[i] = LiveMirror {
                count: (c as u32).saturating_mul(4),
                pos: [
                    prev.b_px[i] as f32 * inv,
                    prev.b_py[i] as f32 * inv,
                    prev.b_pz[i] as f32 * inv,
                ],
                nrm: [
                    prev.b_nx[i] as f32 * inv,
                    prev.b_ny[i] as f32 * inv,
                    prev.b_nz[i] as f32 * inv,
                ],
                u_min,
                u_max,
                v_min,
                v_max,
            };
        }
    }
    out
}

pub fn is_active() -> bool {
    ACTIVE.load(Ordering::Acquire) == MODE_ACTIVE
}

/// Runs immediately AFTER `Resolve(Opaque)` (`sr_denoising`, `0x0e62_5660 | 0x69fb_d5de`, slot `17`)
/// or half-res `Role::Resolving` (`0x47d5_ac13`, slot `18`) and BEFORE the title's PBR specular composite,
/// writing crisp un-denoised per-mirror radiance directly into the full-size `RGB9E5` reflection
/// output so mirrors have zero denoiser haze/blur while keeping native Fresnel, tint, glass dirt,
/// sun glare, and cast shadows.
pub(crate) fn composite_after_denoise(
    vk: &backend::VkBackend,
    cmd: VkCommandBuffer,
    global: u32,
    pass: u32,
    out_slot: u64,
) -> bool {
    if ACTIVE.load(Ordering::Acquire) != MODE_ACTIVE {
        return false;
    }
    let Some(st) = state(vk) else {
        return false;
    };
    let Some(output) = crate::external::raw::image(pass, out_slot, crate::external::raw::RAYS_FMTS, None) else {
        return false;
    };
    let Ok(target) = output.typed_storage_view() else {
        return false;
    };
    let pending = st.pending.lock().unwrap_or_else(|e| e.into_inner()).take();
    let Some(pending) = pending else {
        return false;
    };
    let atlas_img = st.mirror_atlas.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let Some(atlas_img) = atlas_img else {
        return false;
    };
    if !LOGGED_COMP.swap(true, Ordering::Relaxed) {
        tracing::info!(
            "planar_mirror: composite active! slot={out_slot} out={}x{} mask={:#x}",
            output.desc.width,
            output.desc.height,
            pending.active_mask,
        );
    }

    let scale_va = crate::external::raw::scale_address(global).unwrap_or(0);
    let frame = FRAME_COUNT.fetch_add(1, Ordering::Relaxed);
    let cur_slot = (frame as usize) % FRAME_RING;
    let read_slot = (frame.wrapping_add(1) as usize) % FRAME_RING;

    // Publish GPU-completed 3-mirror vehicle-local measurements only after the GPU retires the slot.
    let epoch = FRAME_EPOCH.load(Ordering::Acquire);
    if !st.frame_bufs[read_slot].mapped.is_null() && st.frame_sync[read_slot].is_ready(epoch) {
        let prev = unsafe { *(st.frame_bufs[read_slot].mapped as *const FrameBuf) };
        let live = unpack_live(&prev);
        publish_live(live);
    }

    let wl_va = st.worklist.device_address;
    let next = FrameBuf {
        wl_lo: wl_va as u32,
        wl_hi: (wl_va >> 32) as u32,
        atlas_w: ATLAS_W,
        atlas_h: ATLAS_H,
        active_mask: pending.active_mask,
        scale_lo: scale_va as u32,
        scale_hi: (scale_va >> 32) as u32,
        mvp: pending.mvp,
        tile_rect: pending.tile_rect,
        veh_right: pending.veh_right,
        veh_fwd: pending.veh_fwd,
        veh_up: pending.veh_up,
        veh_pos_rel: pending.veh_pos_rel,
        ..FrameBuf::default()
    };

    dispatch_composite(vk, cmd, st, cur_slot, &next, &atlas_img, &output, target);

    // Arm post-Settling re-composite so FUN_1404d5d90 (CS_BilateralBlur + CS_BilateralBlurAndUpdateHistory)
    // cannot blur or temporally mix our crisp planar mirror output on the final reflection target.
    *st.settling.lock().unwrap_or_else(|e| e.into_inner()) = Some(SettlingArmed {
        target_image: output.image,
        cur_slot,
    });
    true
}

fn dispatch_composite(
    vk: &backend::VkBackend,
    cmd: VkCommandBuffer,
    st: &State,
    cur_slot: usize,
    next: &FrameBuf,
    atlas_img: &Arc<NativeImage>,
    output: &Arc<NativeImage>,
    target: VkImageView,
) {
    let wl_va = st.worklist.device_address;
    let info = VkDispatchIndirect2Info {
        sType: VK_STRUCTURE_TYPE_DISPATCH_INDIRECT_2_INFO_KHR,
        pNext: std::ptr::null(),
        range: VkDeviceAddressRange {
            address: wl_va,
            size: 12,
        },
        flags: backend::TITLE_ADDRESS,
    };

    let pre = VkMemoryBarrier2::between(
        (
            VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_COPY_BIT | VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT,
            VK_ACCESS_2_SHADER_WRITE_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT,
        ),
        (
            VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT
                | VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT
                | VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT,
            VK_ACCESS_2_SHADER_READ_BIT
                | VK_ACCESS_2_SHADER_WRITE_BIT
                | VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT
                | VK_ACCESS_2_TRANSFER_WRITE_BIT,
        ),
    );
    let post_update = VkMemoryBarrier2::between(
        (VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT, VK_ACCESS_2_TRANSFER_WRITE_BIT),
        (VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT, VK_ACCESS_2_SHADER_READ_BIT | VK_ACCESS_2_SHADER_WRITE_BIT),
    );
    let post = VkMemoryBarrier2::between(
        (
            VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT,
            VK_ACCESS_2_SHADER_WRITE_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT,
        ),
        (
            VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT
                | VK_PIPELINE_STAGE_2_ALL_GRAPHICS_BIT
                | VK_PIPELINE_STAGE_2_HOST_BIT,
            VK_ACCESS_2_SHADER_READ_BIT
                | VK_ACCESS_2_SHADER_WRITE_BIT
                | VK_ACCESS_2_HOST_READ_BIT,
        ),
    );

    let cur_buf = st.frame_bufs[cur_slot].buffer;
    unsafe {
        vk.ctx.barriers(cmd, &[pre], &[], &[]);
        (vk.ctx.dev.cmd_update_buffer)(
            cmd,
            cur_buf,
            0,
            size_of::<FrameBuf>() as u64,
            (next as *const FrameBuf).cast(),
        );
        vk.ctx.barriers(cmd, &[post_update], &[], &[]);
        st.pass.dispatch_indirect2(
            cmd,
            [atlas_img.default_view, target],
            [cur_buf],
            [1u32],
            vk.fns.cmd_dispatch_indirect2,
            &info,
        );
        vk.ctx.barriers(cmd, &[post], &[], &[]);
    }
    let ticket = FRAME_TICKET.fetch_add(1, Ordering::Relaxed) + 1;
    st.frame_sync[cur_slot].arm(cmd, ticket);
    sync::hold(cmd, (atlas_img.clone(), output.clone()));
}

/// Runs immediately AFTER `Role::Settling` (`0xb4ff_554d | 0x1c6b_5e12` = `CS_BilateralBlur` and
/// `CS_BilateralBlurAndUpdateHistory` in `FUN_1404d5d90`). Skips Pass 1 (ping-pong scratch buffer)
/// and re-writes crisp un-blurred mirror pixels on Pass 2 once the final reflection target matches
/// `Resolve(Opaque)`'s `slot 17` output (plus any distinct history UAV bound alongside it).
/// Reuses the FrameBuf already uploaded in `composite_after_denoise` with `collect_stats = 0`,
/// avoiding redundant `cmd_update_buffer` uploads, stats resets, and global atomics.
pub(crate) fn composite_after_settling(
    vk: &backend::VkBackend,
    cmd: VkCommandBuffer,
    pass: u32,
) -> bool {
    if ACTIVE.load(Ordering::Acquire) != MODE_ACTIVE {
        return false;
    }
    let Some(st) = state(vk) else {
        return false;
    };
    let armed = { *st.settling.lock().unwrap_or_else(|e| e.into_inner()) };
    let Some(armed) = armed else {
        return false;
    };

    // Pass 1 writes (&DAT_14876e8f0)[1 - i] (scratch != target_image);
    // Pass 2 writes (&DAT_14876e8f0)[i] (== target_image) on UAV slots 5 and 6 (and/or 17).
    let mut outputs: smallvec::SmallVec<[Arc<NativeImage>; 2]> = smallvec::SmallVec::new();
    let mut hits_target = false;
    for slot in [5u64, 6, 17, 18] {
        if let Some(img) = crate::external::raw::image(pass, slot, crate::external::raw::RAYS_FMTS, None) {
            if img.image == armed.target_image {
                hits_target = true;
            }
            if !outputs.iter().any(|existing| existing.image == img.image) {
                outputs.push(img);
            }
        }
    }
    if !hits_target {
        return false;
    }

    let _ = st.settling.lock().unwrap_or_else(|e| e.into_inner()).take();
    let atlas_img = st.mirror_atlas.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let Some(atlas_img) = atlas_img else {
        return false;
    };

    let wl_va = st.worklist.device_address;
    let info = VkDispatchIndirect2Info {
        sType: VK_STRUCTURE_TYPE_DISPATCH_INDIRECT_2_INFO_KHR,
        pNext: std::ptr::null(),
        range: VkDeviceAddressRange {
            address: wl_va,
            size: 12,
        },
        flags: backend::TITLE_ADDRESS,
    };
    let pre = VkMemoryBarrier2::between(
        (VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT, VK_ACCESS_2_SHADER_WRITE_BIT),
        (
            VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT,
            VK_ACCESS_2_SHADER_READ_BIT
                | VK_ACCESS_2_SHADER_WRITE_BIT
                | VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT,
        ),
    );
    let post = VkMemoryBarrier2::between(
        (VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT, VK_ACCESS_2_SHADER_WRITE_BIT),
        (
            VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_ALL_GRAPHICS_BIT,
            VK_ACCESS_2_SHADER_READ_BIT | VK_ACCESS_2_SHADER_WRITE_BIT,
        ),
    );

    let cur_buf = st.frame_bufs[armed.cur_slot].buffer;
    let mut wrote = 0u32;
    for out_img in &outputs {
        let Ok(target) = out_img.typed_storage_view() else {
            continue;
        };
        if wrote == 0 {
            unsafe {
                vk.ctx.barriers(cmd, &[pre], &[], &[]);
            }
        }
        unsafe {
            st.pass.dispatch_indirect2(
                cmd,
                [atlas_img.default_view, target],
                [cur_buf],
                [0u32],
                vk.fns.cmd_dispatch_indirect2,
                &info,
            );
        }
        sync::hold(cmd, (atlas_img.clone(), out_img.clone()));
        wrote += 1;
    }
    if wrote > 0 {
        unsafe {
            vk.ctx.barriers(cmd, &[post], &[], &[]);
        }
    }
    wrote > 0
}

/// Runs immediately AFTER `TAA2:CS_TAA2_Resolve_dcad0c81_Wrapped` (`0x7b1e_86f0`).
/// Auto-discovers `rs5999` `space1` HDR UAVs (`slots 15..20`: `taa_output` + ping-pong `taa_history`)
/// and the unique pre-TAA HDR color SRV (`slots 0..14`, never appearing as a TAA UAV), then copies
/// pre-TAA HDR color directly into `taa_output` and `taa_history` ONLY on car mirror glass pixels
/// (`st.worklist`), eliminating temporal motion haze and passing-car wheel ghosting.
pub(crate) fn composite_after_taa(vk: &backend::VkBackend, cmd: VkCommandBuffer, pass: u32) -> bool {
    if ACTIVE.load(Ordering::Acquire) != MODE_ACTIVE {
        return false;
    }
    let Some(st) = state(vk) else {
        return false;
    };

    const HDR_UAV_DXGI: &[u32] = &[10, 26, 42]; // R16G16B16A16_FLOAT, R11G11B10_FLOAT, R32_UINT (RGB9E5)
    const HDR_SRV_DXGI: &[u32] = &[10, 26]; // R16G16B16A16_FLOAT, R11G11B10_FLOAT

    // 1. Collect HDR color UAV targets from rs5999 space1 UAV slots 15..20 (`taa_output` + `taa_history[cur]`).
    let mut targets: smallvec::SmallVec<[(u64, Arc<NativeImage>); 2]> = smallvec::SmallVec::new();
    for slot in 15u64..21 {
        if let Some(img) = crate::external::raw::image(pass, slot, HDR_UAV_DXGI, None)
            && img.desc.width >= 640
            && img.desc.height >= 360
            && !targets.iter().any(|(_, existing)| existing.image == img.image)
        {
            targets.push((slot, img));
        }
    }
    if targets.is_empty() {
        return false;
    }
    let dims = [targets[0].1.desc.width, targets[0].1.desc.height];
    let format = targets[0].1.desc.dxgi_format;
    targets.retain(|(_, im)| [im.desc.width, im.desc.height] == dims);

    // 2. Track all TAA UAV VkImages across frames so ping-pong `prev_history` is unambiguously
    //    distinguished from `pre_taa_color` (which is never a TAA2 UAV). Reset cleanly on resize
    //    or format change, and only latch when a unique HDR SRV candidate remains.
    let src_slot = {
        let mut probe = st.taa_probe.lock().unwrap_or_else(|e| e.into_inner());
        if probe.dims != dims || probe.format != format {
            *probe = TaaProbe { dims, format, ..TaaProbe::default() };
        }
        for (_, im) in &targets {
            if !probe.uav_images.contains(&im.image) {
                probe.uav_images.push(im.image);
                probe.src_slot = None;
            }
        }
        probe.frames_seen = probe.frames_seen.saturating_add(1);
        if probe.src_slot.is_none() {
            let mut candidates: smallvec::SmallVec<[(u64, u32); 4]> = smallvec::SmallVec::new();
            for slot in 0u64..15 {
                if let Some(im) = crate::external::raw::image(pass, slot, HDR_SRV_DXGI, Some(dims))
                    && !probe.uav_images.contains(&im.image)
                {
                    candidates.push((slot, im.desc.dxgi_format));
                }
            }
            if candidates.len() > 1 {
                let matching: smallvec::SmallVec<[(u64, u32); 4]> =
                    candidates.iter().copied().filter(|&(_, fmt)| fmt == format).collect();
                if matching.len() == 1 {
                    candidates = matching;
                }
            }
            if candidates.len() == 1 {
                probe.src_slot = Some(candidates[0].0);
            }
        }
        probe.src_slot
    };

    let Some(src_slot) = src_slot else {
        return false;
    };
    let Some(src_img) = crate::external::raw::image(pass, src_slot, HDR_SRV_DXGI, Some(dims)) else {
        return false;
    };

    let wl_va = st.worklist.device_address;
    let push = [wl_va as u32, (wl_va >> 32) as u32];
    let info = VkDispatchIndirect2Info {
        sType: VK_STRUCTURE_TYPE_DISPATCH_INDIRECT_2_INFO_KHR,
        pNext: std::ptr::null(),
        range: VkDeviceAddressRange {
            address: wl_va,
            size: 12,
        },
        flags: backend::TITLE_ADDRESS,
    };

    let pre = VkMemoryBarrier2::between(
        (VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT, VK_ACCESS_2_SHADER_WRITE_BIT),
        (
            VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT,
            VK_ACCESS_2_SHADER_READ_BIT
                | VK_ACCESS_2_SHADER_WRITE_BIT
                | VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT,
        ),
    );
    let post = VkMemoryBarrier2::between(
        (VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT, VK_ACCESS_2_SHADER_WRITE_BIT),
        (
            VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_ALL_GRAPHICS_BIT,
            VK_ACCESS_2_SHADER_READ_BIT | VK_ACCESS_2_SHADER_WRITE_BIT,
        ),
    );

    let mut wrote = 0u32;
    let log_first = !LOGGED_TAA.swap(true, Ordering::Relaxed);
    unsafe {
        vk.ctx.barriers(cmd, &[pre], &[], &[]);
    }
    for (_, dst_img) in &targets {
        if dst_img.image == src_img.image {
            continue;
        }
        let taa_pass = match dst_img.format_info.vk_format {
            VK_FORMAT_R16G16B16A16_SFLOAT => Some(&st.taa_rgba16f),
            VK_FORMAT_B10G11R11_UFLOAT_PACK32 => Some(&st.taa_r11f),
            VK_FORMAT_R32_UINT => Some(&st.taa_r32ui),
            _ => None,
        };
        let Some(taa_pass) = taa_pass else {
            continue;
        };
        let Ok(dst_view) = dst_img.typed_storage_view() else {
            continue;
        };
        unsafe {
            taa_pass.dispatch_indirect2(
                cmd,
                [src_img.default_view, dst_view],
                [],
                push,
                vk.fns.cmd_dispatch_indirect2,
                &info,
            );
        }
        sync::hold(cmd, (src_img.clone(), dst_img.clone()));
        wrote += 1;
    }
    if wrote > 0 {
        unsafe {
            vk.ctx.barriers(cmd, &[post], &[], &[]);
        }
    }
    if log_first {
        let dst_slots: smallvec::SmallVec<[u64; 2]> = targets.iter().map(|(s, _)| *s).collect();
        tracing::info!(
            "planar_mirror: PostTAA active! src=s{src_slot}({}x{} d{}/v{}) dst={dst_slots:?} wrote={wrote}",
            src_img.desc.width,
            src_img.desc.height,
            src_img.desc.dxgi_format,
            src_img.format_info.vk_format,
        );
    }
    wrote > 0
}
