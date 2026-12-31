//! Card grab via PengVIn ABI v1.1 `host.gpu_ext().card_grab_*`. Same interface as the Windows backend
//! (`windows/src/render/card_grab.rs`): `request`, `take_ready`, `has_ready`, `set_notify`, `POLL_MS`, `Grabbed`.

use std::sync::Mutex;
use std::sync::atomic::Ordering::Relaxed;

/// A finished copy: `seq` of its request, the box `[x, y, w, h]`, DXGI format, tightly packed pixels (None = no
/// usable picture).
pub struct Grabbed {
    pub seq: u32,
    pub crop: [u32; 4],
    pub fmt: u32,
    pub px: Option<Vec<u8>>,
}

const RGBA8: u32 = 28;
static PARAMS: Mutex<[(u32, f32, f32); 4]> = Mutex::new([(0, 0.0, 0.0); 4]);

/// How long the capture worker sleeps between looks for a finished copy (the host also wakes it).
pub const POLL_MS: u64 = 100;

/// Asks for the next frame's copy: the section camera's box (lens `side`, `fov` degrees), or the salon chair's.
pub fn request(seq: u32, side: f32, fov: f32, salon: bool) {
    if let Ok(mut p) = PARAMS.lock() {
        p[(seq as usize) & 3] = (seq, side, fov);
    }
    if let Some(host) = crate::host() {
        let rect = host
            .gpu_ext()
            .card_grab_last_extent()
            .and_then(|(fw, fh)| {
                if salon {
                    crate::card_capture_logic::salon_crop_box(fw, fh)
                } else {
                    crate::card_capture_logic::crop_box(fw, fh, side, fov)
                }
            })
            .map(|[l, t, r, b]| [l, t, r - l, b - t]);
        host.gpu_ext().card_grab_request_cropped(seq, rect);
    }
}

/// Registers (or clears) the callback the host calls when a copy is ready.
pub fn set_notify(wake: Option<unsafe extern "C" fn(usize)>) {
    if let Some(host) = crate::host() {
        unsafe {
            host.gpu_ext().card_grab_set_notify(wake, 0);
        }
    }
}

/// A finished copy is waiting for `take_ready`.
pub fn has_ready() -> bool {
    crate::host().is_some_and(|h| h.gpu_ext().card_grab_has_ready())
}

/// The finished copy, if there is one. The host's own crop is kept when it matches the picture, else the box is cut here.
pub fn take_ready() -> Option<Grabbed> {
    let (seq, w, h, gpu_crop, rgba) = crate::host()?.gpu_ext().card_grab_take_cropped()?;
    let expected = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    let (crop, px) = match gpu_crop {
        Some(b) if b[2] == w && b[3] == h && rgba.len() == expected => (b, Some(rgba)),
        _ => {
            let (side, fov) = PARAMS
                .lock()
                .ok()
                .and_then(|p| p.iter().find(|e| e.0 == seq).map(|e| (e.1, e.2)))
                .unwrap_or((0.0, 0.0));
            let salon = crate::probe_logic::SALON_CAPTURE.load(Relaxed);
            let b = if salon {
                crate::card_capture_logic::salon_crop_box(w, h)
            } else {
                crate::card_capture_logic::crop_box(w, h, side, fov)
            };
            match b.map(|[l, t, r, b]| [l, t, r - l, b - t]).filter(|_| rgba.len() == expected) {
                Some(b) => (b, Some(crop(&rgba, w, b))),
                None => ([0, 0, 1, 1], None),
            }
        }
    };
    Some(Grabbed { seq, crop, fmt: RGBA8, px })
}

/// Rows `b[1]..b[1]+b[3]`, columns `b[0]..b[0]+b[2]` of a `w`-wide RGBA8 picture, tightly packed.
fn crop(rgba: &[u8], w: u32, b: [u32; 4]) -> Vec<u8> {
    let [x, y, cw, ch] = b.map(|v| v as usize);
    let stride = w as usize * 4;
    let mut out = Vec::with_capacity(cw * ch * 4);
    for r in y..y + ch {
        out.extend_from_slice(&rgba[r * stride + x * 4..r * stride + (x + cw) * 4]);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn card_grab_crop_rows() {
        let w = 4u32;
        let px: Vec<u8> = (0..(4 * 3 * 4)).map(|v| v as u8).collect();
        let c = super::crop(&px, w, [1, 1, 2, 2]);
        assert_eq!(c.len(), 2 * 2 * 4);
        assert_eq!(&c[..4], &px[(4 + 1) * 4..(4 + 1) * 4 + 4]);
        assert_eq!(&c[8..12], &px[(8 + 1) * 4..(8 + 1) * 4 + 4]);
    }
}
