//! LX startup artwork, drawn by the DXR renderer's existing overlay.
use std::io::Cursor;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const DURATION: Duration = Duration::from_secs(3);
static START: OnceLock<Option<Instant>> = OnceLock::new();
static FINISHED: AtomicBool = AtomicBool::new(false);

pub(super) fn advance() {
    if FINISHED.load(Ordering::Relaxed) {
        return;
    }
    let start = START.get_or_init(|| {
        let theme = std::env::var("LX_DXR_SPLASH").ok()?;
        let (png, background) = match theme.as_str() {
            "normal" => (include_bytes!("splash-lx.png").as_slice(), [0x11, 0x11, 0x11]),
            "christmas" => (include_bytes!("splash-lx-natal.png").as_slice(), [0x3a, 0x15, 0x19]),
            _ => return None,
        };
        let mut decoder = png::Decoder::new(Cursor::new(png));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().ok()?;
        let mut logo = vec![0; reader.output_buffer_size()?];
        let info = reader.next_frame(&mut logo).ok()?;
        let channels = match info.color_type {
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
            _ => return None,
        };
        if info.width == 0 || info.height == 0 {
            return None;
        }
        super::put_content(
            super::Place::Boot,
            super::Content::Painted(std::sync::Arc::new(move |width, height| {
                picture(width, height, &logo, (info.width, info.height), channels, background)
            })),
        );
        tracing::info!(theme, "LX: startup artwork shown");
        Some(Instant::now())
    });
    match start {
        None => FINISHED.store(true, Ordering::Relaxed),
        Some(start) if start.elapsed() >= DURATION => {
            super::take_away(super::Place::Boot);
            FINISHED.store(true, Ordering::Relaxed);
        }
        Some(_) => {}
    }
}

fn picture(
    width: u32,
    height: u32,
    logo: &[u8],
    (logo_width, logo_height): (u32, u32),
    channels: usize,
    background: [u8; 3],
) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    if width < 32 || height < 32 || u64::from(width) * u64::from(height) > 16_777_216 {
        return None;
    }
    let aspect = logo_width as f64 / logo_height as f64;
    let drawn_h = (f64::from(height) * (803.0 / 1080.0))
        .min(f64::from(width) * 0.86 / aspect).round().max(1.0) as u32;
    let drawn_w = ((f64::from(drawn_h) * aspect).round() as u32).clamp(1, width);
    let top = ((height - drawn_h) * 74) / (1080 - 803);
    let left = (width - drawn_w) / 2;
    let [r, g, b] = background;
    let mut picture = vec![[r, g, b, 255]; (width * height) as usize];
    for y in 0..drawn_h {
        let cy = y * logo_height / drawn_h;
        let screen = ((y + top) * width + left) as usize;
        for x in 0..drawn_w {
            let cx = x * logo_width / drawn_w;
            let pos = ((cy * logo_width + cx) as usize) * channels;
            let alpha = if channels == 4 { u16::from(logo[pos + 3]) } else { 255 };
            let pixel = &mut picture[screen + x as usize];
            for channel in 0..3 {
                pixel[channel] = ((u16::from(logo[pos + channel]) * alpha
                    + u16::from(background[channel]) * (255 - alpha) + 127) / 255) as u8;
            }
        }
    }
    Some((width, height, picture))
}
