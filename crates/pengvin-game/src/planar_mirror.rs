//! Drives the title's native planar reflection raster pipeline (`Render Phase 43`,
//! `CRenderPhaseMirrorReflection`) while inside a vehicle with true per-mirror optical virtual
//! cameras (center rearview + left side + right side), keeping interior bathroom mirrors untouched.
//!
//! Thread-safe architecture (retail `1.0.2.1`):
//! - `Phase 43` GBuffer (`FUN_14329c030`, worker thread W) and `c_15af3c0` mirror lighting
//!   (`eb040`, `defer`, `transp`, `sky`, `finalize`, main render thread 0) record concurrently on
//!   two CPU threads and execute sequentially on the GPU queue.
//! - Therefore, ALL per-frame multi-tile geometry (`FramePlan`) is computed ONCE on the update
//!   thread inside `hk_mirror_scan`, double-buffered by `uidx = DAT_14a210d10`, and read immutably
//!   by both Thread W and Thread 0 via `ridx = DAT_14a210d14`.
//! - Each render thread ONLY mutates its OWN private `0x730`-byte `grcViewport` slot
//!   (`phase_ptr + 0x7b0 + *(u8*)(tls + 0x1294) * 0x730`) and restores it before returning.
//! - Thread W (`hk_phase43_draw`) NEVER touches `DAT_147658660`, `_DAT_1476589e0/f0`, or
//!   `DAT_148fcf800`; it only rasterizes active tiles into disjoint 16-px-aligned GBuffer regions
//!   while `dl` is live and restores `dl` immediately.
//! - Thread 0 (`hk_mirror_eb040`, `hk_mirror_defer`, `hk_mirror_finalize`) runs `eb040` for all
//!   active tiles inside `hk_mirror_eb040` and immediately restores `DAT_148fcf800 + 0x148` before
//!   main-camera lighting/SSS runs; then lights Tile 0 via stock `ee950/eea00/eecd0` and extra
//!   tiles inside `hk_mirror_finalize`, blits active tiles into `mirror_atlas` (`1232x624`),
//!   restores all state, skips mirror TAA, and commits to `Step::Missed`.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use pengvin_core::gpu::planar_mirror::{Ask, LiveMirror, read_live, read_probe_count};
use pengvin_loader::detour;

pub type Record = fn(&Ask) -> bool;

// Hook sites (retail 1.0.2.1)
const SCAN_CALL_RVA: usize = 0x133_7b79;
const SCAN_CALL_BYTES: [u8; 5] = [0xe8, 0xe2, 0xbe, 0xb0, 0xff]; // call FUN_140e43a60
const SCAN_TARGET_RVA: usize = 0x0e4_3a60;

const FINALIZE_CALL_RVA: usize = 0x15b_621b;
const FINALIZE_CALL_BYTES: [u8; 5] = [0xe8, 0xe0, 0x8a, 0x03, 0x01]; // call FUN_1425eed00
const FINALIZE_TARGET_RVA: usize = 0x25e_ed00;

const PHASE43_DRAW_CALL_RVA: usize = 0x329_c0cc;
const PHASE43_DRAW_CALL_BYTES: [u8; 5] = [0xe8, 0x2f, 0x00, 0x00, 0x00]; // call FUN_14329c100
const PHASE43_DRAW_TARGET_RVA: usize = 0x329_c100;

const MIRROR_EB040_CALL_RVA: usize = 0x15b_5537;
const MIRROR_EB040_CALL_BYTES: [u8; 5] = [0xe8, 0x04, 0x5b, 0x03, 0x01]; // call FUN_1425eb040
const MIRROR_EB040_TARGET_RVA: usize = 0x25e_b040;

const MIRROR_DEFER_CALL_RVA: usize = 0x15b_620c;
const MIRROR_DEFER_CALL_BYTES: [u8; 5] = [0xe8, 0x3f, 0x87, 0x03, 0x01]; // call FUN_1425ee950
const MIRROR_DEFER_TARGET_RVA: usize = 0x25e_e950;

const MIRROR_TRANSP_CALL_RVA: usize = 0x15b_6211;
const MIRROR_TRANSP_CALL_BYTES: [u8; 5] = [0xe8, 0xea, 0x87, 0x03, 0x01]; // call FUN_1425eea00
const MIRROR_TRANSP_TARGET_RVA: usize = 0x25e_ea00;

const MIRROR_SKY_TARGET_RVA: usize = 0x25e_ecd0;

const PORTAL_PREPASS_CALL1_RVA: usize = 0x25e_6cb6; // inside FUN_1425e6c90
const PORTAL_PREPASS_CALL1_BYTES: [u8; 5] = [0xe8, 0x35, 0xfe, 0xff, 0xff];
const PORTAL_PREPASS_CALL2_RVA: usize = 0x25e_e934; // inside FUN_1425ee930
const PORTAL_PREPASS_CALL2_BYTES: [u8; 5] = [0xe8, 0xb7, 0x81, 0xff, 0xff];
const PORTAL_PREPASS_TARGET_RVA: usize = 0x25e_6af0;

const MIRROR_NEAR_CALL_RVA: usize = 0x133_7448;
const MIRROR_NEAR_CALL_BYTES: [u8; 5] = [0xe8, 0x23, 0x87, 0x64, 0xff];
const MIRROR_NEAR_TARGET_RVA: usize = 0x097_fb70;

const MIRROR_HAIR_CALL_RVA: usize = 0x329_c1d0; // inside FUN_14329c100: call FUN_14329ceb0
const MIRROR_HAIR_CALL_BYTES: [u8; 5] = [0xe8, 0xdb, 0x0c, 0x00, 0x00];
const MIRROR_HAIR_TARGET_RVA: usize = 0x329_ceb0;

const PHASE43_DEPTH_CLEAR_CALL_RVA: usize = 0x25e_6dd9; // inside FUN_1425e6c90: call thunk_FUN_1401209b0
const PHASE43_DEPTH_CLEAR_CALL_BYTES: [u8; 5] = [0xe8, 0x52, 0x8a, 0xb3, 0xfd];
const PHASE43_DEPTH_CLEAR_TARGET_RVA: usize = 0x011_f830;

const DRAW_BUCKET_TARGET_RVA: usize = 0x4ff_4760; // FUN_144ff4760(bucket, ...)
// All 12 `call FUN_144ff4760` sites inside Phase 43 GBuffer (FUN_14329c100) and Transp (FUN_14329d1a0).
const PHASE43_DRAW_BUCKET_SITES: [(usize, [u8; 5]); 12] = [
    (0x329_c4b0, [0xe8, 0xab, 0x82, 0xd5, 0x01]),
    (0x329_c56e, [0xe8, 0xed, 0x81, 0xd5, 0x01]),
    (0x329_c62b, [0xe8, 0x30, 0x81, 0xd5, 0x01]),
    (0x329_c6eb, [0xe8, 0x70, 0x80, 0xd5, 0x01]),
    (0x329_c7a2, [0xe8, 0xb9, 0x7f, 0xd5, 0x01]),
    (0x329_c858, [0xe8, 0x03, 0x7f, 0xd5, 0x01]),
    (0x329_ca1f, [0xe8, 0x3c, 0x7d, 0xd5, 0x01]),
    (0x329_ca74, [0xe8, 0xe7, 0x7c, 0xd5, 0x01]),
    (0x329_cac9, [0xe8, 0x92, 0x7c, 0xd5, 0x01]),
    (0x329_d2dc, [0xe8, 0x7f, 0x74, 0xd5, 0x01]),
    (0x329_d363, [0xe8, 0xf8, 0x73, 0xd5, 0x01]),
    (0x329_d3f9, [0xe8, 0x62, 0x73, 0xd5, 0x01]),
];

// Callable engine functions (retail 1.0.2.1, verified via objdump + teardown C)
const DRAW_PASS_SETUP_VIEW_RVA: usize = 0x036_9b20; // DrawPass_SetupViewConstants(vp, phase_id, flag)
const APPLY_RENDER_TABLE_RVA: usize = 0x04d_5880; // eng_render_4d5880(ctx, table_idx)
const DRAW_CORONAS_RVA: usize = 0x04e_1710; // RenderPass_SetupViewAndDrawWithOptionalUpload(pass, upload)
const BIND_CORONA_VIEWS_RVA: usize = 0x04e_1730; // Render_BindViewsAndUploadBuffer(mode)
const GET_MIRROR_DIMS_RVA: usize = 0x07b_4cb0; // FUN_1407b4cb0(*mut [u32; 2])
const GET_MIRROR_VP_RVA: usize = 0x0b6_aec0; // FUN_140b6aec0() -> calling thread's private grcViewport*
const BUILD_MIRROR_CB_RVA: usize = 0x0ff_ea20; // FUN_140ffea20(*mut [u8; 0x200])
const VP_SET_CAM_RVA: usize = 0x249_31b0; // FUN_1424931b0(vp, cam_mtx, prev_cam_mtx)
const GET_MIRROR_DEPTH_DSV_RVA: usize = 0x25e_73f0; // GetGlobal_DAT_147658648_25e73f0() -> read-only mirror DSV
const THREAD_SLOT_FLAG_SAVE_RVA: usize = 0x25e_8230; // ThreadSlotFlag_SaveAndSet(*mut u8)
const THREAD_SLOT_FLAG_SET_RVA: usize = 0x25e_8330; // ThreadSlotFlag_Set(u8)
const UPLOAD_TILE_CB_RVA: usize = 0x25e_83d0; // FUN_1425e83d0()
const PUSH_MIRROR_VIEW_RVA: usize = 0x329_8510; // FUN_143298510(*mut usize, usize)
const COMPUTE_RAY_RECON_RVA: usize = 0x329_d0a0; // FUN_14329d0a0(cam_mtx, proj_p1, r0, r1, r2)
const GET_BUF_SLOT_RVA: usize = 0x4e6_cf90; // FUN_144e6cf90(cb_table) -> u64
const SET_PASS_MODE_RVA: usize = 0x4ed_7e40; // FUN_144ed7e40(4)
const RESET_RENDER_STATE_RVA: usize = 0x4fc_6c00; // FUN_144fc6c00()
const SET_ACTIVE_VP_RVA: usize = 0x500_3ee0; // FUN_145003ee0(vp)
const GET_WORLD_AABB_STATIC_RVA: usize = 0x4e9_a390; // FUN_144e9a390(ent, out_aabb) -> ent+0x100/0x110
const GET_WORLD_AABB_DEFAULT_RVA: usize = 0x4f2_b110; // CEntity_vf71_Bounds_GetWorldAabb
const GET_LOCAL_AABB_DEFAULT_RVA: usize = 0x4f2_b260; // CEntity_vf70_Bounds_CopyFromField20
const GET_LOCAL_AABB_COMP_RVA: usize = 0x4f2_b280; // Class_291dd2f1_vf70_Bounds_GetFromComponentOrDefault
const VP_SET_PERSP_RVA: usize = 0x51d_15d0; // FUN_1451d15d0(vp, fovy, aspect, near, far, 0)
const VP_SET_RECT_RVA: usize = 0x51d_1b40; // FUN_1451d1b40(vp, &[f32; 8])
const BIND_RENDER_TARGETS_RVA: usize = 0x52b_8c20; // GfxCtx_BindRenderTargetsWithThreeFlagsAndDepthMode
const VP_SET_SHEAR_RVA: usize = 0x540_f340; // FUN_14540f340(vp, shear_x, shear_y)
const SET_NEAR_FAR_RVA: usize = 0x543_2030; // FUN_145432030(vp, near, far)
const GET_MIRROR_RAW_HDR_RVA: usize = 0x5b6_8e80; // Global_GetValue_5b68e80() -> mirror_raw_hdr RT

// Planar mirror engine globals (retail 1.0.2.1)
const MIRROR_STATE_RVA: usize = 0x68b_91b0;
const MIRROR_OPACITY_RVA: usize = 0x68b_ec80;
const MIRROR_FLAGS_RVA: usize = 0x753_11d0;
const MIRROR_STRUCT_RVA: usize = 0x765_84a0;
const MIRROR_RENDER_BUF_BASE_RVA: usize = 0x765_8660;
const MIRROR_RENDER_STRIDE: usize = 0x180;
const MIRROR_RAW_HDR_RT_RVA: usize = 0x765_85e8;
const MIRROR_RENDER_ACTIVE_RVA: usize = 0x765_8971;
const MIRROR_CUR_VP_RECT_RVA: usize = 0x765_89e0; // _DAT_1476589e0 (read by FUN_140ffea20!)
const MIRROR_PREV_VP_RECT_RVA: usize = 0x765_89f0; // _DAT_1476589f0 (read by FUN_140ffea20!)
const MIRROR_PHASE_PTR_RVA: usize = 0x852_7e38; // DAT_148527e38 (CRenderPhaseMirrorReflection*)
const GLOBAL_LIGHTING_CB_RVA: usize = 0x8fc_f800; // DAT_148fcf800 (mirror CB slice at +0x148, len 0x1ec)
const CORONA_ARRAY_PTR_RVA: usize = 0x916_4078; // DAT_149164078 (corona array ptr, stride 0x50)
const CORONA_COUNT_RVA: usize = 0x916_4080; // DAT_149164080 (i32 active corona count)
const CORONA_STRIDE: usize = 0x50;
const MIRROR_CB_OFFSET: u64 = 0x148;
const UPDATE_BUF_IDX_RVA: usize = 0xa21_0d10; // DAT_14a210d10 (i32)
const RENDER_BUF_IDX_RVA: usize = 0xa21_0d14; // DAT_14a210d14 (i32)

// TLS / graphics context (retail 1.0.2.1)
const CRT_TLS_INDEX_RVA: usize = 0x6e0_8b2c;
const TLS_GFX_CONTEXT_OFF: usize = 0x12a8;
const CONTEXT_LIST_OFF: usize = 0x127c8;
const CAM_WORLD_POS_RVA: usize = 0xa02_cf70;
const MAX_TLS_INDEX: usize = 64;

// Player / vehicle lookup globals (retail 1.0.2.1)
const LOCAL_PLAYER_RVA: usize = 0xab5_6e38;
const PED_COMP_STRIDE_RVA: usize = 0xabb_eecc;
const PED_COMP_MAP_RVA: usize = 0xabb_eed8;
const PED_COMP_POOLS_RVA: usize = 0xabb_eee8;
const MIN_IMAGE_SIZE: usize = PED_COMP_POOLS_RVA + 8;
const PED_COMP_VEH_ALT: usize = 0x46;
const PED_COMP_VEHICLE: usize = 0x47;
const PED_IN_VEHICLE_BIT: u32 = 0x20;
const ENTITY_TYPE_VEHICLE: u8 = 2;
const ENTITY_TYPE_PED: u8 = 3;
const INVALID_HANDLE_IDX: u32 = 0x0001_ffff;

const ENT_RIGHT_OFF: usize = 0x40;
const ENT_FWD_OFF: usize = 0x50;
const ENT_UP_OFF: usize = 0x60;
const ENT_POS_OFF: usize = 0x70;
const SECTOR_SIZE_M: f32 = 32.0;

const SYNTHETIC_HASH: i64 = 0x504d_4952_0000_0001_i64;
const MIRROR_FAR_Z: f32 = 650.0;
const VP_STRUCT_BYTES: usize = 0x730;
const ATLAS_MAX_W: u32 = 1232;
const ATLAS_MAX_H: u32 = 624;

fn mirror_far_z() -> f32 {
    MIRROR_FAR_Z
}

// Disjoint 16-px-aligned regions inside both mirror_raw_hdr and mirror_atlas (up to 1232x624)
// with a 16-px gutter between tiles — ~1.6x linear (~2.6x area) supersampling on 1440p car mirrors:
//   Tile 0 (Center rearview): 640x256 at (0, 0)
//   Tile 1 (Left side):       576x304 at (656, 0)
//   Tile 2 (Right side):      576x304 at (0, 320)
// Automatically scales down into 16-px-aligned regions when mirror_raw_hdr is smaller than 1232x624.
const TILE_DIMS: [[u32; 2]; 3] = [[640, 256], [576, 304], [576, 304]];
const TILE_ATLAS_POS: [[u32; 2]; 3] = [[0, 0], [656, 0], [0, 320]];
const ENTITY_TYPE_BATCH: u8 = 12; // CEntityBatch (instanced foliage/shrub/prop clusters)
const ENTITY_TYPE_GRASS: u8 = 13; // CGrassBatch (ground grass blades)
const ENTITY_BATCH_MAX_DIST: f32 = 160.0;
const GRASS_BATCH_MAX_DIST: f32 = 60.0;

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct AlignedAabb([[f32; 4]; 2]);

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct AlignedMat4([f32; 16]);

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct AlignedVec4([f32; 4]);

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct AlignedDrawEntry([u8; 32]);

#[repr(C, align(16))]
struct AlignedBucket([u8; 0x30]);

fn compute_tile_layout(raw_w: u32, raw_h: u32) -> Option<([[u32; 2]; 3], [[u32; 2]; 3])> {
    let lim_w = raw_w.min(ATLAS_MAX_W);
    let lim_h = raw_h.min(ATLAS_MAX_H);
    if lim_w < 128 || lim_h < 96 {
        return None;
    }
    if lim_w >= ATLAS_MAX_W && lim_h >= ATLAS_MAX_H {
        return Some((TILE_DIMS, TILE_ATLAS_POS));
    }
    let scale = (lim_w as f32 / ATLAS_MAX_W as f32).min(lim_h as f32 / ATLAS_MAX_H as f32);
    let gutter = if lim_w >= 256 && lim_h >= 192 { 16 } else { 0 };
    let align16 = |v: u32| (v & !15).max(32);

    let mut t0w = align16((TILE_DIMS[0][0] as f32 * scale) as u32);
    let mut t1w = align16((TILE_DIMS[1][0] as f32 * scale) as u32);
    if t0w + gutter + t1w > lim_w {
        let avail = lim_w.saturating_sub(gutter) & !15;
        if avail < 64 {
            return None;
        }
        t0w = ((avail * 640 / 1216) & !15).max(32);
        t1w = (avail.saturating_sub(t0w) & !15).max(32);
    }

    let mut t0h = align16((TILE_DIMS[0][1] as f32 * scale) as u32);
    let mut t1h = align16((TILE_DIMS[1][1] as f32 * scale) as u32);
    let mut t2h = align16((TILE_DIMS[2][1] as f32 * scale) as u32);
    let top_h = t0h.max(t1h);
    if top_h + gutter + t2h > lim_h {
        let avail = lim_h.saturating_sub(gutter) & !15;
        if avail < 64 {
            return None;
        }
        let half = (avail / 2) & !15;
        t1h = half.max(32);
        t0h = t0h.min(t1h).max(32);
        t2h = (avail.saturating_sub(t1h) & !15).max(32);
    }

    let t2w = t1w.min(lim_w & !15).max(32);
    let x1 = t0w + gutter;
    let y2 = t0h.max(t1h) + gutter;
    if x1 + t1w > lim_w || y2 + t2h > lim_h || t0w > lim_w || t2w > lim_w {
        return None;
    }
    Some(([[t0w, t0h], [t1w, t1h], [t2w, t2h]], [[0, 0], [x1, 0], [0, y2]]))
}

#[repr(C, align(32))]
struct MirrorCbBuf([u8; 0x200]);

#[derive(Clone, Copy, Default)]
struct VehFrame {
    right: [f32; 3],
    fwd: [f32; 3],
    up: [f32; 3],
    veh_pos: [f32; 3],
    cam_pos: [f32; 3],
    veh_pos_rel: [f32; 3],
}

#[derive(Clone, Copy)]
struct TrackedMirror {
    has_live: bool,
    stale_frames: u32,
    pos: [f32; 3],
    nrm: [f32; 3],
    u_min: f32,
    u_max: f32,
    v_min: f32,
    v_max: f32,
}

impl TrackedMirror {
    const fn default_for(idx: usize) -> Self {
        match idx {
            0 => Self {
                has_live: false,
                stale_frames: 99,
                pos: [0.00, 0.58, 0.68],
                nrm: [-0.28, -0.96, 0.00],
                u_min: -0.20,
                u_max: 0.20,
                v_min: -0.08,
                v_max: 0.06,
            },
            1 => Self {
                has_live: false,
                stale_frames: 99,
                pos: [-0.94, 0.58, 0.51],
                nrm: [0.35, -0.93, 0.08],
                u_min: -0.10,
                u_max: 0.16,
                v_min: -0.10,
                v_max: 0.06,
            },
            _ => Self {
                has_live: false,
                stale_frames: 99,
                pos: [0.94, 0.58, 0.51],
                nrm: [-0.35, -0.93, 0.08],
                u_min: -0.16,
                u_max: 0.10,
                v_min: -0.10,
                v_max: 0.06,
            },
        }
    }
}

struct MirrorTracker {
    veh_ptr: usize,
    frames_in_veh: u32,
    was_in_cabin: bool,
    wake_frames: u32,
    mirrors: [TrackedMirror; 3],
}

impl MirrorTracker {
    const fn new() -> Self {
        Self {
            veh_ptr: 0,
            frames_in_veh: 0,
            was_in_cabin: false,
            wake_frames: 0,
            mirrors: [
                TrackedMirror::default_for(0),
                TrackedMirror::default_for(1),
                TrackedMirror::default_for(2),
            ],
        }
    }

    fn update(&mut self, veh_ptr: usize, in_cabin: bool, live: &[LiveMirror; 3], probe_count: u32) -> ([TrackedMirror; 3], u32) {
        if veh_ptr != self.veh_ptr {
            self.veh_ptr = veh_ptr;
            self.frames_in_veh = 0;
            self.was_in_cabin = false;
            self.wake_frames = 0;
            self.mirrors = [
                TrackedMirror::default_for(0),
                TrackedMirror::default_for(1),
                TrackedMirror::default_for(2),
            ];
        }
        self.frames_in_veh = self.frames_in_veh.saturating_add(1);

        // Instant Frame-0 wakeup on entering cabin (e.g. 3rd-person -> 1st-person cut), plus
        // automatic GPU-verified wakeup whenever ProbeOnly detects >=128 car mirror pixels.
        if (in_cabin && !self.was_in_cabin) || probe_count >= 128 {
            self.wake_frames = self.wake_frames.max(8);
        }
        self.was_in_cabin = in_cabin;

        let mut active_mask = 0u32;
        if self.frames_in_veh <= 6 || self.wake_frames > 0 {
            self.wake_frames = self.wake_frames.saturating_sub(1);
            active_mask |= if in_cabin { 1u32 | 2u32 } else { 1u32 };
        }
        for i in 0..3 {
            let m = &mut self.mirrors[i];
            let lm = &live[i];
            if lm.count >= 128 && let Some(n) = norm3(lm.nrm) {
                let first = !m.has_live;
                let a = if first { 1.0 } else { 0.35 };
                for c in 0..3 {
                    m.pos[c] = m.pos[c] + (lm.pos[c] - m.pos[c]) * a;
                    m.nrm[c] = m.nrm[c] + (n[c] - m.nrm[c]) * a;
                }
                if let Some(nn) = norm3(m.nrm) {
                    m.nrm = nn;
                }
                if lm.u_max > lm.u_min + 0.02
                    && lm.v_max > lm.v_min + 0.01
                    && lm.u_min.is_finite()
                    && lm.u_max.is_finite()
                    && lm.v_min.is_finite()
                    && lm.v_max.is_finite()
                {
                    if first {
                        m.u_min = lm.u_min;
                        m.u_max = lm.u_max;
                        m.v_min = lm.v_min;
                        m.v_max = lm.v_max;
                    } else {
                        m.u_min = if lm.u_min < m.u_min { lm.u_min } else { m.u_min + (lm.u_min - m.u_min) * 0.15 };
                        m.u_max = if lm.u_max > m.u_max { lm.u_max } else { m.u_max + (lm.u_max - m.u_max) * 0.15 };
                        m.v_min = if lm.v_min < m.v_min { lm.v_min } else { m.v_min + (lm.v_min - m.v_min) * 0.15 };
                        m.v_max = if lm.v_max > m.v_max { lm.v_max } else { m.v_max + (lm.v_max - m.v_max) * 0.15 };
                    }
                }
                m.has_live = true;
                m.stale_frames = 0;
                active_mask |= 1u32 << i;
            } else {
                m.stale_frames = m.stale_frames.saturating_add(1);
                if m.has_live && m.stale_frames <= 15 {
                    active_mask |= 1u32 << i;
                }
            }
        }
        (self.mirrors, active_mask)
    }
}

#[derive(Clone, Copy, Default)]
struct TileGeom {
    e_virt: [f32; 3],
    p_world: [f32; 3],
    n_world: [f32; 3],
    u0: f32,
    u1: f32,
    v0: f32,
    v1: f32,
    near_z: f32,
    far_z: f32,
    vx: u32,
    vy: u32,
    tw: u32,
    th: u32,
}

/// Immutable per-frame multi-tile plan written ONCE on the update thread (`uidx`) and read
/// lock-free / race-free by both `Phase 43` GBuffer worker thread W and `c_15af3c0` render thread 0 (`ridx`).
#[derive(Clone, Copy, Default)]
struct FramePlan {
    valid: bool,
    vf: VehFrame,
    active_mask: u32,
    skip_ent: usize,
    tiles: [TileGeom; 3],
}

/// Thread-0-only state carried from `hk_mirror_defer` (`c_15af3c0.c:6277`) to `hk_mirror_finalize`
/// (`c_15af3c0.c:6280`), which execute back-to-back on the SAME main render thread.
struct DeferState {
    armed: bool,
    ridx: usize,
    first_tile: usize,
    plan: FramePlan,
    my_vp: usize,
    mvp_first: [f32; 16],
    orig_vp: [u8; VP_STRUCT_BYTES],
    orig_slot: [u8; MIRROR_RENDER_STRIDE],
    orig_cur_vp: [f32; 4],
    orig_prev_vp: [f32; 4],
    orig_cb: [u8; 0x1ec],
}

impl DeferState {
    fn new() -> Self {
        Self {
            armed: false,
            ridx: 0,
            first_tile: 0,
            plan: FramePlan::default(),
            my_vp: 0,
            mvp_first: [0.0; 16],
            orig_vp: [0; VP_STRUCT_BYTES],
            orig_slot: [0; MIRROR_RENDER_STRIDE],
            orig_cur_vp: [0.0; 4],
            orig_prev_vp: [0.0; 4],
            orig_cb: [0; 0x1ec],
        }
    }
}

#[derive(Clone, Copy, Default)]
struct TileFrustumCull {
    eye: [f32; 3],
    z_axis: [f32; 3],
    near_z: f32,
    far_z: f32,
    // 4 outward-pointing side plane normals through `eye`: dot(P - eye, n) <= 0 is inside.
    n_left: [f32; 3],
    n_right: [f32; 3],
    n_bot: [f32; 3],
    n_top: [f32; 3],
}

impl TileFrustumCull {
    fn from_tile(vf: &VehFrame, tg: &TileGeom) -> Self {
        let x = [-vf.right[0], -vf.right[1], -vf.right[2]];
        let y = vf.up;
        let z = [-vf.fwd[0], -vf.fwd[1], -vf.fwd[2]];
        // Add small angular margin on top of tile's padded bounds so zero edge geometry can clip.
        let u0 = tg.u0 - 0.02;
        let u1 = tg.u1 + 0.02;
        let v0 = tg.v0 - 0.02;
        let v1 = tg.v1 + 0.02;
        let unit = |v: [f32; 3]| -> [f32; 3] {
            let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            if l > 1e-6 { [v[0] / l, v[1] / l, v[2] / l] } else { v }
        };
        let n_left = unit([u0 * z[0] - x[0], u0 * z[1] - x[1], u0 * z[2] - x[2]]);
        let n_right = unit([x[0] - u1 * z[0], x[1] - u1 * z[1], x[2] - u1 * z[2]]);
        let n_bot = unit([v0 * z[0] - y[0], v0 * z[1] - y[1], v0 * z[2] - y[2]]);
        let n_top = unit([y[0] - v1 * z[0], y[1] - v1 * z[1], y[2] - v1 * z[2]]);
        Self {
            eye: tg.e_virt,
            z_axis: z,
            near_z: (tg.near_z - 0.15).max(0.05),
            far_z: tg.far_z + 2.0,
            n_left,
            n_right,
            n_bot,
            n_top,
        }
    }

    fn sphere_visible(&self, center: [f32; 3], radius: f32) -> bool {
        let d = sub3(center, self.eye);
        let z = dot3(d, self.z_axis);
        if z + radius < self.near_z || z - radius > self.far_z {
            return false;
        }
        !(dot3(d, self.n_left) > radius
            || dot3(d, self.n_right) > radius
            || dot3(d, self.n_bot) > radius
            || dot3(d, self.n_top) > radius)
    }
}

const CULL_CACHE_SIZE: usize = 8192;
const CULL_CACHE_MASK: usize = CULL_CACHE_SIZE - 1;

/// Per-thread generation-stamped visibility cache across all active mirror tiles within a frame.
/// Fetches each `CEntity*` world AABB at most once per frame across all tiles and two-pass buckets.
struct TileCullSession {
    active: bool,
    active_mask: u32,
    cur_tile: usize,
    skip_ent: usize,
    tiles: [TileFrustumCull; 3],
    epoch: u32,
    entries: Vec<(usize, u32, u8)>,
}

impl TileCullSession {
    fn new() -> Self {
        Self {
            active: false,
            active_mask: 0,
            cur_tile: 0,
            skip_ent: 0,
            tiles: [TileFrustumCull::default(); 3],
            epoch: 0,
            entries: vec![(0, 0, 0); CULL_CACHE_SIZE],
        }
    }

    fn begin_frame(&mut self, plan: &FramePlan) {
        self.active = false;
        self.active_mask = plan.active_mask & 7;
        self.skip_ent = plan.skip_ent;
        for k in 0..3 {
            if (self.active_mask & (1u32 << k)) != 0 {
                self.tiles[k] = TileFrustumCull::from_tile(&plan.vf, &plan.tiles[k]);
            } else {
                self.tiles[k] = TileFrustumCull::default();
            }
        }
        self.epoch = self.epoch.wrapping_add(1);
        if self.epoch == 0 {
            self.entries.fill((0, 0, 0));
            self.epoch = 1;
        }
    }

    fn set_tile(&mut self, tile: usize) {
        self.cur_tile = tile;
        self.active = tile < 3 && (self.active_mask & (1u32 << tile)) != 0;
    }

    fn clear_tile(&mut self) {
        self.active = false;
    }

    #[inline]
    fn hash_ent(ent: usize) -> usize {
        ((ent >> 4).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 51) & CULL_CACHE_MASK
    }

    unsafe fn entity_visible(&mut self, base: usize, ent: usize) -> bool {
        let bit = 1u8 << self.cur_tile;
        let idx = Self::hash_ent(ent);
        let epoch = self.epoch;
        for probe in 0..4 {
            let slot = self.entries[(idx + probe) & CULL_CACHE_MASK];
            if slot.1 == epoch && slot.0 == ent {
                return (slot.2 & bit) != 0;
            }
            if slot.1 != epoch {
                let mask = unsafe { self.compute_mask(base, ent) };
                self.entries[(idx + probe) & CULL_CACHE_MASK] = (ent, epoch, mask);
                return (mask & bit) != 0;
            }
        }
        let mask = unsafe { self.compute_mask(base, ent) };
        self.entries[idx] = (ent, epoch, mask);
        (mask & bit) != 0
    }

    unsafe fn compute_mask(&self, base: usize, ent: usize) -> u8 {
        let Some((wc, raw_we, ent_type)) = (unsafe { entity_world_bounds(base, ent) }) else {
            return self.active_mask as u8;
        };
        let mut mask = 0u8;
        for k in 0..3 {
            if (self.active_mask & (1u32 << k)) != 0
                && bounds_visible_in_tile(wc, raw_we, ent_type, &self.tiles[k])
            {
                mask |= 1u8 << k;
            }
        }
        mask
    }
}

thread_local! {
    static DEFER_STATE: RefCell<DeferState> = RefCell::new(DeferState::new());
    static CULL_SESSION: RefCell<TileCullSession> = RefCell::new(TileCullSession::new());
    static SCRATCH_ENTRIES: RefCell<Vec<AlignedDrawEntry>> = RefCell::new(Vec::with_capacity(2048));
    static SCRATCH_CORONAS: RefCell<Vec<u16>> = RefCell::new(Vec::with_capacity(512));
}

static BASE: AtomicUsize = AtomicUsize::new(0);
static RECORD: OnceLock<Record> = OnceLock::new();
static OUR_ACTIVE: AtomicBool = AtomicBool::new(false);
static OUR_PROBE_ONLY: AtomicBool = AtomicBool::new(false);
static OWNED_EXTERIOR_BIT: AtomicBool = AtomicBool::new(false);
static LOGGED_ENTER: AtomicBool = AtomicBool::new(false);
static LOGGED_CORONAS: AtomicBool = AtomicBool::new(false);

static TRACKER: Mutex<MirrorTracker> = Mutex::new(MirrorTracker::new());
static FRAME_PLANS: OnceLock<Mutex<[FramePlan; 2]>> = OnceLock::new();

fn frame_plans() -> &'static Mutex<[FramePlan; 2]> {
    FRAME_PLANS.get_or_init(|| Mutex::new([FramePlan::default(); 2]))
}

fn ptr_ok(at: usize) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 3) == 0
}

unsafe fn read_val<T: Copy>(addr: usize) -> Option<T> {
    if addr < 0x1_0000 || (addr >> 47) != 0 {
        return None;
    }
    Some(unsafe { (addr as *const T).read_unaligned() })
}

fn norm3(v: [f32; 3]) -> Option<[f32; 3]> {
    if !v.iter().all(|x| x.is_finite()) {
        return None;
    }
    let len2 = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    if len2 < 1e-8 {
        return None;
    }
    let inv = 1.0 / len2.sqrt();
    Some([v[0] * inv, v[1] * inv, v[2] * inv])
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn mul_mat4_col(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    let mut out = [0.0f32; 16];
    for col in 0..4 {
        let bx = b[col * 4];
        let by = b[col * 4 + 1];
        let bz = b[col * 4 + 2];
        let bw = b[col * 4 + 3];
        for row in 0..4 {
            out[col * 4 + row] = a[row] * bx + a[4 + row] * by + a[8 + row] * bz + a[12 + row] * bw;
        }
    }
    out
}

unsafe fn ped_comp(base: usize, handle: u32, comp_id: usize) -> Option<usize> {
    if handle & 0x003e_0000 != 0x0006_0000 {
        return None;
    }
    let idx = (handle & INVALID_HANDLE_IDX) as usize;
    if idx == INVALID_HANDLE_IDX as usize {
        return None;
    }
    let stride = unsafe { read_val::<u32>(base + PED_COMP_STRIDE_RVA)? } as usize;
    let map = unsafe { read_val::<usize>(base + PED_COMP_MAP_RVA)? };
    let pools = unsafe { read_val::<usize>(base + PED_COMP_POOLS_RVA)? };
    if !(1..=512).contains(&stride) || comp_id >= stride || map < 0x1_0000 || (map & 1) != 0 || !ptr_ok(pools) {
        return None;
    }
    let slot = unsafe { read_val::<u16>(map + 2 * (idx * stride + comp_id))? };
    if slot == 0xffff {
        return None;
    }
    let pool = unsafe { read_val::<usize>(pools + comp_id * 16)? };
    let size = unsafe { read_val::<usize>(pools + comp_id * 16 + 8)? };
    if !ptr_ok(pool) || !(1..=0x4_0000).contains(&size) {
        return None;
    }
    let comp = pool.checked_add(usize::from(slot).checked_mul(size)?)?;
    ptr_ok(comp).then_some(comp)
}

unsafe fn is_vehicle(raw: usize) -> Option<usize> {
    let veh = raw & !0x0f;
    if ptr_ok(veh) && unsafe { read_val::<u8>(veh + 0x30) } == Some(ENTITY_TYPE_VEHICLE) {
        Some(veh)
    } else {
        None
    }
}

unsafe fn player_vehicle(base: usize) -> Option<(usize, usize)> {
    let player = unsafe { read_val::<usize>(base + LOCAL_PLAYER_RVA)? };
    if !ptr_ok(player) || unsafe { read_val::<u8>(player + 0x30)? } != ENTITY_TYPE_PED {
        return None;
    }
    let handle = unsafe { read_val::<u32>(player + 0x9c)? };
    if let Some(comp) = unsafe { ped_comp(base, handle, PED_COMP_VEHICLE) }
        && unsafe { read_val::<u32>(comp + 0x10) }.is_some_and(|f| f & PED_IN_VEHICLE_BIT != 0)
        && let Some(veh) = unsafe { read_val::<usize>(comp + 0x898).and_then(|r| is_vehicle(r)) }
    {
        return Some((player, veh));
    }
    if let Some(comp) = unsafe { ped_comp(base, handle, PED_COMP_VEH_ALT) }
        && unsafe { read_val::<u8>(comp + 0xdb2) }.is_some_and(|b| b & 1 != 0)
        && let Some(veh) = unsafe { read_val::<usize>(comp + 0xda0).and_then(|r| is_vehicle(r)) }
    {
        return Some((player, veh));
    }
    None
}

unsafe fn read_packed_world_pos(addr: usize) -> Option<[f32; 3]> {
    let xyz = unsafe { read_val::<[f32; 3]>(addr)? };
    let sec = unsafe { read_val::<[i16; 2]>(addr + 12)? };
    if !xyz.iter().all(|x| x.is_finite()) {
        return None;
    }
    Some([
        xyz[0] + f32::from(sec[0]) * SECTOR_SIZE_M,
        xyz[1] + f32::from(sec[1]) * SECTOR_SIZE_M,
        xyz[2],
    ])
}

#[cfg(target_arch = "x86_64")]
unsafe fn current_tls(base: usize) -> usize {
    let teb_tls: usize;
    unsafe {
        std::arch::asm!("mov {}, gs:[0x58]", out(reg) teb_tls, options(nostack, readonly, preserves_flags));
    }
    if !ptr_ok(teb_tls) {
        return 0;
    }
    let idx = unsafe { *((base + CRT_TLS_INDEX_RVA) as *const u32) } as usize;
    if idx >= MAX_TLS_INDEX {
        return 0;
    }
    unsafe { *((teb_tls + idx * 8) as *const usize) }
}

unsafe fn active_ctx_and_list(base: usize) -> Option<(usize, usize)> {
    let tls = unsafe { current_tls(base) };
    if !ptr_ok(tls) {
        return None;
    }
    let ctx = unsafe { *((tls + TLS_GFX_CONTEXT_OFF) as *const usize) };
    if !ptr_ok(ctx) {
        return None;
    }
    let list = unsafe { *((ctx + CONTEXT_LIST_OFF) as *const usize) };
    if !ptr_ok(list) {
        return None;
    }
    Some((ctx, list))
}

unsafe fn rt_resource(target: usize) -> usize {
    if !ptr_ok(target) {
        return 0;
    }
    let tex = unsafe { *((target + 8) as *const usize) };
    if !ptr_ok(tex) {
        return 0;
    }
    unsafe { *((tex + 0x20) as *const usize) }
}

unsafe fn resolve_mirror_cb_target(base: usize) -> Option<(usize, u64, u64)> {
    let cb_table = unsafe { read_val::<usize>(base + GLOBAL_LIGHTING_CB_RVA)? };
    if !ptr_ok(cb_table) {
        return None;
    }
    let get_slot: extern "win64" fn(usize) -> u64 = unsafe { std::mem::transmute(base + GET_BUF_SLOT_RVA) };
    let slot = (get_slot(cb_table) & 3) as usize;
    let grc_buf = unsafe { read_val::<usize>(cb_table + slot * 8)? };
    if !ptr_ok(grc_buf) {
        return None;
    }
    let flags = unsafe { read_val::<u16>(grc_buf + 0x10)? };
    let extra_off = if (flags & 0x2040) != 0 {
        u64::from(unsafe { read_val::<u32>(grc_buf + 0x14).unwrap_or(0) })
    } else {
        0
    };
    if (flags & 0x1f80) == 0x1600 {
        let va = unsafe { read_val::<u64>(grc_buf + 0x18)? };
        if va != 0 {
            return Some((0, va, MIRROR_CB_OFFSET));
        }
    }
    let res = unsafe { read_val::<usize>(grc_buf + 0x20).unwrap_or(0) };
    if ptr_ok(res) {
        return Some((res, 0, extra_off + MIRROR_CB_OFFSET));
    }
    let va = unsafe { read_val::<u64>(grc_buf + 0x38).unwrap_or(0) };
    if va != 0 {
        return Some((0, va, extra_off + MIRROR_CB_OFFSET));
    }
    None
}

unsafe fn serialize_mirror_cb(base: usize) -> [u8; 0x1ec] {
    let mut buf = MirrorCbBuf([0u8; 0x200]);
    let build_cb: extern "win64" fn(*mut u8) = unsafe { std::mem::transmute(base + BUILD_MIRROR_CB_RVA) };
    build_cb(buf.0.as_mut_ptr());
    let mut out = [0u8; 0x1ec];
    out.copy_from_slice(&buf.0[..0x1ec]);
    out
}

unsafe fn patch_mirror_cb_fresh(base: usize, data: &[u8; 0x1ec]) {
    let Some(&record) = RECORD.get() else {
        return;
    };
    let Some((_, list)) = (unsafe { active_ctx_and_list(base) }) else {
        return;
    };
    if let Some((cb_resource, cb_va, offset)) = unsafe { resolve_mirror_cb_target(base) } {
        let _ = record(&Ask::PatchMirrorCb {
            list,
            cb_resource,
            cb_va,
            offset,
            data: *data,
        });
    }
}

fn read_render_plan(base: usize) -> Option<(usize, FramePlan)> {
    let ridx_raw = unsafe { read_val::<i32>(base + RENDER_BUF_IDX_RVA)? };
    if !(0..=1).contains(&ridx_raw) {
        return None;
    }
    let ridx = ridx_raw as usize;
    let plans = frame_plans().lock().unwrap_or_else(|e| e.into_inner());
    let p = if plans[ridx].valid {
        plans[ridx]
    } else if plans[1 - ridx].valid {
        plans[1 - ridx]
    } else {
        return None;
    };
    Some((ridx, p))
}

fn build_tile_geom(tm: &TrackedMirror, vf: &VehFrame, dims: [u32; 2], pos: [u32; 2]) -> TileGeom {
    let p_world = [
        vf.veh_pos[0] + vf.right[0] * tm.pos[0] + vf.fwd[0] * tm.pos[1] + vf.up[0] * tm.pos[2],
        vf.veh_pos[1] + vf.right[1] * tm.pos[0] + vf.fwd[1] * tm.pos[1] + vf.up[1] * tm.pos[2],
        vf.veh_pos[2] + vf.right[2] * tm.pos[0] + vf.fwd[2] * tm.pos[1] + vf.up[2] * tm.pos[2],
    ];
    let mut n_world = norm3([
        vf.right[0] * tm.nrm[0] + vf.fwd[0] * tm.nrm[1] + vf.up[0] * tm.nrm[2],
        vf.right[1] * tm.nrm[0] + vf.fwd[1] * tm.nrm[1] + vf.up[1] * tm.nrm[2],
        vf.right[2] * tm.nrm[0] + vf.fwd[2] * tm.nrm[1] + vf.up[2] * tm.nrm[2],
    ])
    .unwrap_or([-vf.fwd[0], -vf.fwd[1], -vf.fwd[2]]);

    let mut d_eye = dot3(n_world, sub3(vf.cam_pos, p_world));
    if d_eye < 0.0 {
        n_world = [-n_world[0], -n_world[1], -n_world[2]];
        d_eye = -d_eye;
    }
    let d_eye = d_eye.clamp(0.15, 2.50);
    let e_virt = [
        vf.cam_pos[0] - 2.0 * d_eye * n_world[0],
        vf.cam_pos[1] - 2.0 * d_eye * n_world[1],
        vf.cam_pos[2] - 2.0 * d_eye * n_world[2],
    ];

    // Clip hood/windshield/mirror housing lip cleanly while keeping 100% of cabin, rear window, car fender, and road.
    let d_glass = dot3(sub3(p_world, e_virt), [-vf.fwd[0], -vf.fwd[1], -vf.fwd[2]]);
    let near_z = (d_glass + 0.12).clamp(0.15, 1.50);

    // Guard against NaN and guarantee min <= max in all clamp calls.
    // Tight proportional padding gives >1:1 vertical pixel density on the wide, thin rearview mirror while keeping oob=0.
    let span_u = if tm.u_min.is_finite() && tm.u_max.is_finite() { (tm.u_max - tm.u_min).max(0.0) } else { 0.70 };
    let span_v = if tm.v_min.is_finite() && tm.v_max.is_finite() { (tm.v_max - tm.v_min).max(0.0) } else { 0.30 };
    let pad_u = (0.045_f32).max(span_u * 0.12).min(0.09);
    let pad_v = (0.030_f32).max(span_v * 0.14).min(0.07);

    let raw_u0 = if tm.u_min.is_finite() { tm.u_min - pad_u } else { -0.35 };
    let raw_u1 = if tm.u_max.is_finite() { tm.u_max + pad_u } else { 0.35 };
    let raw_v0 = if tm.v_min.is_finite() { tm.v_min - pad_v } else { -0.18 };
    let raw_v1 = if tm.v_max.is_finite() { tm.v_max + pad_v } else { 0.18 };

    let u0 = raw_u0.clamp(-1.30, 1.10);
    let u1 = raw_u1.clamp(u0 + 0.14, 1.40);
    let v0 = raw_v0.clamp(-0.80, 0.60);
    let v1 = raw_v1.clamp(v0 + 0.10, 0.90);

    TileGeom {
        e_virt,
        p_world,
        n_world,
        u0,
        u1,
        v0,
        v1,
        near_z,
        far_z: mirror_far_z(),
        vx: pos[0],
        vy: pos[1],
        tw: dims[0],
        th: dims[1],
    }
}

/// Configures ONLY the calling thread's private `grcViewport` (`my_vp`) for tile `tg`.
/// When `activate` is true, also binds `my_vp` as the active viewport (`FUN_145003ee0`); pass
/// `false` inside `hk_mirror_eb040` so we never hijack the main camera's active viewport!
unsafe fn configure_private_vp(
    base: usize,
    my_vp: usize,
    vf: &VehFrame,
    tg: &TileGeom,
    activate: bool,
) -> (AlignedMat4, f32, f32, f32, f32) {
    let half_u = 0.5 * (tg.u1 - tg.u0);
    let mid_u = 0.5 * (tg.u0 + tg.u1);
    let half_v = 0.5 * (tg.v1 - tg.v0);
    let mid_v = 0.5 * (tg.v0 + tg.v1);
    let fovy_deg = (2.0 * half_v.atan().to_degrees()).clamp(6.0, 120.0);
    let aspect = (half_u / half_v).clamp(0.25, 6.0);
    let shear_x = mid_u / half_u;
    let shear_y = mid_v / half_v;

    let cam_mtx = AlignedMat4([
        -vf.right[0], -vf.right[1], -vf.right[2], 0.0,
        vf.up[0], vf.up[1], vf.up[2], 0.0,
        vf.fwd[0], vf.fwd[1], vf.fwd[2], 0.0,
        tg.e_virt[0], tg.e_virt[1], tg.e_virt[2], 1.0,
    ]);
    let rect: [f32; 8] = [tg.vx as f32, tg.vy as f32, tg.tw as f32, tg.th as f32, 0.0, 1.0, 0.0, 0.0];

    let vp_set_cam: extern "win64" fn(usize, *const [f32; 16], *const [f32; 16]) =
        unsafe { std::mem::transmute(base + VP_SET_CAM_RVA) };
    let vp_set_persp: extern "win64" fn(usize, f32, f32, f32, f32, u8) =
        unsafe { std::mem::transmute(base + VP_SET_PERSP_RVA) };
    let vp_set_shear: extern "win64" fn(usize, f32, f32) =
        unsafe { std::mem::transmute(base + VP_SET_SHEAR_RVA) };
    let vp_set_rect: extern "win64" fn(usize, *const [f32; 8]) =
        unsafe { std::mem::transmute(base + VP_SET_RECT_RVA) };
    let set_active_vp: extern "win64" fn(usize) =
        unsafe { std::mem::transmute(base + SET_ACTIVE_VP_RVA) };

    unsafe {
        *((my_vp + 0x708) as *mut f32) = 0.0;
        *((my_vp + 0x70c) as *mut f32) = 0.0;
        vp_set_cam(my_vp, &cam_mtx.0, &cam_mtx.0);
        vp_set_persp(my_vp, fovy_deg, aspect, tg.near_z, tg.far_z, 0);
        vp_set_shear(my_vp, shear_x, shear_y);
        vp_set_rect(my_vp, &rect);
        if activate {
            set_active_vp(my_vp);
        }
    }
    (cam_mtx, half_u, half_v, shear_x, shear_y)
}

/// Thread-0-only lighting configuration: sets Thread 0's private `my_vp`, updates
/// `DAT_147658660 + ridx * 0x180`, updates `_DAT_1476589e0/f0`, serializes `FUN_140ffea20`,
/// patches `DAT_148fcf800 + 0x148` in-band, and (when `push_state` is true) pushes viewport + tile CB.
unsafe fn configure_lighting_tile(
    base: usize,
    my_vp: usize,
    ridx: usize,
    vf: &VehFrame,
    tg: &TileGeom,
    push_state: bool,
) -> [f32; 16] {
    let (cam_mtx, half_u, half_v, shear_x, shear_y) = unsafe { configure_private_vp(base, my_vp, vf, tg, push_state) };

    unsafe {
        let slot_addr = base + MIRROR_RENDER_BUF_BASE_RVA + ridx * MIRROR_RENDER_STRIDE;
        let cam_rel = sub3(tg.e_virt, vf.cam_pos);
        *(slot_addr as *mut [f32; 4]) = [cam_rel[0], cam_rel[1], cam_rel[2], 0.0];
        *((slot_addr + 0x10) as *mut [f32; 4]) = [0.0, 0.0, 1.0, 1.0];

        let proj_p0 = [
            half_u,
            half_v,
            -tg.far_z * tg.near_z / (tg.far_z - tg.near_z),
            -tg.far_z / (tg.far_z - tg.near_z),
        ];
        let proj_p1 = AlignedVec4([shear_x, shear_y, half_u, half_v]);
        let mut r0 = AlignedVec4([0.0; 4]);
        let mut r1 = AlignedVec4([0.0; 4]);
        let mut r2 = AlignedVec4([0.0; 4]);
        let compute_ray_recon: extern "win64" fn(
            *const [f32; 16],
            *const [f32; 4],
            *mut [f32; 4],
            *mut [f32; 4],
            *mut [f32; 4],
        ) = std::mem::transmute(base + COMPUTE_RAY_RECON_RVA);
        compute_ray_recon(&cam_mtx.0, &proj_p1.0, &mut r0.0, &mut r1.0, &mut r2.0);

        let mut dims = [2560u32, 1440u32];
        let get_dims: extern "win64" fn(*mut [u32; 2]) = std::mem::transmute(base + GET_MIRROR_DIMS_RVA);
        get_dims(&mut dims);
        let tex_w = (dims[0].max(1)) as f32;
        let tex_h = (dims[1].max(1)) as f32;
        let vx_f = tg.vx as f32;
        let vy_f = tg.vy as f32;
        let tw_f = tg.tw as f32;
        let th_f = tg.th as f32;
        let vx_n = vx_f / tex_w;
        let vy_n = vy_f / tex_h;
        let vw_n = tw_f / tex_w;
        let vh_n = th_f / tex_h;

        *((slot_addr + 0x40) as *mut [f32; 4]) = r0.0;
        *((slot_addr + 0x50) as *mut [f32; 4]) = r1.0;
        *((slot_addr + 0x60) as *mut [f32; 4]) = r2.0;
        *((slot_addr + 0x70) as *mut [f32; 4]) = [
            vw_n / (-2.0 * half_u),
            vh_n / (2.0 * half_v),
            vx_n + 0.5 * vw_n * (1.0 - shear_x),
            vy_n + 0.5 * vh_n * (1.0 + shear_y),
        ];
        *((slot_addr + 0x80) as *mut [f32; 16]) = cam_mtx.0;
        // CRITICAL: FUN_140ffea20 reads slot_addr + 0xc0 (DAT_147658720 = *(my_vp + 0x40), mirror view matrix)
        // directly into Mirror CB + 0xe4 for deferred lighting, weathering tiles, and sky passes!
        let view_mtx = *((my_vp + 0x40) as *const [f32; 16]);
        *((slot_addr + 0xc0) as *mut [f32; 16]) = view_mtx;
        *((slot_addr + 0x100) as *mut [f32; 4]) = proj_p0;
        *((slot_addr + 0x110) as *mut [f32; 4]) = proj_p1.0;
        let vp_rect_f = [vx_f, vy_f, tw_f, th_f];
        *((slot_addr + 0x120) as *mut [f32; 4]) = vp_rect_f;
        *((slot_addr + 0x140) as *mut [f32; 4]) = [
            (vx_f + 2.0) / tex_w,
            (vy_f + 2.0) / tex_h,
            (vx_f + tw_f - 2.0) / tex_w,
            (vy_f + th_f - 2.0) / tex_h,
        ];
        *((slot_addr + 0x150) as *mut [f32; 4]) = [
            tg.n_world[0],
            tg.n_world[1],
            tg.n_world[2],
            -dot3(tg.n_world, tg.p_world),
        ];
        *((slot_addr + 0x160) as *mut [f32; 4]) = [
            tg.n_world[0],
            tg.n_world[1],
            tg.n_world[2],
            -dot3(tg.n_world, sub3(tg.p_world, vf.cam_pos)),
        ];
        *((slot_addr + 0x170) as *mut [f32; 4]) = [
            tg.n_world[0],
            tg.n_world[1],
            tg.n_world[2],
            -dot3(tg.n_world, sub3(tg.p_world, tg.e_virt)),
        ];

        // CRITICAL: FUN_140ffea20 reads _DAT_1476589e0/f0 for current/prev vp_rect in deferred PBR shaders!
        *((base + MIRROR_CUR_VP_RECT_RVA) as *mut [f32; 4]) = vp_rect_f;
        *((base + MIRROR_PREV_VP_RECT_RVA) as *mut [f32; 4]) = vp_rect_f;

        let cb = serialize_mirror_cb(base);
        patch_mirror_cb_fresh(base, &cb);

        if push_state {
            let push_view: extern "win64" fn(*mut usize, usize) = std::mem::transmute(base + PUSH_MIRROR_VIEW_RVA);
            let upload_tile_cb: extern "win64" fn() = std::mem::transmute(base + UPLOAD_TILE_CB_RVA);
            let mut dummy_vp = 0usize;
            push_view(&mut dummy_vp, 0);
            upload_tile_cb();
        }

        let proj = *((my_vp + 0x80) as *const [f32; 16]);
        let cx = cam_rel[0];
        let cy = cam_rel[1];
        let cz = cam_rel[2];
        let view_cam_rel: [f32; 16] = [
            cam_mtx.0[0], cam_mtx.0[4], cam_mtx.0[8], 0.0,
            cam_mtx.0[1], cam_mtx.0[5], cam_mtx.0[9], 0.0,
            cam_mtx.0[2], cam_mtx.0[6], cam_mtx.0[10], 0.0,
            -(cam_mtx.0[0] * cx + cam_mtx.0[1] * cy + cam_mtx.0[2] * cz),
            -(cam_mtx.0[4] * cx + cam_mtx.0[5] * cy + cam_mtx.0[6] * cz),
            -(cam_mtx.0[8] * cx + cam_mtx.0[9] * cy + cam_mtx.0[10] * cz),
            1.0,
        ];
        mul_mat4_col(&proj, &view_cam_rel)
    }
}

fn notify_inactive() {
    if let Some(&record) = RECORD.get() {
        let _ = record(&Ask::Deactivate);
    }
}

unsafe fn invalidate_update_plan(base: usize) {
    // Only clear the update thread's own double-buffer slot so render threads finishing the
    // previous frame's `ridx` slot never see their immutable FramePlan invalidated mid-frame.
    let uidx = unsafe { read_val::<i32>(base + UPDATE_BUF_IDX_RVA).unwrap_or(0) };
    let slot = if uidx == 1 { 1 } else { 0 };
    let mut plans = frame_plans().lock().unwrap_or_else(|e| e.into_inner());
    plans[slot].valid = false;
}

unsafe fn teardown_synthetic_phase(base: usize) {
    if OWNED_EXTERIOR_BIT.swap(false, Ordering::AcqRel) {
        let flags_ptr = (base + MIRROR_FLAGS_RVA) as *mut u32;
        unsafe { *flags_ptr &= !0x40 };
    }
    if OUR_ACTIVE.swap(false, Ordering::AcqRel) {
        unsafe { invalidate_update_plan(base) };
        let st = base + MIRROR_STRUCT_RVA;
        let hash = unsafe { *((st + 0x58) as *const i64) };
        if hash == SYNTHETIC_HASH {
            unsafe {
                *((base + MIRROR_STATE_RVA) as *mut u32) = 0;
                *((st + 0x58) as *mut i64) = -1;
                *((st + 0xf0) as *mut u8) = 0;
            }
        }
    }
}

unsafe fn clear_synthetic(base: usize) {
    let was_active = OUR_ACTIVE.load(Ordering::Acquire);
    let was_probe = OUR_PROBE_ONLY.swap(false, Ordering::AcqRel);
    unsafe { teardown_synthetic_phase(base) };
    if was_active || was_probe {
        notify_inactive();
    }
}

unsafe fn enter_probe_only(base: usize) {
    unsafe { teardown_synthetic_phase(base) };
    if !OUR_PROBE_ONLY.swap(true, Ordering::AcqRel)
        && let Some(&record) = RECORD.get()
    {
        let _ = record(&Ask::ProbeOnly);
    }
}

extern "win64" fn hk_mirror_hair_check() -> u64 {
    if OUR_ACTIVE.load(Ordering::Acquire) {
        return 0;
    }
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return 0;
    }
    let orig: extern "win64" fn() -> u64 = unsafe { std::mem::transmute(base + MIRROR_HAIR_TARGET_RVA) };
    orig()
}

extern "win64" fn hk_mirror_portal_prepass() -> u8 {
    if OUR_ACTIVE.load(Ordering::Acquire) {
        return 0;
    }
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return 0;
    }
    let orig: extern "win64" fn() -> u8 = unsafe { std::mem::transmute(base + PORTAL_PREPASS_TARGET_RVA) };
    orig()
}

extern "win64" fn hk_phase43_depth_clear(
    ctx: usize,
    clear_color_mask: u32,
    color_ptr: usize,
    clear_depth: u8,
    depth_bits: u32,
    clear_stencil: u8,
    stencil_val: u32,
) {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let orig: extern "win64" fn(usize, u32, usize, u8, u32, u8, u32) =
        unsafe { std::mem::transmute(base + PHASE43_DEPTH_CLEAR_TARGET_RVA) };
    if OUR_ACTIVE.load(Ordering::Acquire) {
        // Stock FUN_1425e6c90 fallback skips stencil clear when portal prepass is off, leaving
        // mirror_depth stencil=0 so ps_mirror_volumetric_sky ((stencil & 7) == 7) rejects 100%
        // of sky pixels. Clear depth=0.0f AND stencil=7 to match main camera + DAT_1476585e0 clear.
        orig(ctx, clear_color_mask, color_ptr, clear_depth, depth_bits, 1, 7);
    } else {
        orig(ctx, clear_color_mask, color_ptr, clear_depth, depth_bits, clear_stencil, stencil_val);
    }
}

extern "win64" fn hk_mirror_near(viewport: usize, near_z: f32) {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let phase = viewport.saturating_sub(0x20);
    let known_phase = unsafe { read_val::<usize>(base + MIRROR_PHASE_PTR_RVA) } == Some(phase);
    if OUR_ACTIVE.load(Ordering::Acquire) {
        if known_phase && ptr_ok(phase) {
            // Match CRenderPhaseGBuffer (+0x10=0xffff, +0x12=1 VIS_PHASE_GBUF) so distant roads,
            // buildings, bridges, streetlights, vehicles, peds, props, foliage, and SLODs out to
            // MIRROR_FAR_Z render; per-tile frustum culling caps EntityBatch at 160m and GrassBatch at 60m.
            unsafe {
                *((phase + 0x10) as *mut u16) = 0xffff;
                *((phase + 0x12) as *mut u16) = 1;
            }
        }
        let set_nf: extern "win64" fn(usize, f32, f32) =
            unsafe { std::mem::transmute(base + SET_NEAR_FAR_RVA) };
        set_nf(viewport, 0.08_f32, mirror_far_z());
    } else {
        if known_phase && ptr_ok(phase) {
            // Restore stock CRenderPhaseMirrorReflection entity mask (0x43ff) and
            // VIS_PHASE_MIRROR_REFLECTION (5) synchronously on the update thread so interior
            // mirrors stay stock without racing against in-flight render threads.
            unsafe {
                *((phase + 0x10) as *mut u16) = 0x43ff;
                *((phase + 0x12) as *mut u16) = 5;
            }
        }
        let orig: extern "win64" fn(usize, f32) =
            unsafe { std::mem::transmute(base + MIRROR_NEAR_TARGET_RVA) };
        orig(viewport, near_z);
    }
}

extern "win64" fn hk_mirror_scan() {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let orig: extern "win64" fn() = unsafe { std::mem::transmute(base + SCAN_TARGET_RVA) };
    orig();

    unsafe {
        // Respect any real interior/bathroom mirror found by the stock scanner.
        let stock_state = *((base + MIRROR_STATE_RVA) as *const u32);
        let st = base + MIRROR_STRUCT_RVA;
        let cur_hash = *((st + 0x58) as *const i64);
        let cur_vis = *((st + 0xf0) as *const u8);
        if stock_state != 0 && cur_hash != -1 && cur_hash != SYNTHETIC_HASH && cur_vis != 0 {
            if OWNED_EXTERIOR_BIT.swap(false, Ordering::AcqRel) {
                *((base + MIRROR_FLAGS_RVA) as *mut u32) &= !0x40;
            }
            let was_active = OUR_ACTIVE.swap(false, Ordering::AcqRel);
            let was_probe = OUR_PROBE_ONLY.swap(false, Ordering::AcqRel);
            if was_active {
                invalidate_update_plan(base);
            }
            if was_active || was_probe {
                notify_inactive();
            }
            return;
        }

        let Some((player, veh)) = player_vehicle(base) else {
            clear_synthetic(base);
            return;
        };
        let (Some(right), Some(fwd), Some(up), Some(veh_pos), Some(cam_pos)) = (
            read_val::<[f32; 3]>(veh + ENT_RIGHT_OFF).and_then(norm3),
            read_val::<[f32; 3]>(veh + ENT_FWD_OFF).and_then(norm3),
            read_val::<[f32; 3]>(veh + ENT_UP_OFF).and_then(norm3),
            read_packed_world_pos(veh + ENT_POS_OFF),
            read_packed_world_pos(base + CAM_WORLD_POS_RVA),
        ) else {
            clear_synthetic(base);
            return;
        };

        let vf = VehFrame {
            right,
            fwd,
            up,
            veh_pos,
            cam_pos,
            veh_pos_rel: sub3(veh_pos, cam_pos),
        };

        // Compute the immutable FramePlan ONCE on the update thread (zero race between Thread W & Thread 0!).
        let in_cabin = dot3(vf.veh_pos_rel, vf.veh_pos_rel) < 4.0;
        let live = read_live();
        let probe_count = read_probe_count();
        let (tracked, active_mask) = {
            let mut tr = TRACKER.lock().unwrap_or_else(|e| e.into_inner());
            tr.update(veh, in_cabin, &live, probe_count)
        };
        if active_mask == 0 {
            // No car mirrors are currently visible on screen (e.g. 3rd-person, hood/bumper cam,
            // or looking away from mirrors): skip 100% of Phase 43 and keep ProbeOnly counting pixels.
            enter_probe_only(base);
            return;
        }
        OUR_PROBE_ONLY.store(false, Ordering::Release);
        let get_dims: extern "win64" fn(*mut [u32; 2]) = std::mem::transmute(base + GET_MIRROR_DIMS_RVA);
        let mut raw_dims = [0u32; 2];
        get_dims(&mut raw_dims);
        let Some((tile_dims, tile_pos)) = compute_tile_layout(raw_dims[0], raw_dims[1]) else {
            clear_synthetic(base);
            return;
        };
        let tiles = [
            build_tile_geom(&tracked[0], &vf, tile_dims[0], tile_pos[0]),
            build_tile_geom(&tracked[1], &vf, tile_dims[1], tile_pos[1]),
            build_tile_geom(&tracked[2], &vf, tile_dims[2], tile_pos[2]),
        ];

        // Place the synthetic mirror scan plane ahead of the front bumper (d = 2.80m, so
        // E_refl = cam_pos + 5.60*fwd) so that close/adjacent-lane vehicles stay well inside
        // CRenderPhaseMirrorReflection's main-camera Polygon_ClipToFrustumPlanes envelope and
        // behind Viewport_SetClipPlane0 without clipping or disappearing as they approach.
        let d = 2.80_f32;
        let e_refl = [
            cam_pos[0] + fwd[0] * (2.0 * d),
            cam_pos[1] + fwd[1] * (2.0 * d),
            cam_pos[2] + fwd[2] * (2.0 * d),
        ];
        let neg_r = [-right[0], -right[1], -right[2]];
        let neg_f = [-fwd[0], -fwd[1], -fwd[2]];
        let mut u_lo = 10.0_f32;
        let mut u_hi = -10.0_f32;
        let mut v_lo = 10.0_f32;
        let mut v_hi = -10.0_f32;
        for i in 0..3 {
            if (active_mask & (1u32 << i)) == 0 {
                continue;
            }
            let delta = sub3(tiles[i].e_virt, e_refl);
            let dx = dot3(delta, neg_r);
            let dy = dot3(delta, up);
            let dz = dot3(delta, neg_f);
            for z in [0.5_f32, mirror_far_z()] {
                let zs = (z + dz).max(1.0);
                u_lo = u_lo.min((tiles[i].u0 * z + dx) / zs);
                u_hi = u_hi.max((tiles[i].u1 * z + dx) / zs);
                v_lo = v_lo.min((tiles[i].v0 * z + dy) / zs);
                v_hi = v_hi.max((tiles[i].v1 * z + dy) / zs);
            }
        }
        // Keep the scan quad comfortably inside the first-person main camera frustum while
        // covering bumper-to-bumper and adjacent-lane vehicles; per-tile culling filters draws.
        u_lo = (u_lo - 0.08).clamp(-0.84, -0.28);
        u_hi = (u_hi + 0.08).clamp(0.28, 0.84);
        v_lo = (v_lo - 0.08).clamp(-0.48, -0.14);
        v_hi = (v_hi + 0.06).clamp(0.12, 0.38);

        // In first-person cabin view (camera within 2m of vehicle origin), the title hides the local
        // player's head skin while hair cards can still clip into the rearview mirror under hard
        // acceleration; skip drawing the local player entity in Phase 43 when inside the cabin.
        let skip_ent = if in_cabin { player } else { 0 };

        let uidx = read_val::<i32>(base + UPDATE_BUF_IDX_RVA).unwrap_or(0);
        let slot = if uidx == 1 { 1 } else { 0 };
        {
            let mut plans = frame_plans().lock().unwrap_or_else(|e| e.into_inner());
            plans[slot] = FramePlan {
                valid: true,
                vf,
                active_mask,
                skip_ent,
                tiles,
            };
        }

        let x_left = -u_hi * d;
        let x_right = -u_lo * d;
        let y_bot = v_lo * d;
        let y_top = v_hi * d;
        let origin = [
            cam_pos[0] + fwd[0] * d,
            cam_pos[1] + fwd[1] * d,
            cam_pos[2] + fwd[2] * d,
        ];
        let n = [-fwd[0], -fwd[1], -fwd[2]];
        let pt = |xr: f32, yu: f32| -> [f32; 4] {
            [
                origin[0] + right[0] * xr + up[0] * yu,
                origin[1] + right[1] * xr + up[1] * yu,
                origin[2] + right[2] * xr + up[2] * yu,
                1.0,
            ]
        };
        let corners = [
            pt(x_right, y_top),
            pt(x_right, y_bot),
            pt(x_left, y_bot),
            pt(x_left, y_top),
        ];
        let plane = [n[0], n[1], n[2], -dot3(n, [corners[0][0], corners[0][1], corners[0][2]])];

        *((st + 0x00) as *mut u64) = 0;
        *((st + 0x08) as *mut u32) = 0;
        *((st + 0x0c) as *mut u32) = 0;
        *((st + 0x10) as *mut [[f32; 4]; 4]) = corners;
        *((st + 0x50) as *mut f32) = 0.14_f32;
        *((st + 0x54) as *mut u32) = 0;
        *((st + 0x58) as *mut i64) = SYNTHETIC_HASH;
        *((st + 0x60) as *mut [f32; 4]) = [-right[0], -right[1], -right[2], 0.0];
        *((st + 0x70) as *mut [f32; 4]) = [up[0], up[1], up[2], 0.0];
        *((st + 0x80) as *mut [f32; 4]) = [n[0], n[1], n[2], 0.0];
        *((st + 0x90) as *mut u32) = 0x300;
        *((st + 0xa0) as *mut [[f32; 4]; 4]) = corners;
        *((st + 0xe0) as *mut [f32; 4]) = plane;
        *((st + 0xf0) as *mut u8) = 1;

        *((base + MIRROR_STATE_RVA) as *mut u32) = 3;
        *((base + MIRROR_OPACITY_RVA) as *mut f32) = 1.0;

        let flags_ptr = (base + MIRROR_FLAGS_RVA) as *mut u32;
        if (*flags_ptr & 0x40) == 0 {
            *flags_ptr |= 0x40;
            OWNED_EXTERIOR_BIT.store(true, Ordering::Release);
        }
        OUR_ACTIVE.store(true, Ordering::Release);

        if !LOGGED_ENTER.swap(true, Ordering::Relaxed) {
            tracing::info!(
                "planar_mirror: thread-safe multi-tile optical pipeline active for vehicle {veh:#x} (cam=[{:.1},{:.1},{:.1}], far_z={:.0})",
                cam_pos[0],
                cam_pos[1],
                cam_pos[2],
                mirror_far_z(),
            );
        }
    }
}

/// Reads an entity's world AABB (`center`, `half_extents`, `ent_type`) using all three of the
/// title's world-AABB representations from `FUN_144ed4740` / `FUN_144f412b0`:
/// 1. `(ent_type & 0xfe) == 0xc`: precomputed world AABB directly at `ent + 0xf0` / `+0x100`.
/// 2. `*(vtable + 0x238) == FUN_144e9a390`: precomputed world AABB at `ent + 0x100` / `+0x110`.
/// 3. Standard and component-bounds `CEntity`: direct lock-free `CEntity_vf71_Bounds_GetWorldAabb`.
/// Returns `None` on any missing or unusual entity data (caller conservatively draws the entity).
unsafe fn entity_world_bounds(base: usize, ent: usize) -> Option<([f32; 3], [f32; 3], u8)> {
    if !ptr_ok(ent) {
        return None;
    }
    let ent_type = unsafe { read_val::<u8>(ent + 0x30) }?;

    let valid_world_aabb = |wmin: [f32; 3], wmax: [f32; 3]| -> Option<([f32; 3], [f32; 3])> {
        if !wmin.iter().all(|x| x.is_finite()) || !wmax.iter().all(|x| x.is_finite()) {
            return None;
        }
        let sx = wmax[0] - wmin[0];
        let sy = wmax[1] - wmin[1];
        let sz = wmax[2] - wmin[2];
        if sx < 0.0 || sy < 0.0 || sz < 0.0 || (sx + sy + sz) < 1e-4 || sx > 5000.0 || sy > 5000.0 || sz > 5000.0 {
            return None;
        }
        Some((
            [0.5 * (wmin[0] + wmax[0]), 0.5 * (wmin[1] + wmax[1]), 0.5 * (wmin[2] + wmax[2])],
            [0.5 * sx, 0.5 * sy, 0.5 * sz],
        ))
    };

    // Path 1: FUN_144ed4740 fast path — (ent_type & 0xfe) == 0xc stores world AABB at +0xf0/+0x100.
    if (ent_type & 0xfe) == 0xc
        && let (Some(wmin), Some(wmax)) = (
            unsafe { read_val::<[f32; 3]>(ent + 0xf0) },
            unsafe { read_val::<[f32; 3]>(ent + 0x100) },
        )
        && let Some((wc, we)) = valid_world_aabb(wmin, wmax)
    {
        return Some((wc, we, ent_type));
    }

    // Path 2 & 3: only inspect vtable when Path 1 fast path did not provide bounds.
    let vtbl = unsafe { read_val::<usize>(ent).unwrap_or(0) };
    let (vfn230, vfn238) = if ptr_ok(vtbl) {
        unsafe {
            (
                read_val::<usize>(vtbl + 0x230).unwrap_or(0),
                read_val::<usize>(vtbl + 0x238).unwrap_or(0),
            )
        }
    } else {
        (0, 0)
    };
    if vfn238 == base + GET_WORLD_AABB_STATIC_RVA
        && let (Some(wmin), Some(wmax)) = (
            unsafe { read_val::<[f32; 3]>(ent + 0x100) },
            unsafe { read_val::<[f32; 3]>(ent + 0x110) },
        )
        && let Some((wc, we)) = valid_world_aabb(wmin, wmax)
    {
        Some((wc, we, ent_type))
    } else if vfn238 == base + GET_WORLD_AABB_DEFAULT_RVA
        && (vfn230 == base + GET_LOCAL_AABB_DEFAULT_RVA || vfn230 == base + GET_LOCAL_AABB_COMP_RVA)
    {
        let mut aabb = AlignedAabb([[0.0; 4]; 2]);
        let get_world_aabb: extern "win64" fn(usize, *mut AlignedAabb) -> *mut AlignedAabb =
            unsafe { std::mem::transmute(vfn238) };
        get_world_aabb(ent, &mut aabb);
        let wmin = [aabb.0[0][0], aabb.0[0][1], aabb.0[0][2]];
        let wmax = [aabb.0[1][0], aabb.0[1][1], aabb.0[1][2]];
        let (wc, we) = valid_world_aabb(wmin, wmax)?;
        Some((wc, we, ent_type))
    } else {
        None
    }
}

#[inline]
fn bounds_visible_in_tile(wc: [f32; 3], raw_we: [f32; 3], ent_type: u8, cull: &TileFrustumCull) -> bool {
    let pad = if ent_type == ENTITY_TYPE_VEHICLE || ent_type == ENTITY_TYPE_PED { 2.0_f32 } else { 1.0_f32 };
    let we = [raw_we[0] + pad, raw_we[1] + pad, raw_we[2] + pad];
    let d = sub3(wc, cull.eye);

    let zc = dot3(d, cull.z_axis);
    let zr = cull.z_axis[0].abs() * we[0] + cull.z_axis[1].abs() * we[1] + cull.z_axis[2].abs() * we[2];
    let ent_far_z = match ent_type {
        ENTITY_TYPE_GRASS => cull.far_z.min(GRASS_BATCH_MAX_DIST),
        ENTITY_TYPE_BATCH => cull.far_z.min(ENTITY_BATCH_MAX_DIST),
        _ => cull.far_z,
    };
    let outside = (zc + zr < cull.near_z)
        || (zc - zr > ent_far_z)
        || (dot3(d, cull.n_left) - (cull.n_left[0].abs() * we[0] + cull.n_left[1].abs() * we[1] + cull.n_left[2].abs() * we[2]) > 0.0)
        || (dot3(d, cull.n_right) - (cull.n_right[0].abs() * we[0] + cull.n_right[1].abs() * we[1] + cull.n_right[2].abs() * we[2]) > 0.0)
        || (dot3(d, cull.n_bot) - (cull.n_bot[0].abs() * we[0] + cull.n_bot[1].abs() * we[1] + cull.n_bot[2].abs() * we[2]) > 0.0)
        || (dot3(d, cull.n_top) - (cull.n_top[0].abs() * we[0] + cull.n_top[1].abs() * we[1] + cull.n_top[2].abs() * we[2]) > 0.0);

    !outside
}

/// Thread-safe per-tile draw-bucket filter wrapping `FUN_144ff4760`.
/// Copies only visible `0x20`-byte entries into a 16-byte-aligned thread-local buffer and passes a
/// 16-byte-aligned local `0x30`-byte bucket header to `FUN_144ff4760`, leaving the title's shared
/// draw lists unmodified.
extern "win64" fn hk_phase43_draw_bucket(
    bucket: usize,
    p2: u32,
    p3: u32,
    p4: u32,
    p5: u32,
    p6: u32,
    p7: usize,
    p8: u32,
) {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let orig: extern "win64" fn(usize, u32, u32, u32, u32, u32, usize, u32) =
        unsafe { std::mem::transmute(base + DRAW_BUCKET_TARGET_RVA) };

    let active = OUR_ACTIVE.load(Ordering::Acquire) && CULL_SESSION.with(|c| c.borrow().active);
    if !active || !ptr_ok(bucket) {
        orig(bucket, p2, p3, p4, p5, p6, p7, p8);
        return;
    }

    let count = unsafe { read_val::<i32>(bucket + 0x24).unwrap_or(0) };
    let entries_ptr = unsafe { read_val::<usize>(bucket + 0x28).unwrap_or(0) };
    if count <= 0 || count > 65536 || !ptr_ok(entries_ptr) {
        orig(bucket, p2, p3, p4, p5, p6, p7, p8);
        return;
    }

    SCRATCH_ENTRIES.with(|cell| {
        let mut filtered = cell.borrow_mut();
        filtered.clear();
        let src = unsafe { std::slice::from_raw_parts(entries_ptr as *const [u8; 32], count as usize) };
        CULL_SESSION.with(|cs| {
            let mut session = cs.borrow_mut();
            let skip_ent = session.skip_ent;
            for entry in src {
                let draw_handler = usize::from_le_bytes(entry[8..16].try_into().unwrap());
                if draw_handler == 0 {
                    continue;
                }
                let ent = usize::from_le_bytes(entry[0..8].try_into().unwrap());
                if skip_ent != 0 && ent == skip_ent {
                    continue;
                }
                if unsafe { session.entity_visible(base, ent) } {
                    filtered.push(AlignedDrawEntry(*entry));
                }
            }
        });
        if filtered.is_empty() {
            return;
        }
        let mut local_bucket = AlignedBucket([0u8; 0x30]);
        unsafe {
            std::ptr::copy_nonoverlapping(bucket as *const u8, local_bucket.0.as_mut_ptr(), 0x30);
        }
        local_bucket.0[0x24..0x28].copy_from_slice(&(filtered.len() as i32).to_le_bytes());
        local_bucket.0[0x28..0x30].copy_from_slice(&(filtered.as_ptr() as usize).to_le_bytes());
        orig(local_bucket.0.as_mut_ptr() as usize, p2, p3, p4, p5, p6, p7, p8);
    });
}

/// Worker Thread W (`Phase 43` GBuffer): ONLY mutates its OWN private `grcViewport` slot,
/// renders all active tiles into disjoint 16-px-aligned GBuffer regions, and restores its private
/// viewport slot and GPU meshlet view constants before returning. ZERO shared-memory writes with Thread 0!
extern "win64" fn hk_phase43_draw(phase: usize) {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let orig: extern "win64" fn(usize) = unsafe { std::mem::transmute(base + PHASE43_DRAW_TARGET_RVA) };
    if !OUR_ACTIVE.load(Ordering::Acquire) || !ptr_ok(phase) {
        orig(phase);
        return;
    }

    let Some((_, plan)) = read_render_plan(base) else {
        orig(phase);
        return;
    };

    unsafe {
        let get_vp: extern "win64" fn() -> usize = std::mem::transmute(base + GET_MIRROR_VP_RVA);
        let my_vp = get_vp();
        if !ptr_ok(my_vp) {
            orig(phase);
            return;
        }

        // Save Worker Thread W's private viewport slot on the stack.
        let mut orig_vp = [0u8; VP_STRUCT_BYTES];
        std::ptr::copy_nonoverlapping(my_vp as *const u8, orig_vp.as_mut_ptr(), VP_STRUCT_BYTES);

        let reset_state: extern "win64" fn() = std::mem::transmute(base + RESET_RENDER_STATE_RVA);
        let set_mode: extern "win64" fn(u32) = std::mem::transmute(base + SET_PASS_MODE_RVA);
        let setup_view_consts: extern "win64" fn(usize, i32, u8) =
            std::mem::transmute(base + DRAW_PASS_SETUP_VIEW_RVA);

        // Exact lossless per-tile frustum culling + per-tile GPU meshlet frustum/LOD constants
        // (DrawPass_SetupViewConstants updates eye pos, tessellation/LOD scale, and the 4 GPU
        // meshlet culling planes from my_vp + 0x560..0x59c so mesh shaders cull against each
        // tile's virtual frustum instead of the stale enclosing scan frustum).
        CULL_SESSION.with(|cs| cs.borrow_mut().begin_frame(&plan));
        let mut first_tile = true;
        for k in 0..3 {
            if (plan.active_mask & (1u32 << k)) == 0 {
                continue;
            }
            let _ = configure_private_vp(base, my_vp, &plan.vf, &plan.tiles[k], true);
            // Pass flag=1 (4.0px meshlet error threshold) so narrow telephoto mirror FOVs
            // (tan(fovY/2) ~ 0.07) do not over-tessellate meshlets denser than the 1440p main camera,
            // while still uploading exact per-tile GPU meshlet frustum culling planes from my_vp + 0x560.
            setup_view_consts(my_vp, 0x2b, 1);
            if !first_tile {
                reset_state();
                set_mode(4);
            }
            first_tile = false;
            CULL_SESSION.with(|cs| cs.borrow_mut().set_tile(k));
            orig(phase);
            CULL_SESSION.with(|cs| cs.borrow_mut().clear_tile());
        }

        // Restore Thread W's private viewport slot + GPU meshlet view constants cleanly.
        std::ptr::copy_nonoverlapping(orig_vp.as_ptr(), my_vp as *mut u8, VP_STRUCT_BYTES);
        let set_active_vp: extern "win64" fn(usize) = std::mem::transmute(base + SET_ACTIVE_VP_RVA);
        set_active_vp(my_vp);
        setup_view_consts(my_vp, 0x2b, 0);
    }
}

/// Main Render Thread 0 (`c_15af3c0.c:5839`): runs `FUN_1425eb040` (mirror stencil/depth mask
/// prepass) for ALL active tiles into their disjoint regions, then IMMEDIATELY restores Thread 0's
/// private viewport, `DAT_147658660`, `_DAT_1476589e0/f0`, and `DAT_148fcf800 + 0x148` BEFORE the
/// main-camera SSS/skin/lighting passes (lines 5841–6275) execute!
extern "win64" fn hk_mirror_eb040() {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let orig: extern "win64" fn() = unsafe { std::mem::transmute(base + MIRROR_EB040_TARGET_RVA) };
    if !OUR_ACTIVE.load(Ordering::Acquire) {
        orig();
        return;
    }
    let Some((ridx, plan)) = read_render_plan(base) else {
        orig();
        return;
    };

    unsafe {
        let get_vp: extern "win64" fn() -> usize = std::mem::transmute(base + GET_MIRROR_VP_RVA);
        let my_vp = get_vp();
        if !ptr_ok(my_vp) {
            orig();
            return;
        }
        let slot_addr = base + MIRROR_RENDER_BUF_BASE_RVA + ridx * MIRROR_RENDER_STRIDE;

        let mut orig_vp = [0u8; VP_STRUCT_BYTES];
        let mut orig_slot = [0u8; MIRROR_RENDER_STRIDE];
        std::ptr::copy_nonoverlapping(my_vp as *const u8, orig_vp.as_mut_ptr(), VP_STRUCT_BYTES);
        std::ptr::copy_nonoverlapping(slot_addr as *const u8, orig_slot.as_mut_ptr(), MIRROR_RENDER_STRIDE);
        let orig_cur_vp = *((base + MIRROR_CUR_VP_RECT_RVA) as *const [f32; 4]);
        let orig_prev_vp = *((base + MIRROR_PREV_VP_RECT_RVA) as *const [f32; 4]);
        let orig_cb = serialize_mirror_cb(base);

        for k in 0..3 {
            if (plan.active_mask & (1u32 << k)) == 0 {
                continue;
            }
            // c_15af3c0.c:5828 already pushed the mirror viewport via FUN_143298510 and pops back
            // to the main camera via FUN_1432985b0(local_a8) right after eb040 returns — so we MUST
            // push per-tile viewport + tile CB here so eb040 writes exact depth/stencil per tile!
            let _ = configure_lighting_tile(base, my_vp, ridx, &plan.vf, &plan.tiles[k], true);
            orig();
        }

        // Restore Thread 0's mirror viewport + CBs cleanly before FUN_1432985b0 pops back to main camera.
        std::ptr::copy_nonoverlapping(orig_vp.as_ptr(), my_vp as *mut u8, VP_STRUCT_BYTES);
        std::ptr::copy_nonoverlapping(orig_slot.as_ptr(), slot_addr as *mut u8, MIRROR_RENDER_STRIDE);
        *((base + MIRROR_CUR_VP_RECT_RVA) as *mut [f32; 4]) = orig_cur_vp;
        *((base + MIRROR_PREV_VP_RECT_RVA) as *mut [f32; 4]) = orig_prev_vp;
        patch_mirror_cb_fresh(base, &orig_cb);
        let push_view: extern "win64" fn(*mut usize, usize) = std::mem::transmute(base + PUSH_MIRROR_VIEW_RVA);
        let upload_tile_cb: extern "win64" fn() = std::mem::transmute(base + UPLOAD_TILE_CB_RVA);
        let mut dummy_vp = 0usize;
        push_view(&mut dummy_vp, 0);
        upload_tile_cb();
    }
}

/// Main Render Thread 0 (`c_15af3c0.c:6277`): saves Thread 0's state, configures Tile 0
/// (`[0, 0, 640, 256]`), and lets stock `ee950` + `eea00` + `eecd0` execute on Tile 0.
extern "win64" fn hk_mirror_defer() {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let orig: extern "win64" fn() = unsafe { std::mem::transmute(base + MIRROR_DEFER_TARGET_RVA) };
    if !OUR_ACTIVE.load(Ordering::Acquire) {
        orig();
        return;
    }
    if let Some((ridx, plan)) = read_render_plan(base) {
        unsafe {
            let get_vp: extern "win64" fn() -> usize = std::mem::transmute(base + GET_MIRROR_VP_RVA);
            let my_vp = get_vp();
            if ptr_ok(my_vp) {
                let slot_addr = base + MIRROR_RENDER_BUF_BASE_RVA + ridx * MIRROR_RENDER_STRIDE;
                DEFER_STATE.with(|cell| {
                    let mut ds = cell.borrow_mut();
                    std::ptr::copy_nonoverlapping(my_vp as *const u8, ds.orig_vp.as_mut_ptr(), VP_STRUCT_BYTES);
                    std::ptr::copy_nonoverlapping(slot_addr as *const u8, ds.orig_slot.as_mut_ptr(), MIRROR_RENDER_STRIDE);
                    ds.orig_cur_vp = *((base + MIRROR_CUR_VP_RECT_RVA) as *const [f32; 4]);
                    ds.orig_prev_vp = *((base + MIRROR_PREV_VP_RECT_RVA) as *const [f32; 4]);
                    ds.orig_cb = serialize_mirror_cb(base);
                    ds.ridx = ridx;
                    ds.first_tile = (plan.active_mask.trailing_zeros() as usize).min(2);
                    ds.plan = plan;
                    ds.my_vp = my_vp;
                    ds.mvp_first = configure_lighting_tile(base, my_vp, ridx, &plan.vf, &plan.tiles[ds.first_tile], true);
                    ds.armed = true;
                    CULL_SESSION.with(|cs| cs.borrow_mut().begin_frame(&ds.plan));
                });
            }
        }
    }

    orig();
}

extern "win64" fn hk_mirror_transp() {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let armed = DEFER_STATE.with(|cell| {
        let ds = cell.borrow();
        if ds.armed {
            CULL_SESSION.with(|cs| cs.borrow_mut().set_tile(ds.first_tile));
            true
        } else {
            false
        }
    });
    let orig: extern "win64" fn() = unsafe { std::mem::transmute(base + MIRROR_TRANSP_TARGET_RVA) };
    orig();
    if armed {
        CULL_SESSION.with(|cs| cs.borrow_mut().clear_tile());
    }
}

/// Promotes `CORONA_REFLECT` (bit 0) once across all active tile frustums so multi-tile mirrors
/// scan the title's corona array (`DAT_149164078`, up to 8,192 entries) once per frame instead of
/// once per tile. `FUN_144da15d0` filters reflection-pass coronas (`pass == 1`) by bit 0, which the
/// title omits on most vehicle headlights, brake lights, and emergency lightbars. Each tile's own
/// `my_vp` frustum and `mirror_depth` SRV still cull and occlude per tile.
unsafe fn promote_mirror_coronas(base: usize, active_mask: u32, culls: &[TileFrustumCull; 3]) -> usize {
    let coronas_ptr = unsafe { read_val::<usize>(base + CORONA_ARRAY_PTR_RVA).unwrap_or(0) };
    let coronas_cnt = unsafe { read_val::<i32>(base + CORONA_COUNT_RVA).unwrap_or(0) };
    SCRATCH_CORONAS.with(|cell| {
        let mut promoted = cell.borrow_mut();
        promoted.clear();
        if ptr_ok(coronas_ptr) && coronas_cnt > 0 && coronas_cnt <= 8192 {
            for i in 0..(coronas_cnt as usize) {
                let entry = coronas_ptr + i * CORONA_STRIDE;
                let flags_ptr = (entry + 0x0c) as *mut u32;
                let flags = unsafe { *flags_ptr };
                if (flags & (1 | 8 | 0x400)) != 0 {
                    continue;
                }
                let pos = unsafe { *(entry as *const [f32; 3]) };
                if !pos.iter().all(|v| v.is_finite()) {
                    continue;
                }
                let mut visible = false;
                for k in 0..3 {
                    if (active_mask & (1u32 << k)) != 0 && culls[k].sphere_visible(pos, 2.0) {
                        visible = true;
                        break;
                    }
                }
                if visible {
                    unsafe { *flags_ptr = flags | 1 };
                    promoted.push(i as u16);
                }
            }
            if !promoted.is_empty() && !LOGGED_CORONAS.swap(true, Ordering::Relaxed) {
                tracing::info!(
                    "planar_mirror: mirror coronas active (total={}, promoted={})",
                    coronas_cnt,
                    promoted.len(),
                );
            }
        }
    });
    coronas_ptr
}

unsafe fn restore_mirror_coronas(coronas_ptr: usize) {
    SCRATCH_CORONAS.with(|cell| {
        let mut promoted = cell.borrow_mut();
        if ptr_ok(coronas_ptr) {
            for &i in promoted.iter() {
                let flags_ptr = (coronas_ptr + (i as usize) * CORONA_STRIDE + 0x0c) as *mut u32;
                unsafe { *flags_ptr &= !1u32 };
            }
        }
        promoted.clear();
    });
}

/// Renders the title's native mirror coronas (vehicle headlights, taillights, emergency lights,
/// streetlights) into `mirror_raw_hdr` for the currently configured tile, matching the pre-TAA
/// corona pass inside `FUN_1425edb90` without invoking Mirror TAA.
unsafe fn render_mirror_coronas(base: usize, my_vp: usize) {
    let Some((ctx, _)) = (unsafe { active_ctx_and_list(base) }) else {
        return;
    };
    let get_raw_hdr: extern "win64" fn() -> usize = unsafe { std::mem::transmute(base + GET_MIRROR_RAW_HDR_RVA) };
    let get_depth_dsv: extern "win64" fn() -> usize = unsafe { std::mem::transmute(base + GET_MIRROR_DEPTH_DSV_RVA) };
    let bind_rts: extern "win64" fn(usize, u64, *const usize, usize, u8, u8, u8, u8) =
        unsafe { std::mem::transmute(base + BIND_RENDER_TARGETS_RVA) };
    let bind_corona_views: extern "win64" fn(i32) =
        unsafe { std::mem::transmute(base + BIND_CORONA_VIEWS_RVA) };
    let draw_coronas: extern "win64" fn(u32, u8) =
        unsafe { std::mem::transmute(base + DRAW_CORONAS_RVA) };
    let apply_table: extern "win64" fn(usize, u64) =
        unsafe { std::mem::transmute(base + APPLY_RENDER_TABLE_RVA) };
    let slot_save: extern "win64" fn(*mut u8) =
        unsafe { std::mem::transmute(base + THREAD_SLOT_FLAG_SAVE_RVA) };
    let slot_set: extern "win64" fn(u8) =
        unsafe { std::mem::transmute(base + THREAD_SLOT_FLAG_SET_RVA) };

    let mut saved_slot = 0u8;
    slot_save(&mut saved_slot);

    let rt0 = get_raw_hdr();
    let dsv = get_depth_dsv();
    if ptr_ok(rt0) && ptr_ok(dsv) {
        bind_rts(ctx, 1, &rt0, dsv, 0, 0, 0, 1);

        unsafe {
            let src = std::slice::from_raw_parts((my_vp + 0x718) as *const u8, 24);
            let cur = std::slice::from_raw_parts_mut((ctx + 0x12338) as *mut u8, 24);
            if cur != src {
                cur.copy_from_slice(src);
                let prev = std::slice::from_raw_parts((ctx + 0x123b8) as *const u8, 24);
                let dirty_ptr = (ctx + 0x12520) as *mut u64;
                if cur != prev {
                    *dirty_ptr |= 1u64 << 0x1b;
                } else {
                    *dirty_ptr &= !(1u64 << 0x1b);
                }
            }
        }

        bind_corona_views(1);
        draw_coronas(1, 0);

        unsafe {
            if *((ctx + 0x1237c) as *const u8) == 1 {
                *((ctx + 0x1237c) as *mut u8) = 0;
            }
        }
        apply_table(ctx, 0x22);
    }

    slot_set(saved_slot);
}

unsafe fn restore_defer_state(base: usize, ds: &DeferState) {
    if !ptr_ok(ds.my_vp) {
        return;
    }
    let slot_addr = base + MIRROR_RENDER_BUF_BASE_RVA + ds.ridx * MIRROR_RENDER_STRIDE;
    unsafe {
        std::ptr::copy_nonoverlapping(ds.orig_vp.as_ptr(), ds.my_vp as *mut u8, VP_STRUCT_BYTES);
        std::ptr::copy_nonoverlapping(ds.orig_slot.as_ptr(), slot_addr as *mut u8, MIRROR_RENDER_STRIDE);
        *((base + MIRROR_CUR_VP_RECT_RVA) as *mut [f32; 4]) = ds.orig_cur_vp;
        *((base + MIRROR_PREV_VP_RECT_RVA) as *mut [f32; 4]) = ds.orig_prev_vp;
        patch_mirror_cb_fresh(base, &ds.orig_cb);
        let push_view: extern "win64" fn(*mut usize, usize) = std::mem::transmute(base + PUSH_MIRROR_VIEW_RVA);
        let mut dummy_vp = 0usize;
        push_view(&mut dummy_vp, 0);
    }
}

/// Main Render Thread 0 (`c_15af3c0.c:6280`): draws native mirror coronas for Tile 0, runs
/// `ee950` + `eea00` + `eecd0` + coronas for extra active tiles (Tile 1 Left, Tile 2 Right),
/// blits active tiles into `mirror_atlas` (`1232x624`), restores Thread 0's state, skips
/// mirror TAA, and commits all active tiles to `Step::Missed`.
extern "win64" fn hk_mirror_finalize() {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    if !OUR_ACTIVE.load(Ordering::Acquire) {
        DEFER_STATE.with(|cell| {
            let mut ds = cell.borrow_mut();
            if ds.armed {
                ds.armed = false;
                unsafe { restore_defer_state(base, &ds) };
            }
        });
        let orig: extern "win64" fn() = unsafe { std::mem::transmute(base + FINALIZE_TARGET_RVA) };
        orig();
        return;
    }

    unsafe {
        DEFER_STATE.with(|cell| {
            let mut ds = cell.borrow_mut();
            if !ds.armed {
                return;
            }
            ds.armed = false;

            let Some(&record) = RECORD.get() else {
                restore_defer_state(base, &ds);
                return;
            };
            if *((base + MIRROR_RENDER_ACTIVE_RVA) as *const u8) == 0 {
                restore_defer_state(base, &ds);
                return;
            }
            let raw_hdr_rt = *((base + MIRROR_RAW_HDR_RT_RVA) as *const usize);
            let mirror_raw_hdr = rt_resource(raw_hdr_rt);
            if !ptr_ok(mirror_raw_hdr) {
                restore_defer_state(base, &ds);
                return;
            }

            let ridx = ds.ridx;
            let first = ds.first_tile;
            let plan = ds.plan;
            let my_vp = ds.my_vp;
            let mut mvps = [[0.0f32; 16]; 3];
            mvps[first] = ds.mvp_first;

            let defer: extern "win64" fn() = std::mem::transmute(base + MIRROR_DEFER_TARGET_RVA);
            let transp: extern "win64" fn() = std::mem::transmute(base + MIRROR_TRANSP_TARGET_RVA);
            let sky: extern "win64" fn() = std::mem::transmute(base + MIRROR_SKY_TARGET_RVA);

            let culls = CULL_SESSION.with(|cs| cs.borrow().tiles);
            let coronas_ptr = promote_mirror_coronas(base, plan.active_mask, &culls);

            // 0. Native mirror coronas (vehicle headlights, taillights, emergency lightbars, streetlights) for first active tile.
            render_mirror_coronas(base, my_vp);

            // 1. Light + transparents + volumetric sky + coronas for remaining active mirror tiles.
            for k in (first + 1)..3 {
                if (plan.active_mask & (1u32 << k)) == 0 {
                    continue;
                }
                mvps[k] = configure_lighting_tile(base, my_vp, ridx, &plan.vf, &plan.tiles[k], true);
                defer();
                CULL_SESSION.with(|cs| cs.borrow_mut().set_tile(k));
                transp();
                CULL_SESSION.with(|cs| cs.borrow_mut().clear_tile());
                sky();
                render_mirror_coronas(base, my_vp);
            }

            restore_mirror_coronas(coronas_ptr);

            // 2. Single blit of all active tiles from mirror_raw_hdr into mirror_atlas bounded by active extents.
            if let Some((_, list)) = active_ctx_and_list(base) {
                let mut copy_w = 0u32;
                let mut copy_h = 0u32;
                for k in 0..3 {
                    if (plan.active_mask & (1u32 << k)) != 0 {
                        copy_w = copy_w.max(plan.tiles[k].vx + plan.tiles[k].tw);
                        copy_h = copy_h.max(plan.tiles[k].vy + plan.tiles[k].th);
                    }
                }
                if copy_w > 0 && copy_h > 0 {
                    let _ = record(&Ask::CopyTile {
                        list,
                        mirror_raw_hdr,
                        src_rect: [0, 0, copy_w.min(ATLAS_MAX_W), copy_h.min(ATLAS_MAX_H)],
                        dst_offset: [0, 0],
                    });
                }
            }

            // 3. Restore Thread 0's private viewport, DAT_147658660, _DAT_1476589e0/f0, and DAT_148fcf800 + 0x148.
            restore_defer_state(base, &ds);

            // 4. Arm Step::Missed composite with all active tiles and synchronous VehFrame.
            let tile_rect = [
                [plan.tiles[0].vx as f32, plan.tiles[0].vy as f32, plan.tiles[0].tw as f32, plan.tiles[0].th as f32],
                [plan.tiles[1].vx as f32, plan.tiles[1].vy as f32, plan.tiles[1].tw as f32, plan.tiles[1].th as f32],
                [plan.tiles[2].vx as f32, plan.tiles[2].vy as f32, plan.tiles[2].tw as f32, plan.tiles[2].th as f32],
            ];
            let _ = record(&Ask::Commit {
                active_mask: plan.active_mask,
                mvp: mvps,
                tile_rect,
                veh_right: [plan.vf.right[0], plan.vf.right[1], plan.vf.right[2], 0.0],
                veh_fwd: [plan.vf.fwd[0], plan.vf.fwd[1], plan.vf.fwd[2], 0.0],
                veh_up: [plan.vf.up[0], plan.vf.up[1], plan.vf.up[2], 0.0],
                veh_pos_rel: [plan.vf.veh_pos_rel[0], plan.vf.veh_pos_rel[1], plan.vf.veh_pos_rel[2], 0.0],
            });
        });
    }
}

pub unsafe fn apply(base: usize, size: usize, record: Record) {
    if size < MIN_IMAGE_SIZE {
        tracing::warn!(size, need = MIN_IMAGE_SIZE, "planar_mirror: image smaller than required RVAs; disabled");
        return;
    }
    BASE.store(base, Ordering::Release);
    let _ = RECORD.set(record);

    let mut hooks: Vec<(&'static str, usize, [u8; 5], usize)> = Vec::with_capacity(23);
    hooks.extend_from_slice(&[
        ("scan", SCAN_CALL_RVA, SCAN_CALL_BYTES, hk_mirror_scan as *const () as usize),
        ("finalize", FINALIZE_CALL_RVA, FINALIZE_CALL_BYTES, hk_mirror_finalize as *const () as usize),
        ("portal_prepass_1", PORTAL_PREPASS_CALL1_RVA, PORTAL_PREPASS_CALL1_BYTES, hk_mirror_portal_prepass as *const () as usize),
        ("portal_prepass_2", PORTAL_PREPASS_CALL2_RVA, PORTAL_PREPASS_CALL2_BYTES, hk_mirror_portal_prepass as *const () as usize),
        ("mirror_near", MIRROR_NEAR_CALL_RVA, MIRROR_NEAR_CALL_BYTES, hk_mirror_near as *const () as usize),
        ("mirror_hair", MIRROR_HAIR_CALL_RVA, MIRROR_HAIR_CALL_BYTES, hk_mirror_hair_check as *const () as usize),
        ("depth_clear", PHASE43_DEPTH_CLEAR_CALL_RVA, PHASE43_DEPTH_CLEAR_CALL_BYTES, hk_phase43_depth_clear as *const () as usize),
        ("phase43_draw", PHASE43_DRAW_CALL_RVA, PHASE43_DRAW_CALL_BYTES, hk_phase43_draw as *const () as usize),
        ("mirror_eb040", MIRROR_EB040_CALL_RVA, MIRROR_EB040_CALL_BYTES, hk_mirror_eb040 as *const () as usize),
        ("mirror_defer", MIRROR_DEFER_CALL_RVA, MIRROR_DEFER_CALL_BYTES, hk_mirror_defer as *const () as usize),
        ("mirror_transp", MIRROR_TRANSP_CALL_RVA, MIRROR_TRANSP_CALL_BYTES, hk_mirror_transp as *const () as usize),
    ]);
    for (rva, bytes) in PHASE43_DRAW_BUCKET_SITES {
        hooks.push(("draw_bucket", rva, bytes, hk_phase43_draw_bucket as *const () as usize));
    }

    let mut installed: Vec<(usize, [u8; 5])> = Vec::with_capacity(hooks.len());
    for (name, rva, bytes, target) in hooks {
        match unsafe { detour::call_site(base + rva, &bytes, target) } {
            Ok(()) => installed.push((rva, bytes)),
            Err(error) => {
                tracing::warn!(site = name, rva = format_args!("{rva:#x}"), %error, "planar_mirror: hook failed; reverting all hooks");
                for (prev_rva, prev_bytes) in installed.into_iter().rev() {
                    let _ = unsafe { detour::restore_bytes(base + prev_rva, &prev_bytes) };
                }
                BASE.store(0, Ordering::Release);
                return;
            }
        }
    }
    tracing::info!(count = installed.len(), "planar_mirror: installed all call-site hooks");
}
