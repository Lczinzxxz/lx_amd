//! Rounded-rectangle and circle outlines: the row runs (one coverage along a straight edge, the skipped inside of
//! the ring, reused results along alike pixels) must give exactly the pixels of `blend` at every pixel.

use cac_ui::canvas::{Canvas, Color, Rect};

/// The canvas's signed distance to a rounded rectangle, per pixel centre.
fn sdf(r: &Rect, rad: f32, px: f32, py: f32) -> f32 {
    let cx = r.x + r.w / 2.0;
    let cy = r.y + r.h / 2.0;
    let rad = rad.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
    let qx = (px - cx).abs() - (r.w / 2.0 - rad);
    let qy = (py - cy).abs() - (r.h / 2.0 - rad);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - rad
}

/// A background mixing opaque, transparent and translucent pixels, in runs of alike pixels and in noise.
fn background(w: u32, h: u32, seed: u32) -> Canvas {
    let mut cv = Canvas::new(w, h);
    let mut s = seed.wrapping_mul(2654435761).max(1);
    for y in 0..h {
        for x in 0..w {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            let band = (y / 7 + seed) % 4;
            let p: [u8; 4] = match band {
                0 => [30, 40, 50, 255],
                1 => [0, 0, 0, 0],
                2 => [90, 60, 30, if x < w / 2 { 235 } else { 120 }],
                _ => [s as u8, (s >> 8) as u8, (s >> 16) as u8, [0, 255, (s >> 24) as u8][(s % 3) as usize]],
            };
            let i = ((y * w + x) * 4) as usize;
            cv.px[i..i + 4].copy_from_slice(&p);
        }
    }
    cv
}

fn check(r: Rect, rad: f32, sw: f32, c: Color, clip: Option<Rect>, seed: u32) {
    let (w, h) = (96, 80);
    let mut got = background(w, h, seed);
    let mut want = background(w, h, seed);
    if let Some(cl) = clip {
        got.set_clip(cl);
        want.set_clip(cl);
    }
    got.stroke_rrect(r, rad, sw, c);
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let d = sdf(&r, rad, x as f32 + 0.5, y as f32 + 0.5);
            want.blend(x, y, c, (0.5 - d).min(0.5 + d + sw));
        }
    }
    if let Some(i) = (0..got.px.len()).find(|&i| got.px[i] != want.px[i]) {
        let p = i / 4;
        panic!("rect {r:?} rad {rad} w {sw} clip {clip:?}: pixel ({},{}) {:?}, want {:?}", p as u32 % w, p as u32 / w, &got.px[p * 4..p * 4 + 4], &want.px[p * 4..p * 4 + 4]);
    }
}

#[test]
fn outlines_match_blending_every_pixel() {
    let colours = [Color { r: 240, g: 220, b: 180, a: 255 }, Color { r: 255, g: 255, b: 255, a: 65 }, Color { r: 10, g: 20, b: 30, a: 190 }];
    for k in 0..24u32 {
        let f = k as f32 * 0.37;
        let c = colours[k as usize % colours.len()];
        // rounded rectangles: wide, tall, square cornered, fully rounded, thin and thick outlines
        for (r, rad, sw) in [
            (Rect::new(6.3 + f, 5.7, 70.2, 40.6), 12.0, 2.0),
            (Rect::new(10.0, 4.4 + f, 30.5, 66.0), 8.5, 1.5),
            (Rect::new(3.0 + f, 9.0 + f, 60.0, 22.0), 0.0, 1.0),
            (Rect::new(8.6, 12.2, 72.0, 24.0 + f), 40.0, 3.0),
            (Rect::new(20.0 + f, 20.0, 40.0, 30.0), 6.0, 14.0),
        ] {
            check(r, rad, sw, c, None, k);
        }
        // circles, from icon size to wheel size
        for (cx, cy, rr, sw) in [(20.0 + f, 20.0, 3.5, 1.1), (48.0, 40.0 + f, 11.0, 2.0), (48.3, 39.6, 30.0 + f, 3.2), (40.0, 40.0, 8.0, 8.0)] {
            check(Rect::new(cx - rr, cy - rr, rr * 2.0, rr * 2.0), rr, sw, c, None, k + 7);
        }
        // clips with fractional edges across the outline
        let clip = Rect::new(4.0 + f * 2.0, 3.0 + f, 37.25, 29.5);
        check(Rect::new(6.3, 5.7, 70.2, 40.6), 12.0, 2.0, c, Some(clip), k);
        check(Rect::new(18.0, 10.0, 40.0, 40.0), 20.0, 2.5, c, Some(clip), k);
    }
}
