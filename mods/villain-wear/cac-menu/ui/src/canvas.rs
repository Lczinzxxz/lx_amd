//! A CPU canvas (straight-alpha RGBA, 8 bit) and the few anti-aliased shapes the interface needs.
//! Shapes are drawn from signed distance fields, so edges are smooth at any size. Coordinates are
//! in canvas pixels; the interface layer scales design units before it calls these.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }
    pub fn inset(&self, d: f32) -> Rect {
        Rect::new(self.x + d, self.y + d, (self.w - 2.0 * d).max(0.0), (self.h - 2.0 * d).max(0.0))
    }
    pub fn intersect(&self, o: &Rect) -> Rect {
        let x = self.x.max(o.x);
        let y = self.y.max(o.y);
        let r = self.right().min(o.right());
        let b = self.bottom().min(o.bottom());
        Rect::new(x, y, (r - x).max(0.0), (b - y).max(0.0))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgb(hex: u32) -> Color {
        Color { r: (hex >> 16) as u8, g: (hex >> 8) as u8, b: hex as u8, a: 255 }
    }
    pub const fn rgba(hex: u32, a: u8) -> Color {
        Color { r: (hex >> 16) as u8, g: (hex >> 8) as u8, b: hex as u8, a }
    }
    pub fn with_alpha(self, a: u8) -> Color {
        Color { a, ..self }
    }
    /// `self` scaled in alpha by `k` (0..1).
    pub fn faded(self, k: f32) -> Color {
        Color { a: (self.a as f32 * k.clamp(0.0, 1.0)).round() as u8, ..self }
    }
    pub fn mix(self, o: Color, t: f32) -> Color {
        let t = t.clamp(0.0, 1.0);
        let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Color { r: m(self.r, o.r), g: m(self.g, o.g), b: m(self.b, o.b), a: m(self.a, o.a) }
    }
}

/// One row's per-pixel blend setup (see `Canvas::row_blend`).
struct RowBlend {
    row: usize,
    lo: i32,
    hi: i32,
    c: Color,
    af: f32,
}

pub struct Canvas {
    pub w: u32,
    pub h: u32,
    /// RGBA, row-major, straight alpha. Opaque once `clear` has run.
    pub px: Vec<u8>,
    clip: Rect,
    /// Edge coverage of recent shadows (the chrome casts the same shadows every frame): key = (w, h, rad, blur,
    /// dy, x_phase, y_phase) as bits, value = (rel_bx0, rel_by0, width, coverage 0..=255 per pixel of the bbox)
    /// relative to `(sr.x.floor() as i32, sr.y.floor() as i32)`.
    shadows: Vec<([u32; 7], (i32, i32, i32, Vec<u8>))>,
    /// Reusable scratch buffers for `blit` / `blit_rrect` (eliminates per-call `Vec` allocations).
    blit_cols: Vec<(f32, usize, usize, f32)>,
    blit_rows: [Vec<[f32; 4]>; 2],
    /// Reusable scratch buffer for `downsample_into` (eliminates per-frame thumbnail downsample allocations).
    downsample_buf: Vec<u8>,
    /// Reusable scratch buffer for `fill_poly_scaled`.
    poly_scratch: Vec<(f32, f32)>,
}

/// Shadows remembered by a canvas; the least recently used is dropped beyond this.
const SHADOW_CACHE: usize = 48;

impl Canvas {
    pub fn new(w: u32, h: u32) -> Canvas {
        Canvas {
            w,
            h,
            px: vec![0; (w * h * 4) as usize],
            clip: Rect::new(0.0, 0.0, w as f32, h as f32),
            shadows: Vec::new(),
            blit_cols: Vec::new(),
            blit_rows: [Vec::new(), Vec::new()],
            downsample_buf: Vec::new(),
            poly_scratch: Vec::new(),
        }
    }

    pub fn clear(&mut self, c: Color) {
        for p in self.px.chunks_exact_mut(4) {
            p.copy_from_slice(&[c.r, c.g, c.b, c.a]);
        }
    }

    /// Restricts drawing to `r` (intersected with the canvas) until `reset_clip`.
    pub fn set_clip(&mut self, r: Rect) {
        self.clip = r.intersect(&Rect::new(0.0, 0.0, self.w as f32, self.h as f32));
    }
    pub fn reset_clip(&mut self) {
        self.clip = Rect::new(0.0, 0.0, self.w as f32, self.h as f32);
    }
    pub fn clip(&self) -> Rect {
        self.clip
    }

    /// Blends `c` with coverage `cov` (0..1) at a pixel, inside the clip.
    #[inline]
    pub fn blend(&mut self, x: i32, y: i32, c: Color, cov: f32) {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
            return;
        }
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        if fx < self.clip.x || fy < self.clip.y || fx >= self.clip.right() || fy >= self.clip.bottom() {
            return;
        }
        let a = (c.a as f32 / 255.0) * cov.clamp(0.0, 1.0);
        if a <= 0.0 {
            return;
        }
        let i = ((y as u32 * self.w + x as u32) * 4) as usize;
        Self::over(&mut self.px[i..i + 4], c, a);
    }

    /// What `blend` tests per pixel, resolved once for row `y` and colour `c`: the integer x range the clip and the
    /// canvas leave in that row, and the colour's alpha as a float.
    #[inline]
    fn row_blend(&self, y: i32, c: Color) -> RowBlend {
        let fy = y as f32 + 0.5;
        let (mut lo, mut hi) = (0, 0);
        if y >= 0 && y < self.h as i32 && fy >= self.clip.y && fy < self.clip.bottom() {
            lo = ((self.clip.x - 0.5).ceil() as i32).max(0);
            hi = ((self.clip.right() - 0.5).ceil() as i32).min(self.w as i32);
        }
        RowBlend { row: (y.max(0) as u32 * self.w) as usize * 4, lo, hi, c, af: c.a as f32 / 255.0 }
    }

    /// `blend(x, y, rb.c, cov)` for the row `rb` was made for.
    #[inline(always)]
    fn put(&mut self, rb: &RowBlend, x: i32, cov: f32) {
        if x < rb.lo || x >= rb.hi {
            return;
        }
        let a = rb.af * cov.clamp(0.0, 1.0);
        if a <= 0.0 {
            return;
        }
        let i = rb.row + x as usize * 4;
        Self::over(&mut self.px[i..i + 4], rb.c, a);
    }

    /// Straight-alpha "over" of `c` at alpha `a` (0 < a <= 1) onto one pixel, without bounds or clip tests.
    /// Every value is non-negative, so `+ 0.5` then the saturating cast rounds exactly as `round().clamp(0, 255)`
    /// (without the call `round` costs on baseline x86-64).
    #[inline(always)]
    fn over(d: &mut [u8], c: Color, a: f32) {
        if d[3] == 0 {
            // over a transparent pixel the formula below reduces exactly to the source colour at alpha `a`
            // (the overlay canvas starts transparent, so this is the common case in the game)
            d[..4].copy_from_slice(&[c.r, c.g, c.b, (a * 255.0 + 0.5) as u8]);
            return;
        }
        if d[3] == 255 {
            // over an opaque pixel `a + (1.0 - a)` rounds to exactly 1.0 for every a in (0, 1], so the divide drops out
            let k = 1.0 - a;
            d[0] = (c.r as f32 * a + d[0] as f32 * k + 0.5) as u8;
            d[1] = (c.g as f32 * a + d[1] as f32 * k + 0.5) as u8;
            d[2] = (c.b as f32 * a + d[2] as f32 * k + 0.5) as u8;
            return;
        }
        let da = d[3] as f32 / 255.0;
        let oa = a + da * (1.0 - a);
        if oa <= 0.0 {
            return;
        }
        let k = da * (1.0 - a);
        let inv = 1.0 / oa;
        d[0] = ((c.r as f32 * a + d[0] as f32 * k) * inv + 0.5) as u8;
        d[1] = ((c.g as f32 * a + d[1] as f32 * k) * inv + 0.5) as u8;
        d[2] = ((c.b as f32 * a + d[2] as f32 * k) * inv + 0.5) as u8;
        d[3] = (oa * 255.0 + 0.5) as u8;
    }

    /// `over` at one alpha along a row of pixels. The result depends only on the pixel under it, and a row's pixels
    /// are mostly alike (a panel, a wash), so the last result is reused while the pixel under it repeats.
    #[inline]
    fn over_run(px: &mut [u8], c: Color, a: f32) {
        let (mut last_in, mut last_out) = (None::<[u8; 4]>, [0u8; 4]);
        for d in px.chunks_exact_mut(4) {
            let cur = [d[0], d[1], d[2], d[3]];
            if last_in == Some(cur) {
                d.copy_from_slice(&last_out);
                continue;
            }
            Self::over(d, c, a);
            last_in = Some(cur);
            last_out = [d[0], d[1], d[2], d[3]];
        }
    }

    /// Signed distance to a rounded rectangle (negative inside), per pixel centre.
    fn sdf(r: &Rect, rad: f32, px: f32, py: f32) -> f32 {
        let cx = r.x + r.w / 2.0;
        let cy = r.y + r.h / 2.0;
        let rad = rad.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
        let qx = (px - cx).abs() - (r.w / 2.0 - rad);
        let qy = (py - cy).abs() - (r.h / 2.0 - rad);
        let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
        outside + qx.max(qy).min(0.0) - rad
    }

    fn bounds(&self, r: &Rect, pad: f32) -> (i32, i32, i32, i32) {
        let b = Rect::new(r.x - pad, r.y - pad, r.w + 2.0 * pad, r.h + 2.0 * pad).intersect(&self.clip);
        (b.x.floor() as i32, b.y.floor() as i32, b.right().ceil() as i32, b.bottom().ceil() as i32)
    }

    /// Blends `c` over pixels `x0..x1` of row `y` (clip applied once, no per-pixel checks).
    fn span(&mut self, y: i32, x0: i32, x1: i32, c: Color) {
        if y < 0 || y >= self.h as i32 || c.a == 0 {
            return;
        }
        let fy = y as f32 + 0.5;
        if fy < self.clip.y || fy >= self.clip.bottom() {
            return;
        }
        // the clip test per pixel (centre x + 0.5 in [clip.x, clip.right)) reduced to one integer range per row
        let cx0 = (self.clip.x - 0.5).ceil() as i32;
        let cx1 = (self.clip.right() - 0.5).ceil() as i32;
        let x0 = x0.max(cx0).max(0);
        let x1 = x1.min(cx1).min(self.w as i32);
        if x1 <= x0 {
            return;
        }
        let row = (y as u32 * self.w) as usize * 4;
        let px = &mut self.px[row + x0 as usize * 4..row + x1 as usize * 4];
        if c.a == 255 {
            let p = [c.r, c.g, c.b, 255];
            for d in px.chunks_exact_mut(4) {
                d.copy_from_slice(&p);
            }
            return;
        }
        let a = c.a as u32;
        let ia = 255 - a;
        let (sr, sg, sb) = (c.r as u32 * a + 127, c.g as u32 * a + 127, c.b as u32 * a + 127);
        let af = c.a as f32 / 255.0;
        // the result depends only on the pixel under it, and a run's pixels are mostly alike (a panel, a wash):
        // the last pixel's result is reused while the pixel under it repeats
        let (mut last_in, mut last_out) = (None::<[u8; 4]>, [0u8; 4]);
        for d in px.chunks_exact_mut(4) {
            let cur = [d[0], d[1], d[2], d[3]];
            if last_in == Some(cur) {
                d.copy_from_slice(&last_out);
                continue;
            }
            if cur[3] == 255 {
                d[0] = ((sr + cur[0] as u32 * ia) / 255) as u8;
                d[1] = ((sg + cur[1] as u32 * ia) / 255) as u8;
                d[2] = ((sb + cur[2] as u32 * ia) / 255) as u8;
            } else {
                // pixels that are not opaque take the float blend (the overlay's transparent and translucent areas)
                Self::over(d, c, af);
            }
            last_in = Some(cur);
            last_out = [d[0], d[1], d[2], d[3]];
        }
    }

    /// A row of a rounded rectangle that is not in its straight part, pixels `x0..x1`: `blend` of the signed distance
    /// at every pixel. Between the two rounded ends the distance depends on the row only (the pixel is within the
    /// straight run of the top or bottom edge), so it is computed once there.
    fn corner_row(&mut self, r: &Rect, rad: f32, y: i32, x0: i32, x1: i32, c: Color) {
        let fy = y as f32 + 0.5;
        let rad = rad.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
        let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let qy = (fy - cy).abs() - (r.h / 2.0 - rad);
        let flat = |x: i32| (((x as f32 + 0.5) - cx).abs() - (r.w / 2.0 - rad)) <= 0.0;
        let (mut a, mut b) = (x0, x1);
        if qy > 0.0 {
            while a < x1 && !flat(a) {
                a += 1;
            }
            while b > a && !flat(b - 1) {
                b -= 1;
            }
        } else {
            a = x1;
            b = x1;
        }
        self.sdf_run(r, rad, y, x0, a.min(x1), c);
        if b > a {
            self.blend_run(y, a, b, c, 0.5 - Self::sdf(r, rad, cx, fy));
        }
        self.sdf_run(r, rad, y, b.max(a), x1, c);
    }

    /// `blend` at one coverage over pixels `x0..x1` of row `y` (bounds and clip tested once).
    fn blend_run(&mut self, y: i32, x0: i32, x1: i32, c: Color, cov: f32) {
        let fy = y as f32 + 0.5;
        let al = (c.a as f32 / 255.0) * cov.clamp(0.0, 1.0);
        if al > 0.0 && y >= 0 && y < self.h as i32 && (fy >= self.clip.y && fy < self.clip.bottom()) {
            // the per-pixel clip test (centre x + 0.5 in [clip.x, clip.right)) as one integer range
            let sx0 = x0.max((self.clip.x - 0.5).ceil() as i32).max(0);
            let sx1 = x1.min((self.clip.right() - 0.5).ceil() as i32).min(self.w as i32);
            if sx1 > sx0 {
                let row = (y as u32 * self.w) as usize * 4;
                Self::over_run(&mut self.px[row + sx0 as usize * 4..row + sx1 as usize * 4], c, al);
            }
        }
    }

    /// `blend` of the signed distance at every pixel of `x0..x1` in row `y`. The distance along a row falls to a
    /// minimum at the rectangle's centre and rises after it (every step is monotone), so the pixels whose coverage
    /// is a full 1 form one run: it is found from both ends and filled without computing a distance per pixel.
    fn sdf_run(&mut self, r: &Rect, rad: f32, y: i32, x0: i32, x1: i32, c: Color) {
        let fy = y as f32 + 0.5;
        let cov = |x: i32| 0.5 - Self::sdf(r, rad, x as f32 + 0.5, fy);
        let rb = self.row_blend(y, c);
        let mut x = x0;
        while x < x1 {
            let k = cov(x);
            self.put(&rb, x, k);
            x += 1;
            if k >= 1.0 {
                break;
            }
        }
        if x >= x1 {
            return;
        }
        let mut e = x1;
        while e > x {
            let k = cov(e - 1);
            if k >= 1.0 {
                break;
            }
            self.put(&rb, e - 1, k);
            e -= 1;
        }
        // x..e all have full coverage (the pixel at `e - 1` is the first full one from the right)
        self.full_run(y, x, e, c);
    }

    /// `blend` with coverage 1 over pixels `x0..x1` of row `y`.
    fn full_run(&mut self, y: i32, x0: i32, x1: i32, c: Color) {
        let fy = y as f32 + 0.5;
        if c.a == 0 || y < 0 || y >= self.h as i32 || fy < self.clip.y || fy >= self.clip.bottom() {
            return;
        }
        let x0 = x0.max((self.clip.x - 0.5).ceil() as i32).max(0);
        let x1 = x1.min((self.clip.right() - 0.5).ceil() as i32).min(self.w as i32);
        if x1 <= x0 {
            return;
        }
        let row = (y as u32 * self.w) as usize * 4;
        let px = &mut self.px[row + x0 as usize * 4..row + x1 as usize * 4];
        if c.a == 255 {
            // `over` at alpha 1 leaves exactly the colour, whatever was there
            let p = [c.r, c.g, c.b, 255];
            for d in px.chunks_exact_mut(4) {
                d.copy_from_slice(&p);
            }
        } else {
            Self::over_run(px, c, c.a as f32 / 255.0);
        }
    }

    pub fn fill_rrect(&mut self, r: Rect, rad: f32, c: Color) {
        let (x0, y0, x1, y1) = self.bounds(&r, 1.0);
        let rad = rad.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
        for y in y0..y1 {
            let fy = y as f32 + 0.5;
            let straight = fy >= r.y + rad.max(1.0) && fy <= r.bottom() - rad.max(1.0);
            let (ix0, ix1) = if straight { ((r.x + 1.0).ceil() as i32, (r.right() - 1.0).floor() as i32) } else { (x1, x1) };
            let (ix0, ix1) = (ix0.clamp(x0, x1), ix1.clamp(x0, x1));
            if ix1 <= ix0 {
                self.corner_row(&r, rad, y, x0, x1, c);
                continue;
            }
            let rb = self.row_blend(y, c);
            for x in x0..ix0 {
                let d = Self::sdf(&r, rad, x as f32 + 0.5, fy);
                self.put(&rb, x, 0.5 - d);
            }
            self.span(y, ix0, ix1, c);
            for x in ix1.max(ix0)..x1 {
                let d = Self::sdf(&r, rad, x as f32 + 0.5, fy);
                self.put(&rb, x, 0.5 - d);
            }
        }
    }

    /// Vertical gradient inside a rounded rectangle, `top` at the top edge to `bottom` at the bottom edge.
    pub fn fill_rrect_gradient(&mut self, r: Rect, rad: f32, top: Color, bottom: Color) {
        let (x0, y0, x1, y1) = self.bounds(&r, 1.0);
        let rad = rad.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
        for y in y0..y1 {
            let fy = y as f32 + 0.5;
            let t = ((fy - r.y) / r.h.max(1.0)).clamp(0.0, 1.0);
            let c = top.mix(bottom, t);
            let straight = fy >= r.y + rad.max(1.0) && fy <= r.bottom() - rad.max(1.0);
            let (ix0, ix1) = if straight { ((r.x + 1.0).ceil() as i32, (r.right() - 1.0).floor() as i32) } else { (x1, x1) };
            let (ix0, ix1) = (ix0.clamp(x0, x1), ix1.clamp(x0, x1));
            if ix1 <= ix0 {
                self.corner_row(&r, rad, y, x0, x1, c);
                continue;
            }
            let rb = self.row_blend(y, c);
            for x in x0..ix0 {
                let d = Self::sdf(&r, rad, x as f32 + 0.5, fy);
                self.put(&rb, x, 0.5 - d);
            }
            self.span(y, ix0, ix1, c);
            for x in ix1.max(ix0)..x1 {
                let d = Self::sdf(&r, rad, x as f32 + 0.5, fy);
                self.put(&rb, x, 0.5 - d);
            }
        }
    }

    /// `stroke_rrect`'s coverage at each pixel of `x0..x1` in row `y`.
    fn stroke_pixels(&mut self, r: &Rect, rad: f32, w: f32, y: i32, x0: i32, x1: i32, c: Color) {
        let fy = y as f32 + 0.5;
        let rb = self.row_blend(y, c);
        for x in x0..x1 {
            let d = Self::sdf(r, rad, x as f32 + 0.5, fy);
            self.put(&rb, x, (0.5 - d).min(0.5 + d + w));
        }
    }

    /// Ring of width `w` drawn inside the edge of the rounded rectangle.
    pub fn stroke_rrect(&mut self, r: Rect, rad: f32, w: f32, c: Color) {
        let (x0, y0, x1, y1) = self.bounds(&r, 1.0);
        let crad = rad.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
        let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let flat = |x: i32| (((x as f32 + 0.5) - cx).abs() - (r.w / 2.0 - crad)) <= 0.0;
        for y in y0..y1 {
            let fy = y as f32 + 0.5;
            // (a circle has no straight run: its rows skip the search)
            if r.w / 2.0 - crad >= 1.0 && (fy - cy).abs() - (r.h / 2.0 - crad) > 0.0 {
                // a row of the top or bottom edge: between the rounded ends the distance depends on the row only
                // (as in `corner_row`), so that run takes one coverage
                let (mut a, mut b) = (x0, x1);
                while a < x1 && !flat(a) {
                    a += 1;
                }
                while b > a && !flat(b - 1) {
                    b -= 1;
                }
                if b > a {
                    let d = Self::sdf(&r, rad, cx, fy);
                    self.stroke_pixels(&r, rad, w, y, x0, a, c);
                    self.blend_run(y, a, b, c, (0.5 - d).min(0.5 + d + w));
                    self.stroke_pixels(&r, rad, w, y, b, x1, c);
                    continue;
                }
            }
            // the distance falls toward the centre column and rises after it, so the pixels inside the ring's inner
            // edge (no coverage) are one run: each end is walked in to it and the run is skipped
            let rb = self.row_blend(y, c);
            let mut a = x0;
            while a < x1 {
                let d = Self::sdf(&r, rad, a as f32 + 0.5, fy);
                if 0.5 + d + w <= 0.0 {
                    break;
                }
                self.put(&rb, a, (0.5 - d).min(0.5 + d + w));
                a += 1;
            }
            let mut b = x1;
            while b > a {
                let d = Self::sdf(&r, rad, (b - 1) as f32 + 0.5, fy);
                if 0.5 + d + w <= 0.0 {
                    break;
                }
                self.put(&rb, b - 1, (0.5 - d).min(0.5 + d + w));
                b -= 1;
            }
        }
    }

    /// Soft shadow under a rounded rectangle: coverage falls off over `blur` pixels outside the edge.
    pub fn shadow_rrect(&mut self, r: Rect, rad: f32, blur: f32, dy: f32, c: Color) {
        let sr = Rect::new(r.x, r.y + dy, r.w, r.h);
        let (x0, y0, x1, y1) = self.bounds(&sr, blur + 1.0);
        // the caster covers its own interior: no shadow is needed where the caster itself is opaque
        let covered = r.inset(2.0 + rad.min(r.w / 2.0).min(r.h / 2.0) * 0.3);
        let skip_covered = dy.abs() < 2.0;
        // deep inside the shadow the coverage is exactly 1 (d <= -0.35 * blur): those runs are plain spans
        let full = sr.inset(blur * 0.35 + rad.min(sr.w / 2.0).min(sr.h / 2.0) + 1.0);
        // pixel x with centre x + 0.5 inside [a, b): x in [ceil(a - 0.5), ceil(b - 0.5))
        let range = |a: f32, b: f32| ((a - 0.5).ceil() as i32, (b - 0.5).ceil() as i32);
        // the edge coverage, computed once per shadow geometry + sub-pixel phase, stored relative to (ox, oy)
        // so scrolling a card by whole pixels reuses the cached mask across frames
        let (ox_f, oy_f) = (sr.x.floor(), sr.y.floor());
        let (ox, oy) = (ox_f as i32, oy_f as i32);
        let (x_phase, y_phase) = (sr.x - ox_f, sr.y - oy_f);
        let key = [sr.w, sr.h, rad, blur, dy, x_phase, y_phase].map(f32::to_bits);
        let pos = match self.shadows.iter().position(|(k, _)| *k == key) {
            Some(i) => {
                // most recently used last: the chrome's shadows, used every frame, outlive moving cards' shadows
                let hit = self.shadows.remove(i);
                self.shadows.push(hit);
                self.shadows.len() - 1
            }
            None => {
                let p = blur + 1.0;
                let b = Rect::new(sr.x - p, sr.y - p, sr.w + 2.0 * p, sr.h + 2.0 * p);
                let (bx0, by0, bx1, by1) = (b.x.floor() as i32, b.y.floor() as i32, b.right().ceil() as i32, b.bottom().ceil() as i32);
                let bw = (bx1 - bx0).max(0);
                let mut m = vec![0u8; (bw * (by1 - by0).max(0)) as usize];
                for y in by0..by1 {
                    // the pixels the draw below paints as plain spans (`full`) never read the mask: left 0
                    let fy = y as f32 + 0.5;
                    let (fu0, fu1) = if fy >= full.y && fy < full.bottom() && full.w > 0.0 { range(full.x, full.right()) } else { (bx1, bx1) };
                    for x in bx0..bx1 {
                        if x >= fu0 && x < fu1 {
                            continue;
                        }
                        let d = Self::sdf(&sr, rad, x as f32 + 0.5, fy);
                        let t = (1.0 - (d + blur * 0.35) / blur).clamp(0.0, 1.0);
                        m[((y - by0) * bw + (x - bx0)) as usize] = (t * t * (3.0 - 2.0 * t) * 255.0).round() as u8;
                    }
                }
                if self.shadows.len() >= SHADOW_CACHE {
                    self.shadows.remove(0);
                }
                self.shadows.push((key, (bx0 - ox, by0 - oy, bw, m)));
                self.shadows.len() - 1
            }
        };
        let mask = std::mem::take(&mut self.shadows[pos].1 .3);
        let (bx0, by0, bw) = (ox + self.shadows[pos].1 .0, oy + self.shadows[pos].1 .1, self.shadows[pos].1 .2);
        let bh = if bw > 0 { mask.len() as i32 / bw } else { 0 };
        // the drawn box stays inside the cached box: a clip that misses the shadow's box at a fractional edge still
        // leaves `bounds` one column or row wide, outside the mask (where the coverage is 0 anyway)
        let (x0, x1) = (x0.max(bx0), x1.min(bx0 + bw));
        let (y0, y1) = (y0.max(by0), y1.min(by0 + bh));
        for y in y0..y1 {
            let fy = y as f32 + 0.5;
            let (cv0, cv1) = if skip_covered && fy >= covered.y && fy < covered.bottom() && covered.w > 0.0 { range(covered.x, covered.right()) } else { (x1, x1) };
            let (fu0, fu1) = if fy >= full.y && fy < full.bottom() && full.w > 0.0 { range(full.x, full.right()) } else { (x1, x1) };
            // `blend`'s bounds and clip tests for this row, once (the span and mask loops below stay inside the canvas)
            let row_ok = y >= 0 && y < self.h as i32 && fy >= self.clip.y && fy < self.clip.bottom();
            let (clip_x0, clip_x1) = (((self.clip.x - 0.5).ceil() as i32).max(0), ((self.clip.right() - 0.5).ceil() as i32).min(self.w as i32));
            let mut x = x0;
            while x < x1 {
                if x >= cv0 && x < cv1 {
                    x = cv1;
                    continue;
                }
                if x >= fu0 && x < fu1 {
                    let end = fu1.min(x1).min(if x < cv0 { cv0 } else { x1 });
                    self.span(y, x, end, c);
                    x = end;
                    continue;
                }
                // the run up to the next covered or full part: the mask's coverage over the pixels, in one tight loop
                let mut end = x1;
                if x < cv0 {
                    end = end.min(cv0);
                }
                if x < fu0 {
                    end = end.min(fu0);
                }
                let (sa, sb) = (x.max(clip_x0), end.min(clip_x1));
                if row_ok && sb > sa {
                    let m0 = ((y - by0) * bw + (sa - bx0)) as usize;
                    if let Some(cov) = mask.get(m0..m0 + (sb - sa) as usize) {
                        let row = (y as u32 * self.w) as usize * 4;
                        let px = &mut self.px[row + sa as usize * 4..row + sb as usize * 4];
                        let (mut last_in, mut last_out) = (None::<(u8, [u8; 4])>, [0u8; 4]);
                        for (&k, d) in cov.iter().zip(px.chunks_exact_mut(4)) {
                            // the result depends only on the coverage and the pixel under it, both mostly constant
                            // along a row of a straight edge
                            let cur = (k, [d[0], d[1], d[2], d[3]]);
                            if last_in == Some(cur) {
                                d.copy_from_slice(&last_out);
                                continue;
                            }
                            if k != 0 {
                                // the same alpha `blend` computes (cov / 255 clamped, times the colour alpha)
                                let a = (c.a as f32 / 255.0) * (k as f32 / 255.0);
                                if a > 0.0 {
                                    Self::over(d, c, a);
                                }
                            }
                            last_in = Some(cur);
                            last_out = [d[0], d[1], d[2], d[3]];
                        }
                    }
                }
                x = end;
            }
        }
        self.shadows[pos].1 .3 = mask;
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, rad: f32, c: Color) {
        self.fill_rrect(Rect::new(cx - rad, cy - rad, rad * 2.0, rad * 2.0), rad, c);
    }

    pub fn stroke_circle(&mut self, cx: f32, cy: f32, rad: f32, w: f32, c: Color) {
        self.stroke_rrect(Rect::new(cx - rad, cy - rad, rad * 2.0, rad * 2.0), rad, w, c);
    }

    /// Anti-aliased line with round caps.
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, w: f32, c: Color) {
        let r = Rect::new(x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs());
        let (bx0, by0, bx1, by1) = self.bounds(&r, w + 1.0);
        let (dx, dy) = (x1 - x0, y1 - y0);
        let len2 = (dx * dx + dy * dy).max(1e-6);
        // a pixel is touched only within `reach` of the segment (coverage is 0.5 - (distance - w / 2)); `+ 1` is slack
        let reach = w / 2.0 + 1.5;
        // squared distance beyond which coverage `0.5 - (distance - w / 2)` is not positive
        let far2 = (w / 2.0 + 0.5).powi(2) * 1.001 + 1e-3;
        for y in by0..by1 {
            // the part of the segment whose rows lie within `reach` of this row bounds the pixels worth testing
            let cy = y as f32 + 0.5;
            let (lo, hi) = if dy.abs() < 1e-6 {
                if (cy - y0).abs() <= reach { (0.0, 1.0) } else { continue }
            } else {
                let (ta, tb) = ((cy - reach - y0) / dy, (cy + reach - y0) / dy);
                (ta.min(tb).max(0.0), ta.max(tb).min(1.0))
            };
            if lo > hi {
                continue;
            }
            let (xa, xb) = (x0 + lo * dx, x0 + hi * dx);
            let sx0 = ((xa.min(xb) - reach).floor() as i32).max(bx0);
            let sx1 = ((xa.max(xb) + reach).ceil() as i32).min(bx1);
            let rb = self.row_blend(y, c);
            for x in sx0..sx1 {
                let (px, py) = (x as f32 + 0.5 - x0, y as f32 + 0.5 - y0);
                let t = ((px * dx + py * dy) / len2).clamp(0.0, 1.0);
                let d2 = (px - t * dx).powi(2) + (py - t * dy).powi(2);
                if d2 > far2 {
                    continue; // coverage is 0 (the margin in `far2` keeps float rounding out of it)
                }
                let d = d2.sqrt() - w / 2.0;
                self.put(&rb, x, 0.5 - d);
            }
        }
    }

    /// Fills a polygon (even-odd) with 4x4 supersampled edges. Meant for small shapes such as the pointer.
    pub fn fill_poly(&mut self, pts: &[(f32, f32)], c: Color) {
        if pts.len() < 3 {
            return;
        }
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for &(x, y) in pts {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        let bx0 = (x0.floor() as i32).max(self.clip.x.floor() as i32).max(0);
        let by0 = (y0.floor() as i32).max(self.clip.y.floor() as i32).max(0);
        let bx1 = (x1.ceil() as i32).min(self.clip.right().ceil() as i32).min(self.w as i32);
        let by1 = (y1.ceil() as i32).min(self.clip.bottom().ceil() as i32).min(self.h as i32);
        if bx1 <= bx0 || by1 <= by0 {
            return;
        }
        for py in by0..by1 {
            for px in bx0..bx1 {
                let mut hit = 0;
                for sy in 0..4 {
                    for sx in 0..4 {
                        let (fx, fy) = (px as f32 + (sx as f32 + 0.5) / 4.0, py as f32 + (sy as f32 + 0.5) / 4.0);
                        let mut inside = false;
                        let mut j = pts.len() - 1;
                        for i in 0..pts.len() {
                            let (a, b) = (pts[i], pts[j]);
                            if (a.1 > fy) != (b.1 > fy) && fx < (b.0 - a.0) * (fy - a.1) / (b.1 - a.1) + a.0 {
                                inside = !inside;
                            }
                            j = i;
                        }
                        hit += inside as u32;
                    }
                }
                if hit > 0 {
                    self.blend(px, py, c, hit as f32 / 16.0);
                }
            }
        }
    }

    pub(crate) fn fill_poly_scaled(&mut self, pts: &[(f32, f32)], scale: f32, c: Color) {
        let mut buf = std::mem::take(&mut self.poly_scratch);
        buf.clear();
        buf.extend(pts.iter().map(|&(x, y)| (x * scale, y * scale)));
        self.fill_poly(&buf, c);
        self.poly_scratch = buf;
    }

    /// Alpha-blends an 8-bit coverage bitmap tinted with `c` (a glyph).
    pub fn blit_coverage(&mut self, x: i32, y: i32, w: u32, h: u32, cov: &[u8], c: Color) {
        if c.a == 0 || w == 0 || cov.len() < w as usize * h as usize {
            return;
        }
        // the per-pixel bounds and clip tests of `blend`, reduced to one range of rows and columns
        let cx0 = ((self.clip.x - 0.5).ceil() as i32).max(0);
        let cx1 = ((self.clip.right() - 0.5).ceil() as i32).min(self.w as i32);
        let cy0 = ((self.clip.y - 0.5).ceil() as i32).max(0);
        let cy1 = ((self.clip.bottom() - 0.5).ceil() as i32).min(self.h as i32);
        let (c0, c1) = ((cx0 - x).max(0), (cx1 - x).min(w as i32));
        let (r0, r1) = ((cy0 - y).max(0), (cy1 - y).min(h as i32));
        if c1 <= c0 || r1 <= r0 {
            return;
        }
        let ca = c.a as u32;
        for row in r0..r1 {
            let src = &cov[row as usize * w as usize..][..w as usize];
            let line = (y + row) as usize * self.w as usize;
            for col in c0..c1 {
                let v = src[col as usize];
                if v == 0 {
                    continue;
                }
                let i = (line + (x + col) as usize) * 4;
                if self.px[i + 3] == 255 {
                    // over an opaque pixel: the float blend in integers (alpha = colour alpha x coverage, in 255^2)
                    let a = ca * v as u32;
                    let ia = 65025 - a;
                    let d = &mut self.px[i..i + 3];
                    d[0] = ((c.r as u32 * a + d[0] as u32 * ia + 32512) / 65025) as u8;
                    d[1] = ((c.g as u32 * a + d[1] as u32 * ia + 32512) / 65025) as u8;
                    d[2] = ((c.b as u32 * a + d[2] as u32 * ia + 32512) / 65025) as u8;
                } else {
                    Self::over(&mut self.px[i..i + 4], c, (c.a as f32 / 255.0) * (v as f32 / 255.0));
                }
            }
        }
    }

    /// Box-averages `src` down once when shrinking by >= 2x so multi-band blits (e.g. `image_in_rrect`)
    /// do not re-downsample the entire source image on every 1px rounded-corner band.
    pub fn downsample_for_blit(src: &[u8], sw: u32, sh: u32, dst_w: f32, dst_h: f32) -> Option<(Vec<u8>, u32, u32)> {
        let mut out = Vec::new();
        let (nw, nh) = Self::downsample_into(src, sw, sh, dst_w, dst_h, &mut out)?;
        Some((out, nw, nh))
    }

    fn downsample_into(src: &[u8], sw: u32, sh: u32, dst_w: f32, dst_h: f32, out: &mut Vec<u8>) -> Option<(u32, u32)> {
        if sw == 0 || sh == 0 || dst_w <= 0.0 || dst_h <= 0.0 || !(dst_w.is_finite() && dst_h.is_finite()) {
            return None;
        }
        let need = (sw as usize).checked_mul(sh as usize).and_then(|n| n.checked_mul(4))?;
        if src.len() < need {
            return None;
        }
        let (fx, fy) = ((sw as f32 / dst_w).floor() as usize, (sh as f32 / dst_h).floor() as usize);
        if fx < 2 && fy < 2 {
            return None;
        }
        let (fx, fy) = (fx.max(1), fy.max(1));
        let (nw, nh) = ((sw as usize).div_ceil(fx), (sh as usize).div_ceil(fy));
        out.clear();
        out.resize(nw * nh * 4, 0);
        for y in 0..nh {
            for x in 0..nw {
                let (mut acc, mut n) = ([0f32; 4], 0f32);
                for sy in y * fy..((y + 1) * fy).min(sh as usize) {
                    for sx in x * fx..((x + 1) * fx).min(sw as usize) {
                        let i = (sy * sw as usize + sx) * 4;
                        let a = src[i + 3] as f32 / 255.0;
                        acc[0] += src[i] as f32 * a;
                        acc[1] += src[i + 1] as f32 * a;
                        acc[2] += src[i + 2] as f32 * a;
                        acc[3] += a;
                        n += 1.0;
                    }
                }
                let o = (y * nw + x) * 4;
                if acc[3] > 0.0 {
                    for k in 0..3 {
                        out[o + k] = (acc[k] / acc[3]).round().clamp(0.0, 255.0) as u8;
                    }
                    out[o + 3] = (acc[3] / n * 255.0).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
        Some((nw as u32, nh as u32))
    }

    /// Draws an RGBA picture (straight alpha, row-major, `sw * sh * 4` bytes) scaled into `dst` with bilinear
    /// filtering, multiplied by `tint` (white = as is; its alpha fades the picture), inside the clip. Partly covered
    /// edge pixels get fractional coverage, so a picture at a fractional position has soft edges. A short or empty
    /// source draws nothing.
    pub fn blit(&mut self, src: &[u8], sw: u32, sh: u32, dst: Rect, tint: Color) {
        let need = (sw as usize).checked_mul(sh as usize).and_then(|n| n.checked_mul(4));
        if sw == 0 || sh == 0 || need.is_none_or(|n| src.len() < n) || dst.w <= 0.0 || dst.h <= 0.0 || !(dst.x.is_finite() && dst.y.is_finite() && dst.w.is_finite() && dst.h.is_finite()) {
            return;
        }
        let area = dst.intersect(&self.clip);
        if area.w <= 0.0 || area.h <= 0.0 {
            return;
        }
        // shrinking by more than 2x: box-average the source down first (premultiplied, so transparent texels do not
        // bleed), else bilinear alone would skip texels and alias fine patterns
        let mut buf = std::mem::take(&mut self.downsample_buf);
        if let Some((nw, nh)) = Self::downsample_into(src, sw, sh, dst.w, dst.h, &mut buf) {
            self.blit_inner(&buf, nw, nh, dst, area, None, tint);
            self.downsample_buf = buf;
            return;
        }
        self.downsample_buf = buf;
        self.blit_inner(src, sw, sh, dst, area, None, tint);
    }

    /// Single-pass bilinear blit of `src` scaled into `dst`, clipped to rounded rectangle `rrect` (radius `rad`)
    /// intersected with the current clip. Replaces ~25-33 per-row `blit` calls with one allocation-free pass.
    pub fn blit_rrect(&mut self, src: &[u8], sw: u32, sh: u32, dst: Rect, rrect: Rect, rad: f32, tint: Color) {
        if sw == 0 || sh == 0 || dst.w <= 0.0 || dst.h <= 0.0 || tint.a == 0 || src.len() < (sw * sh * 4) as usize {
            return;
        }
        let area = dst.intersect(&rrect).intersect(&self.clip);
        if area.w <= 0.0 || area.h <= 0.0 {
            return;
        }
        let rr = rad.min(rrect.w / 2.0).min(rrect.h / 2.0).max(0.0);
        let mask = (rr > 0.0).then_some((rrect, rr));
        let mut buf = std::mem::take(&mut self.downsample_buf);
        if let Some((nw, nh)) = Self::downsample_into(src, sw, sh, dst.w, dst.h, &mut buf) {
            self.blit_inner(&buf, nw, nh, dst, area, mask, tint);
            self.downsample_buf = buf;
            return;
        }
        self.downsample_buf = buf;
        self.blit_inner(src, sw, sh, dst, area, mask, tint);
    }

    fn blit_inner(&mut self, src: &[u8], sw: u32, sh: u32, dst: Rect, area: Rect, rrect: Option<(Rect, f32)>, tint: Color) {
        let (kx, ky) = (sw as f32 / dst.w, sh as f32 / dst.h);
        let tr = [tint.r as f32 / 255.0, tint.g as f32 / 255.0, tint.b as f32 / 255.0, tint.a as f32 / 255.0];
        let premul = |y: usize, out: &mut Vec<[f32; 4]>| {
            out.clear();
            out.extend(src[y * sw as usize * 4..][..sw as usize * 4].chunks_exact(4).map(|t| {
                let a = t[3] as f32 / 255.0;
                [t[0] as f32 * a, t[1] as f32 * a, t[2] as f32 * a, a]
            }));
        };
        let (cx0, cx1) = (((self.clip.x - 0.5).ceil() as i32).max(0), ((self.clip.right() - 0.5).ceil() as i32).min(self.w as i32));
        let (cy0, cy1) = (((self.clip.y - 0.5).ceil() as i32).max(0), ((self.clip.bottom() - 0.5).ceil() as i32).min(self.h as i32));
        let (px0, px1) = (area.x.floor() as i32, (area.x + area.w).ceil() as i32);
        let cols = &mut self.blit_cols;
        cols.clear();
        cols.extend((px0..px1).map(|px| {
            let cx = ((px as f32 + 1.0).min(dst.right()) - (px as f32).max(dst.x)).clamp(0.0, 1.0);
            let u = (px as f32 + 0.5 - dst.x) * kx - 0.5;
            let (x0, fx) = (u.floor() as i32, u - u.floor());
            (cx, x0.clamp(0, sw as i32 - 1) as usize, (x0 + 1).clamp(0, sw as i32 - 1) as usize, fx)
        }));
        let rows = &mut self.blit_rows;
        let mut have = [usize::MAX; 2];
        let w_px = self.w as usize;
        let px_buf = &mut self.px;
        for py in area.y.floor() as i32..(area.y + area.h).ceil() as i32 {
            if py < cy0 || py >= cy1 {
                continue;
            }
            let (row_x0, row_x1) = match rrect {
                Some((rr_box, rr)) => {
                    let y_mid = py as f32 + 0.5;
                    let dy = if y_mid < rr_box.y + rr {
                        (rr_box.y + rr) - y_mid
                    } else if y_mid > rr_box.bottom() - rr {
                        y_mid - (rr_box.bottom() - rr)
                    } else {
                        0.0
                    };
                    if dy > rr {
                        continue;
                    }
                    let dx = if dy > 0.0 { rr - (rr * rr - dy * dy).max(0.0).sqrt() } else { 0.0 };
                    let lx = ((rr_box.x + dx - 0.5).ceil() as i32).max(cx0);
                    let rx = ((rr_box.right() - dx - 0.5).ceil() as i32).min(cx1);
                    if lx >= rx {
                        continue;
                    }
                    (lx, rx)
                }
                None => (cx0, cx1),
            };
            let cy = ((py as f32 + 1.0).min(dst.bottom()) - (py as f32).max(dst.y)).clamp(0.0, 1.0);
            let v = (py as f32 + 0.5 - dst.y) * ky - 0.5;
            let (y0, fy) = (v.floor() as i32, v - v.floor());
            let (ya, yb) = (y0.clamp(0, sh as i32 - 1) as usize, (y0 + 1).clamp(0, sh as i32 - 1) as usize);
            let mut slot = [0usize; 2];
            for (k, y) in [ya, yb].into_iter().enumerate() {
                slot[k] = match have.iter().position(|&h| h == y) {
                    Some(i) => i,
                    None => {
                        let i = if k == 0 { if have[0] == yb { 1 } else { 0 } } else { 1 - slot[0] };
                        premul(y, &mut rows[i]);
                        have[i] = y;
                        i
                    }
                };
            }
            let (ra, rb) = (&rows[slot[0]], &rows[slot[1]]);
            let line = py as usize * w_px;
            let start = (row_x0 - px0).max(0) as usize;
            let end = (row_x1 - px0).clamp(0, cols.len() as i32) as usize;
            for n in start..end {
                let (cxw, xa, xb, fx) = cols[n];
                let px = px0 + n as i32;
                if cxw * cy <= 0.0 {
                    continue;
                }
                let (a, b, c, d) = (ra[xa], ra[xb], rb[xa], rb[xb]);
                let mut p = [0f32; 4];
                for k in 0..4 {
                    let top = a[k] + (b[k] - a[k]) * fx;
                    let bot = c[k] + (d[k] - c[k]) * fx;
                    p[k] = top + (bot - top) * fy;
                }
                if p[3] <= 0.0 {
                    continue;
                }
                let col = |k: usize| round255(p[k] / p[3] * tr[k]);
                let out = Color { r: col(0), g: col(1), b: col(2), a: round255(p[3] * tr[3] * 255.0) };
                let al = (out.a as f32 / 255.0) * (cxw * cy).clamp(0.0, 1.0);
                if al > 0.0 {
                    let i = (line + px as usize) * 4;
                    Self::over(&mut px_buf[i..i + 4], out, al);
                }
            }
        }
    }
}

/// `x.round().clamp(0.0, 255.0) as u8` without the `round` call (for any `x`; ties round away from zero).
#[inline(always)]
fn round255(x: f32) -> u8 {
    if x >= 255.0 {
        return 255;
    }
    let t = x as u32;
    // `x - t` is exact, so the half test is the one `round` makes
    (t + ((x - t as f32) >= 0.5) as u32).min(255) as u8
}
