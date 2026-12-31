//! The fast paths of the canvas (full-coverage runs of rounded shapes, picture blits) must give the same pixels as the
//! plain per-pixel `blend` they replace, on opaque and transparent canvases, with and without a clip.

use cac_ui::canvas::{Canvas, Color, Rect};

fn sdf(r: &Rect, rad: f32, px: f32, py: f32) -> f32 {
    let cx = r.x + r.w / 2.0;
    let cy = r.y + r.h / 2.0;
    let rad = rad.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
    let qx = (px - cx).abs() - (r.w / 2.0 - rad);
    let qy = (py - cy).abs() - (r.h / 2.0 - rad);
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - rad
}

fn base(w: u32, h: u32, opaque: bool) -> Canvas {
    let mut cv = Canvas::new(w, h);
    if opaque {
        cv.clear(Color::rgb(0x20304A));
    }
    cv.fill_rrect(Rect::new(3.0, 5.0, 17.0, 11.0), 3.0, Color::rgba(0xC08040, 140));
    cv
}

#[test]
fn rounded_fills_match_per_pixel_blend() {
    let (w, h) = (96u32, 80u32);
    let shapes = [Rect::new(10.3, 8.6, 60.0, 60.0), Rect::new(5.0, 6.5, 80.2, 33.3), Rect::new(20.0, 10.0, 41.0, 41.0)];
    for opaque in [true, false] {
        for c in [Color::rgb(0xE0B060), Color::rgba(0x3060E0, 120), Color::rgba(0xFFFFFF, 1)] {
            for clip in [None, Some(Rect::new(14.2, 12.7, 40.4, 33.9))] {
                for r in shapes {
                    for rad in [0.0, 4.5, 30.0, 100.0] {
                        let mut got = base(w, h, opaque);
                        let mut want = base(w, h, opaque);
                        if let Some(cl) = clip {
                            got.set_clip(cl);
                            want.set_clip(cl);
                        }
                        got.fill_rrect(r, rad, c);
                        let rr = rad.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
                        for y in 0..h as i32 {
                            for x in 0..w as i32 {
                                want.blend(x, y, c, 0.5 - sdf(&r, rr, x as f32 + 0.5, y as f32 + 0.5));
                            }
                        }
                        // the straight middle of a rectangle is the integer span (not `blend`'s float): allow 1
                        let off = got.px.iter().zip(&want.px).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap();
                        assert!(off <= 1, "opaque {opaque} colour {c:?} clip {clip:?} rect {r:?} radius {rad}: off by {off}");
                    }
                }
            }
        }
    }
}

#[test]
fn blit_matches_the_per_pixel_reference() {
    let (sw, sh) = (23u32, 17u32);
    let src: Vec<u8> = (0..sw * sh * 4).map(|i| ((i * 37 + i / 7 * 11) % 251) as u8).collect();
    let (w, h) = (80u32, 64u32);
    for opaque in [true, false] {
        for tint in [Color::rgb(0xFFFFFF), Color::rgba(0xA0C0FF, 150)] {
            for clip in [None, Some(Rect::new(9.4, 7.7, 30.0, 25.5))] {
                for dst in [Rect::new(5.3, 4.1, 40.7, 31.2), Rect::new(-6.0, 10.0, 20.5, 14.5), Rect::new(30.0, 20.2, 14.0, 11.0)] {
                    let mut got = base(w, h, opaque);
                    let mut want = base(w, h, opaque);
                    if let Some(cl) = clip {
                        got.set_clip(cl);
                        want.set_clip(cl);
                    }
                    got.blit(&src, sw, sh, dst, tint);
                    reference_blit(&mut want, &src, sw, sh, dst, tint);
                    assert_eq!(got.px, want.px, "opaque {opaque} tint {tint:?} clip {clip:?} dst {dst:?}");
                }
            }
        }
    }
}

fn reference_blit(cv: &mut Canvas, src: &[u8], sw: u32, sh: u32, dst: Rect, tint: Color) {
    let area = dst.intersect(&cv.clip());
    if area.w <= 0.0 || area.h <= 0.0 {
        return;
    }
    let texel = |x: i32, y: i32| -> [f32; 4] {
        let x = x.clamp(0, sw as i32 - 1) as usize;
        let y = y.clamp(0, sh as i32 - 1) as usize;
        let i = (y * sw as usize + x) * 4;
        let a = src[i + 3] as f32 / 255.0;
        [src[i] as f32 * a, src[i + 1] as f32 * a, src[i + 2] as f32 * a, a]
    };
    let (kx, ky) = (sw as f32 / dst.w, sh as f32 / dst.h);
    let tr = [tint.r as f32 / 255.0, tint.g as f32 / 255.0, tint.b as f32 / 255.0, tint.a as f32 / 255.0];
    for py in area.y.floor() as i32..(area.y + area.h).ceil() as i32 {
        let cy = ((py as f32 + 1.0).min(dst.bottom()) - (py as f32).max(dst.y)).clamp(0.0, 1.0);
        let v = (py as f32 + 0.5 - dst.y) * ky - 0.5;
        let (y0, fy) = (v.floor() as i32, v - v.floor());
        for px in area.x.floor() as i32..(area.x + area.w).ceil() as i32 {
            let cx = ((px as f32 + 1.0).min(dst.right()) - (px as f32).max(dst.x)).clamp(0.0, 1.0);
            if cx * cy <= 0.0 {
                continue;
            }
            let u = (px as f32 + 0.5 - dst.x) * kx - 0.5;
            let (x0, fx) = (u.floor() as i32, u - u.floor());
            let (a, b, c, d) = (texel(x0, y0), texel(x0 + 1, y0), texel(x0, y0 + 1), texel(x0 + 1, y0 + 1));
            let mut p = [0f32; 4];
            for k in 0..4 {
                let top = a[k] + (b[k] - a[k]) * fx;
                let bot = c[k] + (d[k] - c[k]) * fx;
                p[k] = top + (bot - top) * fy;
            }
            if p[3] <= 0.0 {
                continue;
            }
            let col = |k: usize| (p[k] / p[3] * tr[k]).round().clamp(0.0, 255.0) as u8;
            let out = Color { r: col(0), g: col(1), b: col(2), a: (p[3] * tr[3] * 255.0).round().clamp(0.0, 255.0) as u8 };
            cv.blend(px, py, out, cx * cy);
        }
    }
}
