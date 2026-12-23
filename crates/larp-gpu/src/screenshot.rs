//! Screenshots the title asks for (`XAppCaptureTakeScreenshot`, in
//! `larp_hle`): the next frame the host presents is copied into a
//! read-back buffer on its present list, which then runs at once, and its
//! rows are saved as a PNG at the path asked for, on a thread of their own.
//!
//! shortcut: the frame after the call, not the one on screen at the call
//! (a flip-model back buffer holds nothing once presented); the title's
//! next frame is what it drew for the photo, give or take its interface.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// Shots that may be waiting for a frame or being encoded at once. Each holds
/// tens of megabytes at 4K, so repeated presses are refused beyond this.
const MOST: usize = 2;

static OUTSTANDING: AtomicUsize = AtomicUsize::new(0);
static PENDING: Mutex<Vec<Ticket>> = Mutex::new(Vec::new());

/// A shot from the request until its file is written or given up: dropping it,
/// on any path, frees its place.
pub(crate) struct Ticket {
    pub(crate) path: PathBuf,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        OUTSTANDING.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Asks for the next presented frame to be saved as a PNG at `path`. False,
/// and nothing is asked, with [`MOST`] shots still on their way.
pub fn request(path: PathBuf) -> bool {
    if OUTSTANDING.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < MOST).then_some(n + 1)).is_err() {
        return false;
    }
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).push(Ticket { path });
    true
}

/// The shot to take of the frame being presented now, if one is asked for
/// (one per frame).
pub(crate) fn take() -> Option<Ticket> {
    if OUTSTANDING.load(Ordering::Acquire) == 0 {
        return None;
    }
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    (!pending.is_empty()).then(|| pending.remove(0))
}

/// The bytes of a read-back buffer that hold the picture: every row but the
/// last takes `pitch` bytes, the last only its pixels. None when the picture
/// does not lie inside a buffer of `size` bytes.
fn span(offset: u64, width: u32, height: u32, pitch: u32, size: u64) -> Option<(usize, usize)> {
    let row = u64::from(width).checked_mul(4)?;
    if width == 0 || height == 0 || u64::from(pitch) < row {
        return None;
    }
    let len = u64::from(height - 1).checked_mul(u64::from(pitch))?.checked_add(row)?;
    let end = offset.checked_add(len)?;
    (end <= size).then_some((usize::try_from(offset).ok()?, usize::try_from(end).ok()?))
}

/// Saves the frame read back into `buffer` (its copy has run) as an RGB PNG
/// at `path`: the rows are copied out here, encoded and written on a thread
/// of their own. 8-bit RGBA and BGRA, and 10-bit RGB, frames; others are
/// logged and not saved.
pub(crate) fn save(
    ticket: Ticket,
    buffer: &ID3D12Resource,
    footprint: &D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
) {
    let f = footprint.Footprint;
    let (width, height, pitch) = (f.Width as usize, f.Height as usize, f.RowPitch as usize);
    let Some(mut kind) = Kind::of(f.Format) else {
        tracing::warn!(
            format = f.Format.0,
            "screenshot not saved: the frame is not 8- or 10-bit colour"
        );
        return;
    };
    // An HDR10 frame (PQ, BT.2020) is tone mapped to SDR; read as plain
    // 10-bit RGB it comes out washed out.
    if kind == Kind::Rgb10A2 && crate::hdr::hdr_active() {
        kind = Kind::Hdr10;
    }
    // SAFETY: a live buffer of ours.
    let size = unsafe { buffer.GetDesc() }.Width;
    let Some((start, end)) = span(footprint.Offset, f.Width, f.Height, f.RowPitch, size) else {
        tracing::warn!(size, width, height, pitch, "screenshot not saved: the picture does not fit its read-back buffer");
        return;
    };
    let mut data = std::ptr::null_mut();
    let read = D3D12_RANGE { Begin: start, End: end };
    let written = D3D12_RANGE { Begin: 0, End: 0 };
    // SAFETY: the copy has run (the present list was waited for); the range
    // mapped and read ends inside the buffer.
    let rows = unsafe {
        if buffer.Map(0, Some(&read), Some(&mut data)).is_err() {
            tracing::warn!("screenshot not saved: the read-back buffer did not map");
            return;
        }
        if data.is_null() {
            buffer.Unmap(0, Some(&written));
            tracing::warn!("screenshot not saved: the mapped buffer is empty");
            return;
        }
        let rows = std::slice::from_raw_parts(data.cast::<u8>().add(start), end - start).to_vec();
        buffer.Unmap(0, Some(&written));
        rows
    };
    let white = crate::hdr::paper_white();
    let encode = std::thread::Builder::new().name("screenshot".into()).spawn(move || {
        let png = encode_png(
            width as u32,
            height as u32,
            &filtered_rgb(kind, width, height, pitch, &rows, white),
        );
        let path = &ticket.path;
        // A new file only: an existing picture is never written over.
        let saved = std::fs::File::create_new(path).and_then(|mut file| std::io::Write::write_all(&mut file, &png));
        match saved {
            Ok(()) => tracing::info!(path = %path.display(), width, height, "screenshot saved"),
            Err(e) => tracing::warn!(error = %e, path = %path.display(), "screenshot not saved"),
        }
    });
    // A refused thread drops the closure, and with it the ticket.
    if let Err(e) = encode {
        tracing::warn!(error = %e, "screenshot not saved: no thread for it");
    }
}

/// The pixel layouts [`save`] reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Rgba8,
    Bgra8,
    Rgb10A2,
    /// 10-bit HDR10 (PQ, BT.2020), tone mapped to sRGB.
    Hdr10,
}

impl Kind {
    fn of(format: DXGI_FORMAT) -> Option<Kind> {
        Some(match format {
            DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => Kind::Rgba8,
            DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => Kind::Bgra8,
            DXGI_FORMAT_R10G10B10A2_UNORM => Kind::Rgb10A2,
            _ => return None,
        })
    }
}

/// PNG scanlines of 8-bit RGB (filter byte 0, then the pixels) from rows of
/// four-byte pixels `pitch` bytes apart. `white` is the HDR paper white in
/// nits (what SDR white is drawn at), for [`Kind::Hdr10`].
fn filtered_rgb(kind: Kind, width: usize, height: usize, pitch: usize, rows: &[u8], white: f32) -> Vec<u8> {
    let pq = (kind == Kind::Hdr10).then(|| pq_table(white));
    let mut raw = Vec::with_capacity((width * 3 + 1) * height);
    for y in 0..height {
        raw.push(0);
        for p in rows[y * pitch..][..width * 4].chunks_exact(4) {
            match kind {
                Kind::Rgba8 => raw.extend_from_slice(&p[..3]),
                Kind::Bgra8 => raw.extend([p[2], p[1], p[0]]),
                Kind::Rgb10A2 => {
                    let v = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
                    raw.extend([0, 10, 20].map(|shift| ((v >> shift & 0x3ff) >> 2) as u8));
                }
                Kind::Hdr10 => {
                    let v = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
                    let table = pq.as_deref().unwrap_or(&[]);
                    let [r, g, b] = [0, 10, 20].map(|shift| table[(v >> shift & 0x3ff) as usize]);
                    raw.extend(hdr10_to_srgb([r, g, b]));
                }
            }
        }
    }
    raw
}

/// Linear light for each 10-bit PQ code, 1.0 = `white` nits.
fn pq_table(white: f32) -> Vec<f32> {
    let white = if white.is_finite() && white > 1.0 { white } else { 150.0 };
    let (m1, m2) = (2610.0 / 16384.0, 2523.0 / 4096.0 * 128.0);
    let (c1, c2, c3) = (3424.0 / 4096.0, 2413.0 / 4096.0 * 32.0, 2392.0 / 4096.0 * 32.0);
    (0..1024)
        .map(|code| {
            let e = (code as f64 / 1023.0).powf(1.0 / m2);
            let nits = 10_000.0 * ((e - c1).max(0.0) / (c2 - c3 * e)).powf(1.0 / m1);
            (nits / f64::from(white)) as f32
        })
        .collect()
}

/// BT.2020 linear light (1.0 = paper white) to 8-bit sRGB: BT.709
/// primaries, highlights above 0.8 rolled off towards 1, sRGB encoding.
fn hdr10_to_srgb([r, g, b]: [f32; 3]) -> [u8; 3] {
    let rgb = [
        1.6605 * r - 0.5876 * g - 0.0728 * b,
        -0.1246 * r + 1.1329 * g - 0.0083 * b,
        -0.0182 * r - 0.1006 * g + 1.1187 * b,
    ];
    rgb.map(|c| {
        let c = c.max(0.0);
        let c = if c > 0.8 { 0.8 + 0.2 * (1.0 - (-(c - 0.8) / 0.2).exp()) } else { c };
        let s = if c <= 0.003_130_8 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
        (s.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
    })
}

/// A PNG of `w * h` pixels of 8-bit RGB from its scanlines `raw` (each row
/// behind its filter byte).
pub(crate) fn encode_png(w: u32, h: u32, raw: &[u8]) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    header.extend(w.to_be_bytes());
    header.extend(h.to_be_bytes());
    header.extend([8, 2, 0, 0, 0]); // 8-bit RGB
    chunk(&mut png, b"IHDR", &header);
    let mut compressed = vec![0u8; zlib_rs::compress_bound(raw.len())];
    let (idat, rc) = zlib_rs::compress_slice(&mut compressed, raw, zlib_rs::DeflateConfig::new(3));
    debug_assert_eq!(rc, zlib_rs::ReturnCode::Ok);
    chunk(&mut png, b"IDAT", idat);
    chunk(&mut png, b"IEND", &[]);
    png
}

fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    png.extend((data.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend(kind);
    png.extend(data);
    let crc = crc32(&png[start..]);
    png.extend(crc.to_be_bytes());
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Requests are served in order, and only so many at once.
    #[test]
    fn requests_are_bounded_and_taken_in_order() {
        assert!(take().is_none());
        assert!(request(PathBuf::from("a.png")));
        assert!(request(PathBuf::from("b.png")));
        assert!(!request(PathBuf::from("c.png")), "two are on their way");
        let first = take().unwrap();
        assert_eq!(first.path, PathBuf::from("a.png"));
        assert!(!request(PathBuf::from("c.png")), "taken, not yet written");
        drop(first);
        assert!(request(PathBuf::from("c.png")));
        assert_eq!(take().unwrap().path, PathBuf::from("b.png"));
        assert_eq!(take().unwrap().path, PathBuf::from("c.png"));
        assert!(take().is_none());
    }

    /// The last row ends at its pixels, not at the row pitch.
    #[test]
    fn the_span_stops_at_the_last_pixel() {
        // 1366 pixels are 5464 bytes, padded to a pitch of 5632.
        let exact = 767 * 5632 + 1366 * 4;
        assert_eq!(span(0, 1366, 768, 5632, exact), Some((0, exact as usize)));
        assert_eq!(span(0, 1366, 768, 5632, exact - 1), None);
        assert_eq!(span(512, 1366, 768, 5632, exact), None);
        assert_eq!(span(0, 1366, 768, 5000, u64::MAX), None, "a pitch shorter than a row");
        assert_eq!(span(0, 0, 768, 5632, u64::MAX), None);
    }

    /// Each layout comes out as RGB, rows past the width and pitch padding
    /// left out.
    #[test]
    fn pixels_become_rgb_scanlines() {
        let pitch = 12;
        let mut rows = vec![0xee; pitch * 2];
        rows[..8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        rows[pitch..pitch + 8].copy_from_slice(&[9, 10, 11, 12, 13, 14, 15, 16]);
        assert_eq!(
            filtered_rgb(Kind::Rgba8, 2, 2, pitch, &rows, 150.0),
            [0, 1, 2, 3, 5, 6, 7, 0, 9, 10, 11, 13, 14, 15]
        );
        assert_eq!(
            filtered_rgb(Kind::Bgra8, 2, 1, pitch, &rows, 150.0),
            [0, 3, 2, 1, 7, 6, 5]
        );
        // 10-bit: red 0x3ff, green 0x200, blue 0.
        let v: u32 = 0x3ff | 0x200 << 10;
        assert_eq!(
            filtered_rgb(Kind::Rgb10A2, 1, 1, 4, &v.to_le_bytes(), 150.0),
            [0, 255, 128, 0]
        );
        assert_eq!(Kind::of(DXGI_FORMAT_R16G16B16A16_FLOAT), None);
    }

    #[test]
    fn hdr10_shots_are_tone_mapped_not_washed_out() {
        let table = pq_table(150.0);
        // PQ code 0 is black; paper white (150 nits) is near code 565.
        assert_eq!(table[0], 0.0);
        assert!((table[565] - 1.0).abs() < 0.05, "{}", table[565]);
        assert_eq!(hdr10_to_srgb([0.0; 3]), [0, 0, 0]);
        // Paper white grey stays a neutral near-white, not a raised grey.
        let [r, g, b] = hdr10_to_srgb([1.0; 3]);
        assert!(r == g && g == b && r > 235, "{r} {g} {b}");
        // A mid grey (18% of paper white) is a mid sRGB grey, as on screen.
        let [m, _, _] = hdr10_to_srgb([0.18; 3]);
        assert!((110..=125).contains(&m), "{m}");
        // Bright highlights do not clip below them.
        assert_eq!(hdr10_to_srgb([50.0; 3])[0], 255);
        // The read: one pixel of paper white in HDR10.
        let v = 565u32 | 565 << 10 | 565 << 20;
        let raw = filtered_rgb(Kind::Hdr10, 1, 1, 4, &v.to_le_bytes(), 150.0);
        assert!(raw[1] > 235 && raw[1] == raw[2] && raw[2] == raw[3], "{raw:?}");
    }

    /// A PNG's structure: signature, IHDR of the size, a CRC that a
    /// standard CRC-32 check value confirms, and the trailer.
    #[test]
    fn png_files_have_their_structure() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(crc32(b"IEND"), 0xae42_6082, "the PNG check value");
        let png = encode_png(2, 1, &[0, 1, 2, 3, 4, 5, 6]);
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(&png[16..24], &[0, 0, 0, 2, 0, 0, 0, 1]);
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
    }
}
