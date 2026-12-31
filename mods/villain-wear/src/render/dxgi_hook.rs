//! PengVIn ABI v1.1 Vulkan external overlay bridge for Villain Wear.

use std::sync::atomic::{AtomicBool, Ordering::{AcqRel, Relaxed}};
use std::sync::{Arc, Mutex};

use cac_render::Reader;
use pengvin_mod::gpu::ExternalOverlayFrame;

use super::d3d12::Mode;

static ACTIVE: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Default)]
pub struct InstallReport {
    pub iat_create1: Option<usize>,
    pub iat_create2: Option<usize>,
    pub iat_owners: Vec<String>,
    pub probe_factory_hooked: bool,
}

struct State {
    mode: Mode,
    reader: Reader,
    last_gen: u64,
    size_known: bool,
    cached: Option<(u32, u32, u64, Arc<[u8]>)>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

unsafe extern "C" fn provide_frame_ffi(
    _user: usize,
    w: u32,
    h: u32,
    out_frame: *mut ExternalOverlayFrame,
) -> bool {
    if out_frame.is_null() {
        return false;
    }
    std::panic::catch_unwind(|| {
        let Ok(mut g) = STATE.try_lock() else {
            return false;
        };
        let Some(st) = g.as_mut() else {
            return false;
        };
        st.reader.report_target(w, h);
        if w > 0 && h > 0 {
            st.size_known = true;
        }
        // The menu, or a passive image shown with the menu closed (mask vignette: Presenter::show_image sets visible)
        if !crate::input::hooks::studio_open() && !st.reader.visible() {
            let _ = st.reader.acquire();
            st.cached = None;
            return false;
        }
        match st.mode {
            Mode::Off => {
                st.cached = None;
                return false;
            }
            Mode::SolidRect { .. } => return false,
            Mode::Canvas => {}
        }
        if let Some(frame) = st.reader.acquire() {
            let generation = st.last_gen.wrapping_add(1);
            st.last_gen = generation;
            let pixels = Arc::clone(frame.pixels_arc);
            st.cached = Some((frame.w, frame.h, generation, pixels));
        }
        let Some((fw, fh, generation, ref rgba)) = st.cached else {
            return false;
        };
        if fw == 0 || fh == 0 {
            return false;
        }
        // SAFETY: `out_frame` is non-null and `st.cached` keeps `rgba` alive until the next
        // present-thread call or `uninstall()` (which unregisters the provider first).
        unsafe {
            out_frame.write(ExternalOverlayFrame {
                width: fw,
                height: fh,
                generation,
                rgba_ptr: rgba.as_ptr(),
                rgba_len: rgba.len(),
                placement: [0.0, 0.0, 1.0, 1.0],
            });
        }
        true
    })
    .unwrap_or(false)
}

pub fn set_mode(mode: Mode) {
    if let Ok(mut g) = STATE.lock() {
        if let Some(st) = g.as_mut() {
            st.mode = mode;
        }
    }
}

/// Registers or unregisters the Vulkan present-thread overlay callback on visibility transitions
/// (eliminates present-thread mutex + FFI overhead on every frame while studio, wheel, and vignette are closed,
/// while keeping the callback armed until the first present frame has reported the target extent so first-person
/// mask vignette can activate before the menu has ever been opened).
pub fn sync_active() {
    let Some(host) = crate::host() else { return };
    let want = {
        let Ok(mut g) = STATE.try_lock() else { return };
        let Some(st) = g.as_mut() else { return };
        let need_size = !st.size_known;
        let w = !matches!(st.mode, Mode::Off) && (crate::input::hooks::studio_open() || st.reader.visible() || need_size);
        if !w {
            st.cached = None;
        }
        w
    };
    if ACTIVE.swap(want, AcqRel) != want {
        unsafe {
            host.gpu_ext().set_external_overlay(if want { Some(provide_frame_ffi) } else { None }, 0);
        }
    }
}

pub fn install(mode: Mode, reader: Reader) -> Result<InstallReport, String> {
    let _host = crate::host().ok_or_else(|| "host unavailable for external overlay".to_owned())?;
    if let Ok(mut g) = STATE.lock() {
        *g = Some(State {
            mode,
            reader,
            last_gen: 0,
            size_known: false,
            cached: None,
        });
    }
    ACTIVE.store(false, Relaxed);
    sync_active();
    Ok(InstallReport::default())
}

pub fn uninstall() {
    ACTIVE.store(false, Relaxed);
    if let Some(host) = crate::host() {
        unsafe {
            host.gpu_ext().set_external_overlay(None, 0);
        }
    }
    if let Ok(mut g) = STATE.lock() {
        *g = None;
    }
}
