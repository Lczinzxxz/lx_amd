//! Text: two bundled-at-runtime weights (regular, semibold), a glyph cache, measuring, ellipsis and wrapping.
//! Sizes are in canvas pixels. Pen positions are fractional; glyphs are cached per quarter-pixel.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

use cac_core::fasthash::FastMap as CoreFastMap;
use cac_font::{Font, Glyph};

use crate::canvas::{Canvas, Color};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Weight {
    Regular,
    Semibold,
}

/// A multiply-rotate hasher for the small integer keys of the glyph and metric caches (SipHash costs more than the
/// lookup it guards, once per glyph per frame).
#[derive(Default, Clone, Copy)]
struct FastHasher(u64);

impl Hasher for FastHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(b as u64);
        }
    }
    fn write_u8(&mut self, i: u8) {
        self.write_u64(i as u64);
    }
    fn write_u32(&mut self, i: u32) {
        self.write_u64(i as u64);
    }
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    fn write_usize(&mut self, i: usize) {
        self.write_u64(i as u64);
    }
}

type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FastHasher>>;

/// What measuring and drawing ask a font again and again at one (weight, size): per character the character that is
/// drawn (`?` when the font lacks it) with its advance, and per pair its kerning.
#[derive(Default)]
struct SizeTab {
    ascii: Vec<Option<(char, f32)>>,
    other: FastMap<char, (char, f32)>,
    kern: FastMap<(char, char), f32>,
}

impl SizeTab {
    fn adv(&mut self, f: &Font, ch: char, px: f32) -> (char, f32) {
        let compute = || {
            let fb = if f.has_glyph(ch) { ch } else { '?' };
            (fb, f.advance(fb, px))
        };
        if (ch as u32) < 128 {
            if self.ascii.is_empty() {
                self.ascii = vec![None; 128];
            }
            *self.ascii[ch as usize].get_or_insert_with(compute)
        } else {
            *self.other.entry(ch).or_insert_with(compute)
        }
    }

    fn kern(&mut self, f: &Font, a: char, b: char, px: f32) -> f32 {
        *self.kern.entry((a, b)).or_insert_with(|| f.kern(a, b, px))
    }
}

pub struct Text {
    regular: Font,
    semibold: Font,
    cache: FastMap<(Weight, char, u32, u8), Option<Glyph>>,
    sizes: RefCell<FastMap<(Weight, u32), SizeTab>>,
    /// `ellipsize` results by (weight, size bits, max width bits), then the string -> (cut text, pixel width);
    /// cleared when it grows past ELLIPSIZE_CACHE_MAX strings.
    cut: RefCell<(usize, CoreFastMap<(Weight, u32, u32), CoreFastMap<String, (String, f32)>>)>,
}

const ELLIPSIZE_CACHE_MAX: usize = 4096;

impl Text {
    pub fn new(regular: Vec<u8>, semibold: Vec<u8>) -> Result<Text, String> {
        Ok(Text { regular: Font::parse(regular)?, semibold: Font::parse(semibold)?, cache: FastMap::default(), sizes: RefCell::new(FastMap::default()), cut: RefCell::new((0, CoreFastMap::default())) })
    }

    /// The bundled Open Sans (Regular and Semibold), zlib-compressed in the binary and inflated once on startup.
    pub fn embedded() -> Result<Text, String> {
        let inflate = |name: &str, data: &[u8]| {
            miniz_oxide::inflate::decompress_to_vec_zlib(data).map_err(|e| format!("{name}: inflate failed ({e:?})"))
        };
        let reg = inflate("OpenSans-Regular.ttf", include_bytes!("../assets/OpenSans-Regular.ttf.zlib"))?;
        let semi = inflate("OpenSans-Semibold.ttf", include_bytes!("../assets/OpenSans-Semibold.ttf.zlib"))?;
        Text::new(reg, semi)
    }

    /// Loads Open Sans from the system font folder (the prototype's source; the DLL embeds its own copy).
    pub fn load_system() -> Result<Text, String> {
        let read = |n: &str| std::fs::read(format!("/usr/share/fonts/open-sans/{n}")).map_err(|e| format!("{n}: {e}"));
        Text::new(read("OpenSans-Regular.ttf")?, read("OpenSans-Semibold.ttf")?)
    }

    fn font(&self, w: Weight) -> &Font {
        match w {
            Weight::Regular => &self.regular,
            Weight::Semibold => &self.semibold,
        }
    }

    pub fn ascent(&self, w: Weight, px: f32) -> f32 {
        self.font(w).metrics(px).ascent
    }

    /// Height of one line of text at this size.
    pub fn line_height(&self, w: Weight, px: f32) -> f32 {
        let m = self.font(w).metrics(px);
        (m.ascent + m.descent + m.line_gap).max(px * 1.2)
    }

    pub fn measure(&self, s: &str, w: Weight, px: f32) -> f32 {
        let f = self.font(w);
        let mut sizes = self.sizes.borrow_mut();
        let tab = sizes.entry((w, px.to_bits())).or_default();
        let mut x = 0.0;
        let mut prev: Option<char> = None;
        for ch in s.chars() {
            let (ch, adv) = tab.adv(f, ch, px);
            if let Some(p) = prev {
                x += tab.kern(f, p, ch, px);
            }
            x += adv;
            prev = Some(ch);
        }
        x
    }

    /// `s` cut to fit `max_w`, with an ellipsis when something was cut.
    pub fn ellipsize(&self, s: &str, w: Weight, px: f32, max_w: f32) -> String {
        self.ellipsize_with_width(s, w, px, max_w).0
    }

    /// `s` cut to fit `max_w`, with an ellipsis when something was cut, and its measured pixel width.
    pub fn ellipsize_with_width(&self, s: &str, w: Weight, px: f32, max_w: f32) -> (String, f32) {
        let key = (w, px.to_bits(), max_w.to_bits());
        if let Some(hit) = self.cut.borrow().1.get(&key).and_then(|m| m.get(s)) {
            return hit.clone();
        }
        let out = self.ellipsize_uncached(s, w, px, max_w);
        let tw = self.measure(&out, w, px);
        let mut c = self.cut.borrow_mut();
        if c.0 >= ELLIPSIZE_CACHE_MAX {
            c.0 = 0;
            c.1.clear();
        }
        c.0 += 1;
        c.1.entry(key).or_default().insert(s.to_string(), (out.clone(), tw));
        (out, tw)
    }

    fn ellipsize_uncached(&self, s: &str, w: Weight, px: f32, max_w: f32) -> String {
        if self.measure(s, w, px) <= max_w {
            return s.to_string();
        }
        let dots = self.measure("…", w, px);
        // the running width of the kept prefix, summed in the order `measure` sums it (same floats as measuring it)
        let f = self.font(w);
        let mut sizes = self.sizes.borrow_mut();
        let tab = sizes.entry((w, px.to_bits())).or_default();
        let mut x = 0.0;
        let mut prev: Option<char> = None;
        let mut end = 0;
        for (at, ch) in s.char_indices() {
            let (fb, adv) = tab.adv(f, ch, px);
            let mut nx = x;
            if let Some(p) = prev {
                nx += tab.kern(f, p, fb, px);
            }
            nx += adv;
            if nx + dots > max_w {
                break;
            }
            x = nx;
            prev = Some(fb);
            end = at + ch.len_utf8();
        }
        format!("{}…", s[..end].trim_end())
    }

    /// Word-wrapped lines, at most `max_lines`; the last line is ellipsized if text remains.
    pub fn wrap(&self, s: &str, w: Weight, px: f32, max_w: f32, max_lines: usize) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        let mut cur = String::new();
        let mut words = s.split_whitespace().peekable();
        while let Some(word) = words.next() {
            let t = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
            if self.measure(&t, w, px) <= max_w {
                cur = t;
                continue;
            }
            if cur.is_empty() {
                // one word longer than the line
                cur = self.ellipsize(word, w, px, max_w);
                lines.push(std::mem::take(&mut cur));
            } else {
                lines.push(std::mem::take(&mut cur));
                cur = word.to_string();
            }
            if lines.len() == max_lines {
                break;
            }
        }
        if lines.len() < max_lines && !cur.is_empty() {
            lines.push(cur);
        } else if lines.len() == max_lines {
            // text remains if there are more words or the loop stopped early
            if words.peek().is_some() || !cur.is_empty() {
                if let Some(last) = lines.last_mut() {
                    *last = self.ellipsize(&format!("{last} {cur} {}", words.collect::<Vec<_>>().join(" ")), w, px, max_w);
                }
            }
        }
        lines
    }

    /// Rasterises the printable ASCII glyphs of both weights at each size (every quarter-pixel pen phase) into the
    /// cache, so the first frame does not pay for them. Sizes are canvas pixels, as `draw` takes them.
    pub fn prewarm(&mut self, sizes: &[f32]) {
        for w in [Weight::Regular, Weight::Semibold] {
            let font = match w {
                Weight::Regular => &self.regular,
                Weight::Semibold => &self.semibold,
            };
            for &px in sizes {
                let q = (px * 4.0).round() as u32;
                for ch in '!'..='~' {
                    for sub in 0..4u8 {
                        self.cache.entry((w, ch, q, sub)).or_insert_with(|| font.glyph(ch, px, sub as f32 / 4.0));
                    }
                }
            }
        }
    }

    /// Draws `s` with its baseline at `y`, starting at `x`.
    pub fn draw(&mut self, cv: &mut Canvas, s: &str, x: f32, baseline: f32, w: Weight, px: f32, c: Color) {
        let font = match w {
            Weight::Regular => &self.regular,
            Weight::Semibold => &self.semibold,
        };
        let tab = self.sizes.get_mut().entry((w, px.to_bits())).or_default();
        let mut pen = x;
        let mut prev: Option<char> = None;
        let q = (px * 4.0).round() as u32;
        let base = baseline.round() as i32;
        for ch in s.chars() {
            let (ch, adv) = tab.adv(font, ch, px);
            if let Some(p) = prev {
                pen += tab.kern(font, p, ch, px);
            }
            let ix = pen.floor();
            let sub = ((pen - ix) * 4.0).floor() as u8;
            let g = self.cache.entry((w, ch, q, sub)).or_insert_with(|| font.glyph(ch, px, sub as f32 / 4.0));
            if let Some(g) = g {
                if g.width > 0 {
                    cv.blit_coverage(ix as i32 + g.left, base - g.top, g.width, g.height, &g.coverage, c);
                }
            }
            pen += adv;
            prev = Some(ch);
        }
    }
}
