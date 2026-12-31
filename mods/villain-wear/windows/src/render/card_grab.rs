//! The frame copy for game-native card captures (findings/CI-card-capture.md): on request, the overlay's own command
//! list copies one box of the game's frame (before any of our UI is drawn on it) into a READBACK buffer; a later
//! Present sees the overlay fence pass it and hands the buffer to the capture worker, which maps and reads it.
//!
//! Present thread (inside `d3d12::Overlay::present`, behind the hook's guard): `begin` once per drawn frame (one atomic
//! load when nothing is asked; never waits: `try_lock` only), `record` inside `submit` (one CopyTextureRegion into
//! the list that is recorded anyway, before the UI draw), `submitted` after the Signal. Worker thread: `take_ready`
//! (Map, copy rows, Unmap, off the frame threads). UI thread: `request`.
//!
//! One copy in flight at most and one finished copy waiting at most: a request while either is busy waits for a
//! later frame (the driver's timeout covers a copy that never comes). The buffer is reused while no one else holds it.
//! A lost device or a resize is harmless: the in-flight copy is dropped when the overlay's fence changes, and a buffer of
//! the old device fails to map (the worker reports a failed copy).
#![cfg(windows)]

use core::ffi::c_void;
use core::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::*};
use std::sync::{Arc, Mutex};

use crate::render::d3d12::Box3;

const RELEASE: usize = 2;
const DEV_CREATE_COMMITTED: usize = 27;
const RES_MAP: usize = 8;
const RES_UNMAP: usize = 9;
const L_COPYTEX: usize = 16;
const HEAP_READBACK: u32 = 3;
const DIM_BUFFER: u32 = 1;
const LAYOUT_ROW_MAJOR: u32 = 1;
const STATE_COPY_DEST: u32 = 0x400;
const COPY_SUBRESOURCE_INDEX: u32 = 0;
const COPY_PLACED_FOOTPRINT: u32 = 1;

#[repr(C)]
struct Guid {
    d1: u32,
    d2: u16,
    d3: u16,
    d4: [u8; 8],
}
static IID_RESOURCE: Guid = Guid { d1: 0x696442be, d2: 0xa72e, d3: 0x4059, d4: [0xbc, 0x79, 0x5b, 0x5c, 0x98, 0x04, 0x0f, 0xad] };

#[repr(C)]
struct HeapProps {
    ty: u32,
    cpu_page: u32,
    pool: u32,
    creation_node: u32,
    visible_node: u32,
}
#[repr(C)]
struct ResDesc {
    dimension: u32,
    alignment: u64,
    width: u64,
    height: u32,
    depth_or_array: u16,
    mips: u16,
    format: u32,
    sample_count: u32,
    sample_quality: u32,
    layout: u32,
    flags: u32,
}
#[repr(C)]
struct Range {
    begin: usize,
    end: usize,
}
/// D3D12_TEXTURE_COPY_LOCATION (same layout as d3d12.rs `CopyLoc`).
#[repr(C)]
struct CopyLoc {
    resource: *mut c_void,
    ty: u32,
    offset: u64,
    format: u32,
    width: u32,
    height: u32,
    depth: u32,
    row_pitch: u32,
}

unsafe fn slot(obj: *mut c_void, idx: usize) -> *const c_void {
    // SAFETY (callers): `obj` is a live COM interface pointer; its first word is the vtable pointer.
    *(*(obj as *const *const *const c_void)).add(idx)
}

macro_rules! vcall {
    ($obj:expr, $idx:expr, ($($t:ty),*) $(-> $r:ty)?; $($a:expr),*) => {{
        let o: *mut c_void = $obj;
        let f: unsafe extern "system" fn(*mut c_void $(, $t)*) $(-> $r)? = core::mem::transmute(slot(o, $idx));
        f(o $(, $a)*)
    }};
}

/// A READBACK buffer we own one reference to. ID3D12Resource is free-threaded: Map/Unmap/Release from the worker.
struct Buf {
    res: *mut c_void,
    w: u32,
    h: u32,
    pitch: u32,
    fmt: u32,
    size: u64,
}
// SAFETY: the pointer is an owned COM reference to a free-threaded D3D12 object; the CPU side is only touched by the
// worker after the GPU fence passed, and the GPU side only by the copy recorded before that.
unsafe impl Send for Buf {}
unsafe impl Sync for Buf {}
impl Drop for Buf {
    fn drop(&mut self) {
        if !self.res.is_null() {
            // SAFETY: we own one reference.
            unsafe { vcall!(self.res, RELEASE, () -> u32;) };
        }
    }
}

struct Pending {
    buf: Arc<Buf>,
    seq: u32,
    crop: [u32; 4],
}

#[derive(Default)]
struct PresentSide {
    cached: Option<Arc<Buf>>,
    recording: Option<Pending>,
    /// (copy, fence value, fence identity)
    inflight: Option<(Pending, u64, usize)>,
    handled: u32,
}

static PRESENT: Mutex<Option<PresentSide>> = Mutex::new(None);
static READY: Mutex<Option<Pending>> = Mutex::new(None);
static REQ_SEQ: AtomicU32 = AtomicU32::new(0);
static REQ_SIDE: AtomicU32 = AtomicU32::new(0);
static REQ_FOV: AtomicU32 = AtomicU32::new(0);
static REQ_SALON: AtomicBool = AtomicBool::new(false);

/// How long the capture worker sleeps between looks for a finished copy (no wake-up comes from the present thread).
pub const POLL_MS: u64 = 25;

/// The shared worker's wake-up hook is a PengVIn host feature; here the worker polls every `POLL_MS` instead.
pub fn set_notify(_wake: Option<unsafe extern "C" fn(usize)>) {}

/// Worker thread: a finished copy is waiting for `take_ready`.
pub fn has_ready() -> bool {
    READY.try_lock().map_or(true, |r| r.is_some())
}

/// UI thread: copy the section camera's box (lens `side`, `fov` degrees; the salon chair's box when `salon`) of the next
/// frame the overlay draws.
pub fn request(seq: u32, side: f32, fov: f32, salon: bool) {
    REQ_SALON.store(salon, Relaxed);
    REQ_SIDE.store(side.to_bits(), Relaxed);
    REQ_FOV.store(fov.to_bits(), Relaxed);
    REQ_SEQ.store(seq, Release);
}

/// What `record` copies this frame.
pub struct CardCopy {
    res: *mut c_void,
    fmt: u32,
    w: u32,
    h: u32,
    pitch: u32,
    bx: Box3,
}

/// Present thread, once per drawn frame before the list is recorded: hands a finished copy on and, when a request is
/// new and nothing is busy, picks the buffer for this frame's copy. `fence` identifies the overlay's fence object
/// (a new one after a device change), `completed` is its completed value.
///
/// # Safety
/// `device` is the live ID3D12Device of the swapchain being presented.
pub unsafe fn begin(device: *mut c_void, fence: usize, completed: u64, w: u32, h: u32, fmt: u32) -> Option<CardCopy> {
    let mut g = PRESENT.try_lock().ok()?;
    let st = g.get_or_insert_with(PresentSide::default);
    st.recording = None; // recorded but never submitted (the submit failed): forget it
    if let Some((value, f)) = st.inflight.as_ref().map(|(_, v, f)| (*v, *f)) {
        if f != fence {
            st.inflight = None; // another fence: the old values mean nothing; the driver times the copy out
        } else if completed >= value {
            if let Ok(mut r) = READY.try_lock() {
                if r.is_none() {
                    *r = st.inflight.take().map(|(p, _, _)| p);
                }
            }
        }
    }
    let seq = REQ_SEQ.load(Acquire);
    if seq == 0 || seq == st.handled || st.inflight.is_some() || !crate::card_capture_logic::supported(fmt) {
        return None;
    }
    if READY.try_lock().map_or(true, |r| r.is_some()) {
        return None; // the worker has not taken the last one yet
    }
    st.handled = seq;
    let side = f32::from_bits(REQ_SIDE.load(Relaxed));
    let fov = f32::from_bits(REQ_FOV.load(Relaxed));
    let b = if REQ_SALON.load(Relaxed) {
        crate::card_capture_logic::salon_crop_box(w, h)?
    } else {
        crate::card_capture_logic::crop_box(w, h, side, fov)?
    };
    let (cw, ch) = (b[2] - b[0], b[3] - b[1]);
    let pitch = crate::render::d3d12::row_pitch(cw);
    let buf = match st.cached.as_ref() {
        Some(c) if Arc::strong_count(c) == 1 && (c.w, c.h, c.fmt) == (cw, ch, fmt) => c.clone(),
        _ => {
            let size = pitch as u64 * ch as u64;
            let hp = HeapProps { ty: HEAP_READBACK, cpu_page: 0, pool: 0, creation_node: 1, visible_node: 1 };
            let bd = ResDesc { dimension: DIM_BUFFER, alignment: 0, width: size, height: 1, depth_or_array: 1, mips: 1, format: 0, sample_count: 1, sample_quality: 0, layout: LAYOUT_ROW_MAJOR, flags: 0 };
            let mut p: *mut c_void = null_mut();
            let hr = vcall!(device, DEV_CREATE_COMMITTED, (*const HeapProps, u32, *const ResDesc, u32, *const c_void, *const Guid, *mut *mut c_void) -> i32; &hp, 0, &bd, STATE_COPY_DEST, null(), &IID_RESOURCE, &mut p);
            if hr < 0 || p.is_null() {
                crate::log(&format!("card_capture: readback buffer not created (hr={:#010x})", hr as u32));
                return None;
            }
            let nb = Arc::new(Buf { res: p, w: cw, h: ch, pitch, fmt, size });
            st.cached = Some(nb.clone());
            nb
        }
    };
    let c = CardCopy { res: buf.res, fmt, w: cw, h: ch, pitch, bx: Box3 { left: b[0], top: b[1], front: 0, right: b[2], bottom: b[3], back: 1 } };
    st.recording = Some(Pending { buf, seq, crop: [b[0], b[1], cw, ch] });
    Some(c)
}

/// Present thread, inside `submit`, with the backbuffer in COPY_SOURCE: the copy into the readback buffer.
///
/// # Safety
/// `list` is the overlay's open command list, `bb` the backbuffer of this frame in COPY_SOURCE state, `c` from this
/// frame's `begin` (its buffer is kept alive by the recording).
pub unsafe fn record(list: *mut c_void, bb: *mut c_void, c: &CardCopy) {
    let dst = CopyLoc { resource: c.res, ty: COPY_PLACED_FOOTPRINT, offset: 0, format: c.fmt, width: c.w, height: c.h, depth: 1, row_pitch: c.pitch };
    let src = CopyLoc { resource: bb, ty: COPY_SUBRESOURCE_INDEX, offset: 0, format: 0, width: 0, height: 0, depth: 0, row_pitch: 0 };
    vcall!(list, L_COPYTEX, (*const CopyLoc, u32, u32, u32, *const CopyLoc, *const Box3); &dst, 0, 0, 0, &src, &c.bx);
}

/// Present thread, after the list carrying this frame's copy was executed and signalled with `value` on `fence`.
pub fn submitted(fence: usize, value: u64) {
    if let Ok(mut g) = PRESENT.try_lock() {
        if let Some(st) = g.as_mut() {
            if let Some(p) = st.recording.take() {
                st.inflight = Some((p, value, fence));
            }
        }
    }
}

/// A finished copy: `seq` of its request, the box `[x, y, w, h]`, DXGI format, tightly packed pixels (None = the
/// buffer did not map, e.g. after a device loss).
pub struct Grabbed {
    pub seq: u32,
    pub crop: [u32; 4],
    pub fmt: u32,
    pub px: Option<Vec<u8>>,
}

/// Worker thread: the finished copy, if there is one.
pub fn take_ready() -> Option<Grabbed> {
    let p = READY.lock().ok()?.take()?;
    let b = &p.buf;
    let mut mapped: *mut c_void = null_mut();
    let range = Range { begin: 0, end: b.size as usize };
    // SAFETY: the GPU finished writing (the overlay fence passed before it was put in READY); Map is free-threaded.
    let px = unsafe {
        if vcall!(b.res, RES_MAP, (u32, *const Range, *mut *mut c_void) -> i32; 0, &range, &mut mapped) < 0 || mapped.is_null() {
            None
        } else {
            let row = b.w as usize * 4;
            let mut out = Vec::with_capacity(row * b.h as usize);
            for y in 0..b.h as usize {
                out.extend_from_slice(core::slice::from_raw_parts((mapped as *const u8).add(y * b.pitch as usize), row));
            }
            let none = Range { begin: 0, end: 0 };
            vcall!(b.res, RES_UNMAP, (u32, *const Range); 0, &none);
            Some(out)
        }
    };
    Some(Grabbed { seq: p.seq, crop: p.crop, fmt: b.fmt, px })
}
