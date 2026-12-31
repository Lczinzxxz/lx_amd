//! Dependency-free TrueType (glyf) parser and anti-aliased glyph rasterizer.
//! Never panics on malformed data: every read is bounds-checked.

use std::ops::Range;

const MAX_POINTS: usize = 20000;
const MAX_DEPTH: u32 = 6;
const MAX_LOADS: u32 = 1000;
const MAX_PIXELS: usize = 16 * 1024 * 1024;

pub struct Font {
    data: Vec<u8>,
    glyf: Range<usize>,
    loca: Range<usize>,
    hmtx: Range<usize>,
    kern: Option<Range<usize>>,
    cmap_off: usize,
    cmap_fmt: u16,
    upem: f32,
    long_loca: bool,
    num_glyphs: u32,
    num_hm: u32,
    ascender: i16,
    descender: i16,
    line_gap: i16,
}

pub struct Glyph {
    pub width: u32,
    pub height: u32,
    pub left: i32,
    /// Pixels from baseline up to the bitmap's first row.
    pub top: i32,
    pub coverage: Vec<u8>,
}

#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub ascent: f32,
    /// Positive down.
    pub descent: f32,
    pub line_gap: f32,
}

fn u16_at(d: &[u8], o: usize) -> Option<u16> {
    let b = d.get(o..o.checked_add(2)?)?;
    Some(u16::from_be_bytes([b[0], b[1]]))
}
fn i16_at(d: &[u8], o: usize) -> Option<i16> {
    u16_at(d, o).map(|v| v as i16)
}
fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    let b = d.get(o..o.checked_add(4)?)?;
    Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}
fn u8_at(d: &[u8], o: usize) -> Option<u8> {
    d.get(o).copied()
}

#[derive(Default)]
struct Outline {
    pts: Vec<(f32, f32, bool)>,
    ends: Vec<usize>,
}

impl Font {
    pub fn parse(data: Vec<u8>) -> Result<Font, String> {
        let d = &data[..];
        let ver = u32_at(d, 0).ok_or("truncated header")?;
        if ver != 0x0001_0000 && ver != 0x7472_7565 {
            return Err("not a glyf-flavoured TrueType font".into());
        }
        let n = u16_at(d, 4).ok_or("truncated header")? as usize;
        let mut tabs: Vec<([u8; 4], Range<usize>)> = Vec::new();
        for i in 0..n {
            let r = 12 + i * 16;
            let tag = d.get(r..r + 4).ok_or("truncated table directory")?;
            let off = u32_at(d, r + 8).ok_or("truncated table directory")? as usize;
            let len = u32_at(d, r + 12).ok_or("truncated table directory")? as usize;
            let end = off.checked_add(len).ok_or("bad table range")?;
            if end > d.len() {
                // tolerate broken optional tables by skipping them; required ones fail below
                continue;
            }
            tabs.push(([tag[0], tag[1], tag[2], tag[3]], off..end));
        }
        let find = |t: &[u8; 4]| tabs.iter().find(|(g, _)| g == t).map(|(_, r)| r.clone());
        let req = |t: &[u8; 4]| {
            find(t).ok_or_else(|| format!("missing table {}", String::from_utf8_lossy(t)))
        };
        let head = req(b"head")?;
        let maxp = req(b"maxp")?;
        let hhea = req(b"hhea")?;
        let hmtx = req(b"hmtx")?;
        let loca = req(b"loca")?;
        let glyf = req(b"glyf")?;
        let cmap = req(b"cmap")?;
        let kern = find(b"kern");

        let h = &d[head];
        let upem = u16_at(h, 18).ok_or("short head")?;
        if upem == 0 {
            return Err("unitsPerEm is 0".into());
        }
        let long_loca = match i16_at(h, 50).ok_or("short head")? {
            0 => false,
            1 => true,
            _ => return Err("bad indexToLocFormat".into()),
        };
        let num_glyphs = u16_at(&d[maxp], 4).ok_or("short maxp")? as u32;
        let hh = &d[hhea];
        let ascender = i16_at(hh, 4).ok_or("short hhea")?;
        let descender = i16_at(hh, 6).ok_or("short hhea")?;
        let line_gap = i16_at(hh, 8).ok_or("short hhea")?;
        let num_hm = u16_at(hh, 34).ok_or("short hhea")? as u32;
        if num_hm == 0 {
            return Err("numberOfHMetrics is 0".into());
        }

        // cmap subtable selection
        let c = &d[cmap.clone()];
        let nt = u16_at(c, 2).ok_or("short cmap")? as usize;
        let mut best: Option<(u32, usize, u16)> = None;
        for i in 0..nt {
            let r = 4 + i * 8;
            let (Some(p), Some(e), Some(o)) = (u16_at(c, r), u16_at(c, r + 2), u32_at(c, r + 4)) else {
                break;
            };
            let o = o as usize;
            let Some(fmt) = u16_at(c, o) else { continue };
            if fmt != 4 && fmt != 12 {
                continue;
            }
            let base = match (p, e) {
                (3, 10) => 4,
                (0, _) => 3,
                (3, 1) => 2,
                _ => continue,
            };
            let score = base * 2 + (fmt == 12) as u32;
            if best.map_or(true, |(s, _, _)| score > s) {
                best = Some((score, cmap.start + o, fmt));
            }
        }
        let (_, cmap_off, cmap_fmt) = best.ok_or("no usable Unicode cmap subtable")?;

        Ok(Font {
            glyf,
            loca,
            hmtx,
            kern,
            cmap_off,
            cmap_fmt,
            upem: upem as f32,
            long_loca,
            num_glyphs,
            num_hm,
            ascender,
            descender,
            line_gap,
            data,
        })
    }

    pub fn metrics(&self, px: f32) -> Metrics {
        let s = px / self.upem;
        Metrics {
            ascent: self.ascender as f32 * s,
            descent: -(self.descender as f32) * s,
            line_gap: self.line_gap as f32 * s,
        }
    }

    fn gid(&self, ch: char) -> Option<u32> {
        let c = ch as u32;
        let d = &self.data[..];
        let t = self.cmap_off;
        let g = match self.cmap_fmt {
            4 => {
                if c > 0xFFFF {
                    return None;
                }
                let segx2 = u16_at(d, t + 6)? as usize;
                let seg = segx2 / 2;
                let end_base = t + 14;
                let start_base = end_base + segx2 + 2;
                let delta_base = start_base + segx2;
                let ro_base = delta_base + segx2;
                // first segment with end >= c
                let (mut lo, mut hi) = (0usize, seg);
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    if (u16_at(d, end_base + mid * 2)? as u32) < c {
                        lo = mid + 1;
                    } else {
                        hi = mid;
                    }
                }
                if lo >= seg {
                    return None;
                }
                let start = u16_at(d, start_base + lo * 2)? as u32;
                if c < start {
                    return None;
                }
                let delta = u16_at(d, delta_base + lo * 2)? as u32;
                let ro_pos = ro_base + lo * 2;
                let ro = u16_at(d, ro_pos)? as usize;
                if ro == 0 {
                    (c + delta) & 0xFFFF
                } else {
                    let a = ro_pos + ro + 2 * (c - start) as usize;
                    let g = u16_at(d, a)? as u32;
                    if g == 0 {
                        0
                    } else {
                        (g + delta) & 0xFFFF
                    }
                }
            }
            12 => {
                let n = u32_at(d, t + 12)? as usize;
                let base = t + 16;
                let (mut lo, mut hi) = (0usize, n);
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    let o = base.checked_add(mid.checked_mul(12)?)?;
                    if u32_at(d, o + 4)? < c {
                        lo = mid + 1;
                    } else {
                        hi = mid;
                    }
                }
                if lo >= n {
                    return None;
                }
                let o = base.checked_add(lo.checked_mul(12)?)?;
                let start = u32_at(d, o)?;
                if c < start {
                    return None;
                }
                u32_at(d, o + 8)?.checked_add(c - start)?
            }
            _ => return None,
        };
        if g == 0 || g >= self.num_glyphs {
            None
        } else {
            Some(g)
        }
    }

    pub fn has_glyph(&self, ch: char) -> bool {
        self.gid(ch).is_some()
    }

    pub fn advance(&self, ch: char, px: f32) -> f32 {
        let Some(g) = self.gid(ch) else { return 0.0 };
        let idx = g.min(self.num_hm - 1) as usize;
        let h = &self.data[self.hmtx.clone()];
        let a = u16_at(h, idx * 4).unwrap_or(0);
        a as f32 * px / self.upem
    }

    pub fn kern(&self, a: char, b: char, px: f32) -> f32 {
        let (Some(r), Some(ga), Some(gb)) = (self.kern.clone(), self.gid(a), self.gid(b)) else {
            return 0.0;
        };
        let k = &self.data[r];
        let key = (ga << 16) | gb;
        let nt = u16_at(k, 2).unwrap_or(0).min(32) as usize;
        let mut off = 4usize;
        let mut total = 0i32;
        for _ in 0..nt {
            let (Some(len), Some(cov)) = (u16_at(k, off + 2), u16_at(k, off + 4)) else {
                break;
            };
            if cov >> 8 == 0 && cov & 1 != 0 {
                if let Some(np) = u16_at(k, off + 6) {
                    let base = off + 14;
                    let (mut lo, mut hi) = (0usize, np as usize);
                    while lo < hi {
                        let mid = (lo + hi) / 2;
                        let o = base + mid * 6;
                        let (Some(l), Some(rr)) = (u16_at(k, o), u16_at(k, o + 2)) else {
                            break;
                        };
                        let kk = ((l as u32) << 16) | rr as u32;
                        if kk < key {
                            lo = mid + 1;
                        } else if kk > key {
                            hi = mid;
                        } else {
                            total += i16_at(k, o + 4).unwrap_or(0) as i32;
                            break;
                        }
                    }
                }
            }
            if len == 0 {
                break;
            }
            off += len as usize;
        }
        total as f32 * px / self.upem
    }

    fn glyph_data(&self, gid: u32) -> Option<&[u8]> {
        if gid >= self.num_glyphs {
            return None;
        }
        let l = &self.data[self.loca.clone()];
        let g = gid as usize;
        let (a, b) = if self.long_loca {
            (u32_at(l, g * 4)? as usize, u32_at(l, g * 4 + 4)? as usize)
        } else {
            (
                u16_at(l, g * 2)? as usize * 2,
                u16_at(l, g * 2 + 2)? as usize * 2,
            )
        };
        if b < a {
            return None;
        }
        self.data[self.glyf.clone()].get(a..b)
    }

    fn load(&self, gid: u32, depth: u32, out: &mut Outline, budget: &mut u32) -> Option<()> {
        if depth > MAX_DEPTH || *budget == 0 {
            return None;
        }
        *budget -= 1;
        let g = self.glyph_data(gid)?;
        if g.is_empty() {
            return Some(());
        }
        let nc = i16_at(g, 0)?;
        if nc >= 0 {
            self.load_simple(g, nc as usize, out)
        } else {
            let mut o = 10usize;
            loop {
                let flags = u16_at(g, o)?;
                let sub = u16_at(g, o + 2)? as u32;
                o += 4;
                if flags & 0x2 == 0 {
                    return None; // point matching unsupported
                }
                let (dx, dy) = if flags & 0x1 != 0 {
                    let r = (i16_at(g, o)? as f32, i16_at(g, o + 2)? as f32);
                    o += 4;
                    r
                } else {
                    let r = (u8_at(g, o)? as i8 as f32, u8_at(g, o + 1)? as i8 as f32);
                    o += 2;
                    r
                };
                let f2 = |o: usize| i16_at(g, o).map(|v| v as f32 / 16384.0);
                let (mut a, mut b, mut c, mut d) = (1.0f32, 0.0f32, 0.0f32, 1.0f32);
                if flags & 0x8 != 0 {
                    a = f2(o)?;
                    d = a;
                    o += 2;
                } else if flags & 0x40 != 0 {
                    a = f2(o)?;
                    d = f2(o + 2)?;
                    o += 4;
                } else if flags & 0x80 != 0 {
                    a = f2(o)?;
                    b = f2(o + 2)?;
                    c = f2(o + 4)?;
                    d = f2(o + 6)?;
                    o += 8;
                }
                let start = out.pts.len();
                let ends_start = out.ends.len();
                self.load(sub, depth + 1, out, budget)?;
                let _ = ends_start;
                for p in &mut out.pts[start..] {
                    let (x, y) = (p.0, p.1);
                    p.0 = a * x + c * y + dx;
                    p.1 = b * x + d * y + dy;
                }
                if flags & 0x20 == 0 {
                    return Some(());
                }
            }
        }
    }

    fn load_simple(&self, g: &[u8], nc: usize, out: &mut Outline) -> Option<()> {
        if nc == 0 {
            return Some(());
        }
        let base = out.pts.len();
        let mut o = 10usize;
        let mut last_end: Option<usize> = None;
        let mut ends = Vec::with_capacity(nc);
        for i in 0..nc {
            let e = u16_at(g, o + i * 2)? as usize;
            if let Some(l) = last_end {
                if e <= l {
                    return None;
                }
            }
            last_end = Some(e);
            ends.push(e);
        }
        let np = last_end? + 1;
        if np > MAX_POINTS || base + np > MAX_POINTS {
            return None;
        }
        o += nc * 2;
        let ilen = u16_at(g, o)? as usize;
        o += 2 + ilen;
        let mut flags: Vec<u8> = Vec::with_capacity(np);
        while flags.len() < np {
            let f = u8_at(g, o)?;
            o += 1;
            flags.push(f);
            if f & 8 != 0 {
                let r = u8_at(g, o)? as usize;
                o += 1;
                if flags.len() + r > np {
                    return None;
                }
                for _ in 0..r {
                    flags.push(f);
                }
            }
        }
        let mut xs = Vec::with_capacity(np);
        let mut v = 0i32;
        for &f in &flags {
            if f & 2 != 0 {
                let d = u8_at(g, o)? as i32;
                o += 1;
                v += if f & 0x10 != 0 { d } else { -d };
            } else if f & 0x10 == 0 {
                v += i16_at(g, o)? as i32;
                o += 2;
            }
            xs.push(v);
        }
        let mut v = 0i32;
        for (i, &f) in flags.iter().enumerate() {
            if f & 4 != 0 {
                let d = u8_at(g, o)? as i32;
                o += 1;
                v += if f & 0x20 != 0 { d } else { -d };
            } else if f & 0x20 == 0 {
                v += i16_at(g, o)? as i32;
                o += 2;
            }
            out.pts.push((xs[i] as f32, v as f32, f & 1 != 0));
        }
        out.ends.extend(ends.into_iter().map(|e| base + e));
        Some(())
    }

    pub fn glyph(&self, ch: char, px: f32, subpixel_x: f32) -> Option<Glyph> {
        if !(px.is_finite() && px > 0.0 && px <= 2000.0) {
            return None;
        }
        let sub = if subpixel_x.is_finite() { subpixel_x.clamp(0.0, 1.0) } else { 0.0 };
        let gid = self.gid(ch)?;
        let mut o = Outline::default();
        let mut budget = MAX_LOADS;
        self.load(gid, 0, &mut o, &mut budget)?;
        if o.pts.is_empty() {
            return Some(Glyph { width: 0, height: 0, left: 0, top: 0, coverage: Vec::new() });
        }
        let s = px / self.upem;
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for p in &o.pts {
            let (x, y) = (p.0 * s + sub, p.1 * s);
            x0 = x0.min(x);
            x1 = x1.max(x);
            y0 = y0.min(y);
            y1 = y1.max(y);
        }
        let lim = 100000.0;
        if !(x0.is_finite() && x1.is_finite() && y0.is_finite() && y1.is_finite())
            || x0.abs() > lim || x1.abs() > lim || y0.abs() > lim || y1.abs() > lim
        {
            return None;
        }
        let minx = x0.floor() as i32 - 1;
        let maxx = x1.ceil() as i32 + 1;
        let miny = y0.floor() as i32 - 1;
        let maxy = y1.ceil() as i32 + 1;
        let w = (maxx - minx) as usize;
        let h = (maxy - miny) as usize;
        if w * h > MAX_PIXELS {
            return None;
        }
        let map = |p: (f32, f32, bool)| -> (f32, f32) {
            (p.0 * s + sub - minx as f32, maxy as f32 - p.1 * s)
        };
        let mut r = Raster::new(w, h);
        let mut start = 0usize;
        for &end in &o.ends {
            if end >= o.pts.len() || end < start {
                return None;
            }
            let c = &o.pts[start..=end];
            start = end + 1;
            let n = c.len();
            if n < 2 {
                continue;
            }
            let mut e: Vec<(f32, f32, bool)> = Vec::with_capacity(n * 2);
            for i in 0..n {
                let p = c[i];
                let q = c[(i + 1) % n];
                e.push(p);
                if !p.2 && !q.2 {
                    e.push(((p.0 + q.0) * 0.5, (p.1 + q.1) * 0.5, true));
                }
            }
            let m = e.len();
            let Some(si) = e.iter().position(|p| p.2) else { continue };
            let mut cur = map(e[si]);
            let mut k = 1;
            while k <= m {
                let p = e[(si + k) % m];
                if p.2 {
                    let t = map(p);
                    r.line(cur, t);
                    cur = t;
                    k += 1;
                } else {
                    let nx = map(e[(si + k + 1) % m]);
                    r.quad(cur, map(p), nx);
                    cur = nx;
                    k += 2;
                }
            }
        }
        Some(Glyph {
            width: w as u32,
            height: h as u32,
            left: minx,
            top: maxy,
            coverage: r.finish(),
        })
    }
}

struct Raster {
    w: usize,
    h: usize,
    stride: usize,
    a: Vec<f32>,
}

impl Raster {
    fn new(w: usize, h: usize) -> Raster {
        let stride = w + 2;
        Raster { w, h, stride, a: vec![0.0; stride * h + 2] }
    }

    #[inline]
    fn add(&mut self, i: usize, v: f32) {
        if let Some(c) = self.a.get_mut(i) {
            *c += v;
        }
    }

    fn quad(&mut self, p0: (f32, f32), c: (f32, f32), p2: (f32, f32)) {
        let dx = p0.0 - 2.0 * c.0 + p2.0;
        let dy = p0.1 - 2.0 * c.1 + p2.1;
        let dd = (dx * dx + dy * dy).sqrt();
        // error ~ dd / (4 n^2) <= 0.1
        let n = ((dd / 0.4).sqrt().ceil() as usize).clamp(1, 64);
        let mut prev = p0;
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let u = 1.0 - t;
            let p = if i == n {
                p2
            } else {
                (
                    u * u * p0.0 + 2.0 * u * t * c.0 + t * t * p2.0,
                    u * u * p0.1 + 2.0 * u * t * c.1 + t * t * p2.1,
                )
            };
            self.line(prev, p);
            prev = p;
        }
    }

    fn line(&mut self, p0: (f32, f32), p1: (f32, f32)) {
        let (w, h) = (self.w as f32, self.h as f32);
        let cl = |p: (f32, f32)| (p.0.clamp(0.0, w), p.1.clamp(0.0, h));
        let (p0, p1) = (cl(p0), cl(p1));
        if p0.1 == p1.1 {
            return;
        }
        let (dir, p0, p1) = if p0.1 < p1.1 { (1.0f32, p0, p1) } else { (-1.0, p1, p0) };
        let dxdy = (p1.0 - p0.0) / (p1.1 - p0.1);
        let mut x = p0.0;
        let ystart = p0.1 as usize;
        let yend = (p1.1.ceil() as usize).min(self.h);
        for y in ystart..yend {
            let ls = y * self.stride;
            let yf = y as f32;
            let dy = (yf + 1.0).min(p1.1) - yf.max(p0.1);
            let xnext = x + dxdy * dy;
            let d = dy * dir;
            let (xa, xb) = if x < xnext { (x, xnext) } else { (xnext, x) };
            let x0f = xa.floor();
            let x0i = x0f as usize;
            let x1c = xb.ceil();
            let x1i = x1c as usize;
            if x1i <= x0i + 1 {
                let xmf = 0.5 * (x + xnext) - x0f;
                self.add(ls + x0i, d - d * xmf);
                self.add(ls + x0i + 1, d * xmf);
            } else {
                let s = 1.0 / (xb - xa);
                let x0fr = xa - x0f;
                let a0 = 0.5 * s * (1.0 - x0fr) * (1.0 - x0fr);
                let x1fr = xb - x1c + 1.0;
                let am = 0.5 * s * x1fr * x1fr;
                self.add(ls + x0i, d * a0);
                if x1i == x0i + 2 {
                    self.add(ls + x0i + 1, d * (1.0 - a0 - am));
                } else {
                    let a1 = s * (1.5 - x0fr);
                    self.add(ls + x0i + 1, d * (a1 - a0));
                    for xi in x0i + 2..x1i - 1 {
                        self.add(ls + xi, d * s);
                    }
                    let a2 = a1 + (x1i - x0i - 3) as f32 * s;
                    self.add(ls + x1i - 1, d * (1.0 - a2 - am));
                }
                self.add(ls + x1i, d * am);
            }
            x = xnext;
        }
    }

    fn finish(self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.w * self.h);
        for y in 0..self.h {
            let mut acc = 0.0f32;
            for x in 0..self.w {
                acc += self.a[y * self.stride + x];
                out.push((acc.abs().min(1.0) * 255.0 + 0.5) as u8);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn be16(v: &mut Vec<u8>, x: u16) {
        v.extend_from_slice(&x.to_be_bytes());
    }

    /// Minimal font: upem 10. gid1 'A' = square 0..10. gid2 'B' = composite of gid1 offset (3,4).
    fn tiny_font() -> Vec<u8> {
        let mut head = vec![0u8; 54];
        head[18..20].copy_from_slice(&10u16.to_be_bytes());
        // indexToLocFormat 0 (short)
        let mut maxp = vec![0u8; 6];
        maxp[4..6].copy_from_slice(&3u16.to_be_bytes());
        let mut hhea = vec![0u8; 36];
        hhea[4..6].copy_from_slice(&8i16.to_be_bytes());
        hhea[6..8].copy_from_slice(&(-2i16).to_be_bytes());
        hhea[8..10].copy_from_slice(&1i16.to_be_bytes());
        hhea[34..36].copy_from_slice(&3u16.to_be_bytes());
        let mut hmtx = Vec::new();
        for a in [5u16, 12, 12] {
            be16(&mut hmtx, a);
            be16(&mut hmtx, 0);
        }
        // glyph 1: simple square
        let mut g1 = Vec::new();
        be16(&mut g1, 1);
        for v in [0u16, 0, 10, 10] {
            be16(&mut g1, v);
        }
        be16(&mut g1, 3); // endPts
        be16(&mut g1, 0); // instr len
        g1.extend_from_slice(&[1, 1, 1, 1]); // on-curve, i16 coords
        for dx in [0i16, 10, 0, -10] {
            be16(&mut g1, dx as u16);
        }
        for dy in [0i16, 0, 10, 0] {
            be16(&mut g1, dy as u16);
        }
        // points: (0,0),(10,0),(10,10),(0,10) -> clockwise? (0,0)->(10,0)->(10,10) is CCW; fine either way
        // glyph 2: composite
        let mut g2 = Vec::new();
        be16(&mut g2, 0xFFFF);
        for v in [0u16, 0, 0, 0] {
            be16(&mut g2, v);
        }
        be16(&mut g2, 0x0001 | 0x0002);
        be16(&mut g2, 1);
        be16(&mut g2, 3);
        be16(&mut g2, 4);
        while g1.len() % 4 != 0 {
            g1.push(0);
        }
        while g2.len() % 4 != 0 {
            g2.push(0);
        }
        let mut glyf = g1.clone();
        glyf.extend_from_slice(&g2);
        let mut loca = Vec::new();
        for o in [0usize, 0, g1.len(), g1.len() + g2.len()] {
            be16(&mut loca, (o / 2) as u16);
        }
        // cmap format 4: 'A'..'B' -> gid 1.. ; delta = 1 - 65
        let mut sub = Vec::new();
        be16(&mut sub, 4);
        be16(&mut sub, 32);
        be16(&mut sub, 0);
        be16(&mut sub, 4); // segCountX2
        be16(&mut sub, 4);
        be16(&mut sub, 1);
        be16(&mut sub, 0);
        be16(&mut sub, 66);
        be16(&mut sub, 0xFFFF);
        be16(&mut sub, 0);
        be16(&mut sub, 65);
        be16(&mut sub, 0xFFFF);
        be16(&mut sub, (1i32 - 65) as u16);
        be16(&mut sub, 1);
        be16(&mut sub, 0);
        be16(&mut sub, 0);
        let mut cmap = Vec::new();
        be16(&mut cmap, 0);
        be16(&mut cmap, 1);
        be16(&mut cmap, 3);
        be16(&mut cmap, 1);
        cmap.extend_from_slice(&12u32.to_be_bytes());
        cmap.extend_from_slice(&sub);

        let tabs: Vec<(&[u8; 4], Vec<u8>)> = vec![
            (b"cmap", cmap),
            (b"glyf", glyf),
            (b"head", head),
            (b"hhea", hhea),
            (b"hmtx", hmtx),
            (b"loca", loca),
            (b"maxp", maxp),
        ];
        let mut f = Vec::new();
        f.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        be16(&mut f, tabs.len() as u16);
        be16(&mut f, 0);
        be16(&mut f, 0);
        be16(&mut f, 0);
        let mut off = 12 + tabs.len() * 16;
        for (t, d) in &tabs {
            f.extend_from_slice(*t);
            f.extend_from_slice(&0u32.to_be_bytes());
            f.extend_from_slice(&(off as u32).to_be_bytes());
            f.extend_from_slice(&(d.len() as u32).to_be_bytes());
            off += d.len();
        }
        for (_, d) in &tabs {
            f.extend_from_slice(d);
        }
        f
    }

    #[test]
    fn square_exact() {
        let f = Font::parse(tiny_font()).unwrap();
        assert!(f.has_glyph('A') && !f.has_glyph('C'));
        let g = f.glyph('A', 10.0, 0.0).unwrap();
        assert_eq!((g.width, g.height, g.left, g.top), (12, 12, -1, 11));
        for y in 0..12u32 {
            for x in 0..12u32 {
                let inside = (1..=10).contains(&x) && (1..=10).contains(&y);
                let v = g.coverage[(y * 12 + x) as usize];
                assert_eq!(v, if inside { 255 } else { 0 }, "({x},{y})");
            }
        }
        assert_eq!(f.advance('A', 20.0), 24.0);
        let m = f.metrics(10.0);
        assert_eq!((m.ascent, m.descent, m.line_gap), (8.0, 2.0, 1.0));
    }

    #[test]
    fn half_pixel_square() {
        let f = Font::parse(tiny_font()).unwrap();
        let g = f.glyph('A', 10.0, 0.5).unwrap();
        // x spans 0.5..10.5; column 0 (pad) empty, col1 half, col 11 half
        let row = 5 * g.width as usize;
        assert_eq!(g.coverage[row + 1], 128);
        assert_eq!(g.coverage[row + 5], 255);
        assert_eq!(g.coverage[row + 11], 128);
    }

    #[test]
    fn composite_offset() {
        let f = Font::parse(tiny_font()).unwrap();
        let g = f.glyph('B', 10.0, 0.0).unwrap();
        assert_eq!((g.left, g.top), (2, 15));
        let w = g.width as usize;
        assert_eq!(g.coverage[w + 1], 255); // first row below padding, x=3
        assert_eq!(g.coverage[0], 0);
    }

    #[test]
    fn bad_args() {
        let f = Font::parse(tiny_font()).unwrap();
        assert!(f.glyph('A', f32::NAN, 0.0).is_none());
        assert!(f.glyph('A', -1.0, 0.0).is_none());
        assert!(f.glyph('A', 1e9, 0.0).is_none());
        assert_eq!(f.kern('A', 'B', 10.0), 0.0);
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
    }

    fn exercise(data: Vec<u8>) {
        if let Ok(f) = Font::parse(data) {
            let _ = f.metrics(16.0);
            for ch in "AB Hgo\u{e9}\u{2026}\u{2019}W".chars() {
                let _ = f.has_glyph(ch);
                let _ = f.advance(ch, 16.0);
                let _ = f.kern(ch, 'o', 16.0);
                let _ = f.glyph(ch, 18.0, 0.25);
            }
        }
    }

    fn fuzz(base: &[u8]) {
        let mut i = 0;
        while i < base.len() {
            exercise(base[..i].to_vec());
            i += 997;
        }
        let mut r = Rng(0x9E3779B97F4A7C15);
        for n in 0..2000 {
            let mut d = base.to_vec();
            let flips = 1 + (r.next() % 4) as usize;
            for _ in 0..flips {
                let span = if n % 2 == 0 { d.len() } else { d.len().min(1024) };
                let p = (r.next() as usize) % span;
                d[p] ^= 1 << (r.next() % 8);
                if r.next() % 4 == 0 {
                    d[p] = r.next() as u8;
                }
            }
            exercise(d);
        }
    }

    #[test]
    fn fuzz_tiny() {
        let t = tiny_font();
        for i in 0..t.len() {
            exercise(t[..i].to_vec());
        }
        fuzz(&t);
    }

    fn open_sans(name: &str) -> Option<Font> {
        let p = format!("/usr/share/fonts/open-sans/{name}");
        let d = std::fs::read(p).ok()?;
        Some(Font::parse(d).expect("parse open sans"))
    }

    fn ink(g: &Glyph) -> f64 {
        g.coverage.iter().map(|&c| c as f64 / 255.0).sum()
    }

    #[test]
    fn open_sans_checks() {
        for name in ["OpenSans-Regular.ttf", "OpenSans-Semibold.ttf"] {
            let Some(f) = open_sans(name) else { return };
            let h = f.glyph('H', 40.0, 0.0).unwrap();
            assert!((20..=32).contains(&h.width), "H width {}", h.width);
            let (w, hh) = (h.width as usize, h.height as usize);
            let col_full = (0..w).any(|x| (0..hh).filter(|&y| h.coverage[y * w + x] == 255).count() >= 25);
            assert!(col_full, "no filled stem column");
            let sp = f.glyph(' ', 40.0, 0.0).unwrap();
            assert_eq!(sp.width, 0);
            assert!(f.advance(' ', 40.0) > 0.0);
            for ch in ['\u{e9}', '\u{2026}', '\u{2019}'] {
                assert!(f.has_glyph(ch), "{ch}");
            }
            assert!(!f.has_glyph('\u{10FFFF}'));
            assert!(f.advance('i', 20.0) < f.advance('W', 20.0));
            let a = f.glyph('o', 20.0, 0.0).unwrap();
            let b = f.glyph('o', 20.0, 0.5).unwrap();
            assert!(a.coverage != b.coverage || a.width != b.width);
            let r = ink(&f.glyph('o', 40.0, 0.0).unwrap()) / ink(&a);
            assert!((3.5..4.5).contains(&r), "ink ratio {r}");
            let m = f.metrics(20.0);
            assert!(m.ascent > 0.0 && m.descent > 0.0);
            let _ = f.kern('A', 'V', 20.0);
            for ch in ('a'..='z').chain('A'..='Z') {
                assert!(f.glyph(ch, 24.0, 0.0).is_some(), "{ch}");
            }
        }
    }

    #[test]
    fn open_sans_fuzz() {
        let Ok(d) = std::fs::read("/usr/share/fonts/open-sans/OpenSans-Regular.ttf") else { return };
        fuzz(&d);
    }

    #[test]
    fn perf_g() {
        let Some(f) = open_sans("OpenSans-Regular.ttf") else { return };
        let t = std::time::Instant::now();
        for _ in 0..200 {
            let _ = f.glyph('g', 24.0, 0.0);
        }
        eprintln!("g@24px: {:?} per glyph (this build profile)", t.elapsed() / 200);
    }
}
