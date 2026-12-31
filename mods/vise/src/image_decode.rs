//! Picture decoding for game_ui picture overrides (`decode_picture_file` in game_ui.cpp).
//!
//! Upstream decodes with WIC on Windows: the format comes from the file's content, the first
//! frame is taken and converted to 32-bit RGBA, and a side above 2048 is refused. This does the
//! same for the formats WIC decodes out of the box that pictures use: PNG, JPEG, BMP, GIF, TIFF.

use std::ffi::{CStr, c_char, c_void};
use std::fs::File;
use std::io::{Cursor, Read};
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;

fn path_from_cstr(c: &CStr) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        Some(PathBuf::from(std::ffi::OsStr::from_bytes(c.to_bytes())))
    }
    #[cfg(not(unix))]
    {
        c.to_str().ok().map(PathBuf::from)
    }
}

use image::{ImageFormat, ImageReader, Limits};

/// Largest file read, in bytes.
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
/// `picture_override_max_side` in game_ui_runtime.hpp.
const MAX_SIDE: u32 = 2048;
/// Decoder working memory cap: room for a 16-bit RGBA picture at the largest size plus its
/// 8-bit copy.
const MAX_DECODE_ALLOC: u64 = MAX_SIDE as u64 * MAX_SIDE as u64 * 8 * 2;

/// A decoded picture: RGBA8 rows, top to bottom, `width * height * 4` bytes.
#[derive(Debug, PartialEq)]
struct Picture {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

/// Reads a picture file, refusing empty files and files over [`MAX_FILE_BYTES`].
fn read_file(path: &std::path::Path) -> Option<Vec<u8>> {
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    // One byte past the cap tells a too-large file apart from one exactly at it.
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_FILE_BYTES {
        return None;
    }
    Some(bytes)
}

/// Decodes the first frame of a PNG, JPEG, BMP, GIF or TIFF picture to RGBA8. The format is
/// read from the content, not the file name. Refuses sides of 0 or above [`MAX_SIDE`] before
/// the pixels are allocated.
fn decode(bytes: &[u8]) -> Option<Picture> {
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    match reader.format()? {
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Bmp | ImageFormat::Gif | ImageFormat::Tiff => {}
        _ => return None,
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    let mut reader = reader;
    reader.limits(limits);
    let rgba = reader.decode().ok()?.into_rgba8();
    let (width, height) = rgba.dimensions();
    if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
        return None;
    }
    Some(Picture {
        width,
        height,
        rgba: rgba.into_raw(),
    })
}

unsafe extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
}

/// C entry point for game_ui.cpp's `decode_picture_file`. On success `*out_rgba` holds
/// `width * height * 4` bytes the caller releases with [`pengvin_vise_free_image`].
///
/// # Safety
/// `path` must be null or a NUL-terminated string; each out pointer must be null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pengvin_vise_decode_image(
    path: *const c_char,
    out_rgba: *mut *mut u8,
    out_w: *mut u32,
    out_h: *mut u32,
) -> bool {
    if path.is_null() || out_rgba.is_null() || out_w.is_null() || out_h.is_null() {
        return false;
    }
    // SAFETY: the caller guarantees all three out pointers are writable.
    unsafe {
        *out_rgba = std::ptr::null_mut();
        *out_w = 0;
        *out_h = 0;
    }
    // SAFETY: the caller guarantees a NUL-terminated string.
    let path = unsafe { CStr::from_ptr(path) };
    if path.is_empty() {
        return false;
    }
    let Some(path) = path_from_cstr(path) else {
        return false;
    };
    let Ok(Some(picture)) = catch_unwind(AssertUnwindSafe(|| read_file(&path).and_then(|b| decode(&b)))) else {
        return false;
    };
    // SAFETY: malloc takes any size; a null result is handled below.
    let buffer = unsafe { malloc(picture.rgba.len()) }.cast::<u8>();
    if buffer.is_null() {
        return false;
    }
    // SAFETY: `buffer` holds `rgba.len()` bytes and does not overlap the Vec; the out
    // pointers are writable (checked above).
    unsafe {
        std::ptr::copy_nonoverlapping(picture.rgba.as_ptr(), buffer, picture.rgba.len());
        *out_rgba = buffer;
        *out_w = picture.width;
        *out_h = picture.height;
    }
    true
}

/// Releases a buffer from [`pengvin_vise_decode_image`]; null is ignored.
///
/// # Safety
/// `ptr` must be null or a buffer [`pengvin_vise_decode_image`] returned and not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pengvin_vise_free_image(ptr: *mut u8) {
    // SAFETY: the caller passes a malloc'd buffer from pengvin_vise_decode_image, or null.
    unsafe { free(ptr.cast()) }
}

/// Encodes an RGBA8 image (cropped to `crop_x..crop_x+crop_w`, `crop_y..crop_y+crop_h`, then
/// resized to `dst_w x dst_h`) to PNG bytes for `vise.screen` (`png_export.cpp`).
/// On success `*out_png` holds `*out_len` bytes released with [`pengvin_vise_free_image`].
///
/// # Safety
/// `rgba` must point to `src_w * src_h * 4` readable bytes; `out_png` and `out_len` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pengvin_vise_encode_png_rgba(
    rgba: *const u8,
    src_w: u32,
    src_h: u32,
    crop_x: u32,
    crop_y: u32,
    crop_w: u32,
    crop_h: u32,
    dst_w: u32,
    dst_h: u32,
    out_png: *mut *mut u8,
    out_len: *mut usize,
) -> bool {
    if rgba.is_null() || out_png.is_null() || out_len.is_null() {
        return false;
    }
    // SAFETY: caller guarantees out pointers are writable.
    unsafe {
        *out_png = std::ptr::null_mut();
        *out_len = 0;
    }
    if src_w == 0
        || src_h == 0
        || src_w > 4096
        || src_h > 4096
        || crop_w == 0
        || crop_h == 0
        || dst_w == 0
        || dst_h == 0
        || dst_w > 4096
        || dst_h > 4096
        || crop_w > src_w
        || crop_h > src_h
        || crop_x > src_w - crop_w
        || crop_y > src_h - crop_h
    {
        return false;
    }
    let Some(total) = (src_w as usize)
        .checked_mul(src_h as usize)
        .and_then(|n| n.checked_mul(4))
    else {
        return false;
    };
    // SAFETY: caller guarantees `rgba` covers `src_w * src_h * 4` bytes.
    let src_slice = unsafe { std::slice::from_raw_parts(rgba, total) };
    let Ok(Some(png_bytes)) = catch_unwind(AssertUnwindSafe(|| {
        let mut cropped = Vec::with_capacity(crop_w as usize * crop_h as usize * 4);
        let row_stride = src_w as usize * 4;
        let crop_bytes = crop_w as usize * 4;
        for y in 0..crop_h as usize {
            let start = (crop_y as usize + y) * row_stride + crop_x as usize * 4;
            cropped.extend_from_slice(&src_slice[start..start + crop_bytes]);
        }
        let img = image::RgbaImage::from_raw(crop_w, crop_h, cropped)?;
        let final_img = if dst_w != crop_w || dst_h != crop_h {
            image::imageops::resize(&img, dst_w, dst_h, image::imageops::FilterType::CatmullRom)
        } else {
            img
        };
        let mut out = Cursor::new(Vec::new());
        final_img.write_to(&mut out, ImageFormat::Png).ok()?;
        let buf = out.into_inner();
        if buf.is_empty() || buf.len() > 160 * 1024 * 1024 {
            return None;
        }
        Some(buf)
    })) else {
        return false;
    };
    // SAFETY: malloc accepts any size; null handled below.
    let buffer = unsafe { malloc(png_bytes.len()) }.cast::<u8>();
    if buffer.is_null() {
        return false;
    }
    // SAFETY: buffer holds `png_bytes.len()` bytes and out pointers are writable.
    unsafe {
        std::ptr::copy_nonoverlapping(png_bytes.as_ptr(), buffer, png_bytes.len());
        *out_png = buffer;
        *out_len = png_bytes.len();
    }
    true
}

/// The first frame's size from the file's header, for ViceHook's `vicehook_image_info` (WIC's
/// `GetFrame(0)->GetSize` upstream). Same formats as [`decode`], read from the content; no
/// pixels are decoded.
fn header_size(path: &std::path::Path) -> Option<(u32, u32)> {
    let reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    match reader.format()? {
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Bmp | ImageFormat::Gif | ImageFormat::Tiff => {}
        _ => return None,
    }
    reader.into_dimensions().ok()
}

/// How many GIF frames, from the first, decode with neither side above `max_side`: WIC's frame
/// count up to the first frame `wic_frame_bgra` fails on, which ends upstream's `compose_gif`.
/// Stops after `max_frames`.
fn gif_frames_that_decode(bytes: &[u8], max_frames: usize, max_side: u32) -> usize {
    use image::AnimationDecoder;
    use image::codecs::gif::GifDecoder;
    let Ok(decoder) = GifDecoder::new(Cursor::new(bytes)) else {
        return 0;
    };
    decoder
        .into_frames()
        .take(max_frames)
        .take_while(|frame| {
            frame.as_ref().is_ok_and(|f| {
                let (w, h) = f.buffer().dimensions();
                (1..=max_side).contains(&w) && (1..=max_side).contains(&h)
            })
        })
        .count()
}

/// C entry point for `vicehook_image_info`'s still pictures: the first frame's size, without
/// decoding pixels. False when the file is unreadable or not a PNG, JPEG, BMP, GIF or TIFF.
///
/// # Safety
/// `path` must be null or a NUL-terminated string; each out pointer must be null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pengvin_vise_image_size(path: *const c_char, out_w: *mut u32, out_h: *mut u32) -> bool {
    if path.is_null() || out_w.is_null() || out_h.is_null() {
        return false;
    }
    // SAFETY: the caller guarantees a NUL-terminated string.
    let path = unsafe { CStr::from_ptr(path) };
    if path.is_empty() {
        return false;
    }
    let Some(path) = path_from_cstr(path) else {
        return false;
    };
    let Ok(Some((w, h))) = catch_unwind(AssertUnwindSafe(|| header_size(&path))) else {
        return false;
    };
    // SAFETY: both out pointers are writable (checked above).
    unsafe {
        *out_w = w;
        *out_h = h;
    }
    true
}

/// C entry point for `vicehook_image_info`'s animated GIFs: see [`gif_frames_that_decode`].
///
/// # Safety
/// `bytes` must be null or point at `len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pengvin_vise_gif_frames_that_decode(
    bytes: *const u8,
    len: usize,
    max_frames: u32,
    max_side: u32,
) -> u32 {
    if bytes.is_null() || len == 0 {
        return 0;
    }
    // SAFETY: the caller guarantees `len` readable bytes at `bytes`.
    let bytes = unsafe { std::slice::from_raw_parts(bytes, len) };
    catch_unwind(AssertUnwindSafe(|| gif_frames_that_decode(bytes, max_frames as usize, max_side)))
        .map_or(0, |n| n as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::bmp::BmpEncoder;
    use image::codecs::gif::GifEncoder;
    use image::codecs::jpeg::JpegEncoder;
    use image::codecs::png::PngEncoder;
    use image::{Delay, Frame, ImageEncoder, RgbaImage};

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    /// A picture whose pixels differ by position, so a wrong row order or channel order fails.
    fn pattern(width: u32, height: u32) -> RgbaImage {
        RgbaImage::from_fn(width, height, |x, y| image::Rgba([(x * 40) as u8, (y * 60) as u8, 200, 255]))
    }

    fn solid(width: u32, height: u32, rgba: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(width, height, image::Rgba(rgba))
    }

    fn png(img: &RgbaImage) -> Vec<u8> {
        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(img, img.width(), img.height(), image::ExtendedColorType::Rgba8)
            .unwrap();
        out
    }

    fn jpeg(img: &RgbaImage) -> Vec<u8> {
        let rgb = image::DynamicImage::ImageRgba8(img.clone()).into_rgb8();
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, 100)
            .write_image(&rgb, rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8)
            .unwrap();
        out
    }

    fn bmp(img: &RgbaImage) -> Vec<u8> {
        let mut out = Vec::new();
        BmpEncoder::new(&mut out)
            .write_image(img, img.width(), img.height(), image::ExtendedColorType::Rgba8)
            .unwrap();
        out
    }

    fn gif(frames: &[RgbaImage]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut out);
            encoder
                .encode_frames(
                    frames
                        .iter()
                        .map(|f| Frame::from_parts(f.clone(), 0, 0, Delay::from_numer_denom_ms(100, 1))),
                )
                .unwrap();
        }
        out
    }

    fn tiff(pages: &[RgbaImage]) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        let mut encoder = tiff::encoder::TiffEncoder::new(&mut out).unwrap();
        for page in pages {
            encoder
                .write_image::<tiff::encoder::colortype::RGBA8>(page.width(), page.height(), page.as_raw())
                .unwrap();
        }
        out.into_inner()
    }

    /// Largest per-channel difference between two RGBA buffers.
    fn max_channel_diff(a: &[u8], b: &[u8]) -> u8 {
        a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0)
    }

    #[test]
    fn decodes_each_format_first_frame_to_rgba() {
        let pat = pattern(5, 3);
        let red = solid(4, 2, RED);
        let blue = solid(4, 2, BLUE);
        // (name, bytes, expected picture, per-channel tolerance)
        let cases: [(&str, Vec<u8>, &RgbaImage, u8); 7] = [
            ("png", png(&pat), &pat, 0),
            ("bmp", bmp(&pat), &pat, 0),
            ("tiff", tiff(std::slice::from_ref(&pat)), &pat, 0),
            ("gif", gif(std::slice::from_ref(&red)), &red, 0),
            ("jpeg", jpeg(&red), &red, 8),
            ("gif, two frames", gif(&[red.clone(), blue.clone()]), &red, 0),
            ("tiff, two pages", tiff(&[red.clone(), blue.clone()]), &red, 0),
        ];
        for (name, bytes, want, tolerance) in cases {
            let got = decode(&bytes).unwrap_or_else(|| panic!("{name}: refused"));
            assert_eq!((got.width, got.height), want.dimensions(), "{name}");
            assert_eq!(got.rgba.len(), want.as_raw().len(), "{name}");
            let diff = max_channel_diff(&got.rgba, want.as_raw());
            assert!(diff <= tolerance, "{name}: pixels off by {diff}");
        }
    }

    #[test]
    fn refuses_bad_input() {
        let cases: [(&str, Vec<u8>); 6] = [
            ("empty", Vec::new()),
            ("garbage", b"not a picture at all, just text".to_vec()),
            ("png header only", png(&solid(2, 2, RED))[..20].to_vec()),
            ("png 2049 wide", png(&solid(MAX_SIDE + 1, 1, RED))),
            ("bmp 2049 tall", bmp(&solid(1, MAX_SIDE + 1, RED))),
            ("tiff 2049 wide", tiff(&[solid(MAX_SIDE + 1, 1, RED)])),
        ];
        for (name, bytes) in cases {
            assert_eq!(decode(&bytes), None, "{name}");
        }
    }

    #[test]
    fn accepts_the_largest_side() {
        let got = decode(&png(&solid(MAX_SIDE, 1, BLUE))).expect("2048 wide refused");
        assert_eq!((got.width, got.height), (MAX_SIDE, 1));
        assert_eq!(&got.rgba[..4], &BLUE);
    }

    #[test]
    fn format_comes_from_content_not_name() {
        let dir = std::env::temp_dir().join(format!("vise-image-decode-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A TIFF named .png decodes, as with WIC.
        let path = dir.join("picture.png");
        std::fs::write(&path, tiff(&[solid(3, 2, BLUE)])).unwrap();
        let got = read_file(&path).and_then(|b| decode(&b));
        std::fs::remove_dir_all(&dir).unwrap();
        let got = got.expect("tiff content refused");
        assert_eq!((got.width, got.height), (3, 2));
        assert_eq!(&got.rgba[..4], &BLUE);
    }

    #[test]
    fn c_entry_points_return_pixels_and_free() {
        let dir = std::env::temp_dir().join(format!("vise-image-decode-c-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("good.bmp");
        let bad = dir.join("bad.png");
        std::fs::write(&good, bmp(&pattern(2, 2))).unwrap();
        std::fs::write(&bad, b"garbage").unwrap();
        let missing = dir.join("missing.png");
        let cstr = |p: &std::path::Path| {
            #[cfg(unix)]
            {
                std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap()
            }
            #[cfg(not(unix))]
            {
                std::ffi::CString::new(p.to_str().unwrap()).unwrap()
            }
        };

        let mut rgba: *mut u8 = std::ptr::null_mut();
        let (mut w, mut h) = (7u32, 7u32);
        // SAFETY: valid C string and writable out pointers.
        let ok = unsafe { pengvin_vise_decode_image(cstr(&good).as_ptr(), &mut rgba, &mut w, &mut h) };
        assert!(ok);
        assert_eq!((w, h), (2, 2));
        // SAFETY: on success `rgba` holds w * h * 4 bytes.
        let pixels = unsafe { std::slice::from_raw_parts(rgba, 16) }.to_vec();
        // SAFETY: buffer from pengvin_vise_decode_image, freed once.
        unsafe { pengvin_vise_free_image(rgba) };
        assert_eq!(pixels, pattern(2, 2).into_raw());

        for path in [&bad, &missing] {
            let mut rgba: *mut u8 = std::ptr::dangling_mut();
            let (mut w, mut h) = (7u32, 7u32);
            // SAFETY: valid C string and writable out pointers.
            let ok = unsafe { pengvin_vise_decode_image(cstr(path).as_ptr(), &mut rgba, &mut w, &mut h) };
            assert!(!ok, "{}", path.display());
            assert!(rgba.is_null());
            assert_eq!((w, h), (0, 0));
        }
        std::fs::remove_dir_all(&dir).unwrap();

        // SAFETY: null arguments are refused before any use.
        assert!(!unsafe { pengvin_vise_decode_image(std::ptr::null(), &mut rgba, &mut w, &mut h) });
        // SAFETY: null is ignored.
        unsafe { pengvin_vise_free_image(std::ptr::null_mut()) };
    }

    #[test]
    fn image_size_reads_the_header_of_each_format() {
        let dir = std::env::temp_dir().join(format!("vise-image-size-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cstr = |p: &std::path::Path| {
            #[cfg(unix)]
            {
                std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap()
            }
            #[cfg(not(unix))]
            {
                std::ffi::CString::new(p.to_str().unwrap()).unwrap()
            }
        };
        // Sides above decode's 2048 still report: ViceHook's own cap is 65535.
        let cases: [(&str, Vec<u8>, (u32, u32)); 4] = [
            ("a.png", png(&solid(MAX_SIDE + 3, 2, RED)), (MAX_SIDE + 3, 2)),
            ("b.jpg", jpeg(&solid(6, 5, RED)), (6, 5)),
            ("c.gif", gif(&[solid(4, 3, RED), solid(4, 3, BLUE)]), (4, 3)),
            ("d.png", tiff(&[solid(7, 1, BLUE)]), (7, 1)),
        ];
        for (name, bytes, want) in cases {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            let (mut w, mut h) = (0u32, 0u32);
            // SAFETY: valid C string and writable out pointers.
            assert!(unsafe { pengvin_vise_image_size(cstr(&path).as_ptr(), &mut w, &mut h) }, "{name}");
            assert_eq!((w, h), want, "{name}");
        }
        let bad = dir.join("bad.png");
        std::fs::write(&bad, b"garbage").unwrap();
        let (mut w, mut h) = (9u32, 9u32);
        // SAFETY: valid C string and writable out pointers.
        assert!(!unsafe { pengvin_vise_image_size(cstr(&bad).as_ptr(), &mut w, &mut h) });
        assert_eq!((w, h), (9, 9));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn gif_frames_count_up_to_the_first_failure_and_the_caps() {
        let three = gif(&[solid(4, 3, RED), solid(4, 3, BLUE), solid(4, 3, RED)]);
        let count = |bytes: &[u8], max_frames: u32, max_side: u32| {
            // SAFETY: `bytes` is a live slice of `len` bytes.
            unsafe { pengvin_vise_gif_frames_that_decode(bytes.as_ptr(), bytes.len(), max_frames, max_side) }
        };
        assert_eq!(count(&three, 64, 8192), 3);
        assert_eq!(count(&three, 2, 8192), 2);
        assert_eq!(count(&three, 64, 3), 0, "a frame wider than the cap ends the count");
        // Cut inside the last frame: the frames before it still count.
        let last = three.len() - 8;
        assert_eq!(count(&three[..last], 64, 8192), 2);
        assert_eq!(count(b"GIF89a junk", 64, 8192), 0);
        assert_eq!(count(&png(&solid(2, 2, RED)), 64, 8192), 0);
        // SAFETY: null is refused before any read.
        assert_eq!(unsafe { pengvin_vise_gif_frames_that_decode(std::ptr::null(), 4, 64, 8192) }, 0);
    }
}
