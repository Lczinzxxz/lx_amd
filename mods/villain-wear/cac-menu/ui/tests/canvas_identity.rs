//! The canvas must draw byte-identical pixels to the reference it was optimised from (`support/canvas_v0.rs`, the
//! canvas before the menu draw speed-ups): every primitive, over opaque and transparent canvases, with and without a
//! clip, at sub-pixel positions, many sizes, radii and alphas.
#[allow(dead_code)]
#[path = "support/canvas_v0.rs"]
mod v0;

use cac_ui::canvas as new;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn f(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (self.next() >> 40) as f32 / (1u64 << 24) as f32 * (hi - lo)
    }
    fn pick<T: Copy>(&mut self, v: &[T]) -> T {
        v[(self.next() % v.len() as u64) as usize]
    }
}

const W: u32 = 140;
const H: u32 = 110;

fn pair(opaque: bool, clip: Option<[f32; 4]>) -> (new::Canvas, v0::Canvas) {
    let mut a = new::Canvas::new(W, H);
    let mut b = v0::Canvas::new(W, H);
    if opaque {
        a.clear(new::Color::rgb(0x20304A));
        b.clear(v0::Color::rgb(0x20304A));
    }
    // a varied backdrop (translucent pixels over transparent ones, opaque over opaque)
    a.fill_rrect(new::Rect::new(3.0, 5.0, 60.0, 40.0), 6.0, new::Color::rgba(0xC08040, 140));
    b.fill_rrect(v0::Rect::new(3.0, 5.0, 60.0, 40.0), 6.0, v0::Color::rgba(0xC08040, 140));
    a.fill_rrect(new::Rect::new(40.0, 30.0, 70.0, 60.0), 12.0, new::Color::rgb(0x70A050));
    b.fill_rrect(v0::Rect::new(40.0, 30.0, 70.0, 60.0), 12.0, v0::Color::rgb(0x70A050));
    if let Some([x, y, w, h]) = clip {
        a.set_clip(new::Rect::new(x, y, w, h));
        b.set_clip(v0::Rect::new(x, y, w, h));
    }
    (a, b)
}

fn cols(r: &mut Rng) -> (new::Color, v0::Color) {
    let hex = (r.next() & 0xFFFFFF) as u32;
    let al = r.pick(&[0u8, 1, 40, 128, 200, 254, 255, 255]);
    (new::Color::rgba(hex, al), v0::Color::rgba(hex, al))
}

#[test]
fn every_primitive_matches_the_reference() {
    let mut r = Rng(0x9E3779B97F4A7C15);
    for case in 0..1500 {
        let opaque = case % 2 == 0;
        let clip = if case % 3 == 0 { Some([r.f(-5.0, 60.0), r.f(-5.0, 50.0), r.f(1.0, 90.0), r.f(1.0, 80.0)]) } else { None };
        let (mut a, mut b) = pair(opaque, clip);
        for _ in 0..6 {
            let (ca, cb) = cols(&mut r);
            let (ca2, cb2) = cols(&mut r);
            let (x, y) = (r.f(-20.0, 130.0), r.f(-20.0, 100.0));
            let (w, h) = (r.pick(&[0.0, 0.7, 2.0, 5.5, 17.3, 40.0, 90.2]) + r.f(0.0, 1.0), r.pick(&[0.0, 1.0, 3.3, 12.0, 33.7, 70.0]) + r.f(0.0, 1.0));
            let rad = r.pick(&[0.0, 0.5, 2.5, 6.0, 11.1, 30.0, 200.0]);
            match r.next() % 9 {
                0 => {
                    a.fill_rrect(new::Rect::new(x, y, w, h), rad, ca);
                    b.fill_rrect(v0::Rect::new(x, y, w, h), rad, cb);
                }
                1 => {
                    a.fill_rrect_gradient(new::Rect::new(x, y, w, h), rad, ca, ca2);
                    b.fill_rrect_gradient(v0::Rect::new(x, y, w, h), rad, cb, cb2);
                }
                2 => {
                    let sw = r.pick(&[0.5, 1.0, 1.5, 2.0, 3.0, 8.0]);
                    a.stroke_rrect(new::Rect::new(x, y, w, h), rad, sw, ca);
                    b.stroke_rrect(v0::Rect::new(x, y, w, h), rad, sw, cb);
                }
                3 => {
                    let (blur, dy) = (r.pick(&[2.0, 6.0, 12.5, 24.0]), r.pick(&[0.0, 1.0, 4.5, 10.0]));
                    // twice: the second draw comes from the cache
                    for _ in 0..2 {
                        a.shadow_rrect(new::Rect::new(x, y, w, h), rad, blur, dy, ca);
                        b.shadow_rrect(v0::Rect::new(x, y, w, h), rad, blur, dy, cb);
                    }
                }
                4 => {
                    let rr = r.pick(&[0.0, 0.4, 1.0, 2.5, 4.0, 6.0, 9.5, 20.0, 41.0]);
                    a.fill_circle(x, y, rr, ca);
                    b.fill_circle(x, y, rr, cb);
                }
                5 => {
                    let (rr, sw) = (r.pick(&[1.0, 3.0, 6.0, 8.5, 20.0]), r.pick(&[0.5, 1.0, 2.0, 4.0]));
                    a.stroke_circle(x, y, rr, sw, ca);
                    b.stroke_circle(x, y, rr, sw, cb);
                }
                6 => {
                    let (x1, y1) = (x + r.f(-40.0, 40.0), y + r.f(-40.0, 40.0));
                    let lw = r.pick(&[0.5, 1.0, 2.0, 3.5]);
                    a.line(x, y, x1, y1, lw, ca);
                    b.line(x, y, x1, y1, lw, cb);
                }
                7 => {
                    let pts: Vec<(f32, f32)> = (0..r.pick(&[3usize, 4, 5])).map(|_| (x + r.f(-15.0, 15.0), y + r.f(-15.0, 15.0))).collect();
                    a.fill_poly(&pts, ca);
                    b.fill_poly(&pts, cb);
                }
                _ => {
                    let (sw, sh) = (r.pick(&[3u32, 9, 20]), r.pick(&[3u32, 8, 21]));
                    let src: Vec<u8> = (0..sw * sh * 4).map(|_| r.next() as u8).collect();
                    a.blit(&src, sw, sh, new::Rect::new(x, y, w.max(1.0), h.max(1.0)), ca);
                    b.blit(&src, sw, sh, v0::Rect::new(x, y, w.max(1.0), h.max(1.0)), cb);
                    let cov: Vec<u8> = (0..sw * sh).map(|_| r.next() as u8).collect();
                    a.blit_coverage(x as i32, y as i32, sw, sh, &cov, ca);
                    b.blit_coverage(x as i32, y as i32, sw, sh, &cov, cb);
                }
            }
            assert!(a.px == b.px, "case {case} diverged (opaque {opaque}, clip {clip:?})");
        }
    }
}
