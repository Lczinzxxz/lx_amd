//! Small PNG reader: every colour type and bit depth, Adam7, tRNS, output RGBA8.
//! Same result as the `png` crate with `EXPAND | STRIP_16`, without its SIMD checksum code.

const SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

#[derive(Debug, PartialEq, Eq)]
pub enum PngError {
    Damaged,
    Size,
}

type R<T> = Result<T, PngError>;

fn crc32(parts: &[&[u8]]) -> u32 {
    let mut table = [0u32; 256];
    for (n, t) in table.iter_mut().enumerate() {
        let mut c = n as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
        *t = c;
    }
    let mut c = !0u32;
    for p in parts {
        for &b in *p {
            c = table[((c ^ u32::from(b)) & 0xFF) as usize] ^ (c >> 8);
        }
    }
    !c
}

struct Header {
    w: usize,
    h: usize,
    depth: usize,
    color: u8,
    interlace: bool,
}

impl Header {
    fn channels(&self) -> usize {
        match self.color {
            2 => 3,
            4 => 2,
            6 => 4,
            _ => 1,
        }
    }
    fn row_bytes(&self, width: usize) -> usize {
        (width * self.channels() * self.depth).div_ceil(8)
    }
}

/// Adam7 passes as (x start, y start, x step, y step).
const ADAM7: [(usize, usize, usize, usize); 7] =
    [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)];

fn passes(hd: &Header) -> Vec<(usize, usize, usize, usize)> {
    if !hd.interlace {
        return vec![(0, 0, 1, 1)];
    }
    ADAM7.to_vec()
}

fn pass_dims(hd: &Header, p: (usize, usize, usize, usize)) -> (usize, usize) {
    let (xs, ys, dx, dy) = p;
    ((hd.w + dx - 1 - xs.min(hd.w + dx - 1)) / dx, (hd.h + dy - 1 - ys.min(hd.h + dy - 1)) / dy)
}

fn unfilter(hd: &Header, raw: &mut [u8], rb: usize, rows: usize) -> R<()> {
    let bpp = (hd.channels() * hd.depth).div_ceil(8).max(1);
    let stride = rb + 1;
    for y in 0..rows {
        let (before, cur) = raw.split_at_mut(y * stride);
        let prev: Option<&[u8]> = if y == 0 { None } else { Some(&before[(y - 1) * stride + 1..]) };
        let ft = cur[0];
        let line = &mut cur[1..stride];
        for i in 0..rb {
            let a = if i >= bpp { line[i - bpp] } else { 0 };
            let b = prev.map_or(0, |p| p[i]);
            let c = if i >= bpp { prev.map_or(0, |p| p[i - bpp]) } else { 0 };
            let add = match ft {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                4 => {
                    let (ia, ib, ic) = (i16::from(a), i16::from(b), i16::from(c));
                    let p = ia + ib - ic;
                    let (pa, pb, pc) = ((p - ia).abs(), (p - ib).abs(), (p - ic).abs());
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
                _ => return Err(PngError::Damaged),
            };
            line[i] = line[i].wrapping_add(add);
        }
    }
    Ok(())
}

pub fn decode(d: &[u8]) -> R<(usize, usize, Vec<u8>)> {
    if d.len() < 8 || &d[..8] != SIG {
        return Err(PngError::Damaged);
    }
    let mut pos = 8;
    let mut hd: Option<Header> = None;
    let mut plte: Vec<u8> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut idat: Vec<u8> = Vec::new();
    let mut seen_idat = false;
    loop {
        if d.len() < pos + 8 {
            if seen_idat {
                break;
            }
            return Err(PngError::Damaged);
        }
        let len = u32::from_be_bytes(d[pos..pos + 4].try_into().unwrap()) as usize;
        let ty = &d[pos + 4..pos + 8];
        let end = pos.checked_add(12).and_then(|v| v.checked_add(len)).ok_or(PngError::Damaged)?;
        if d.len() < end {
            if seen_idat && ty != b"IDAT" {
                break;
            }
            return Err(PngError::Damaged);
        }
        let body = &d[pos + 8..pos + 8 + len];
        let crc = u32::from_be_bytes(d[end - 4..end].try_into().unwrap());
        if seen_idat && ty != b"IDAT" {
            break;
        }
        if crc32(&[ty, body]) != crc {
            return Err(PngError::Damaged);
        }
        match ty {
            b"IHDR" if hd.is_none() => {
                if len != 13 {
                    return Err(PngError::Damaged);
                }
                let w = u32::from_be_bytes(body[0..4].try_into().unwrap()) as usize;
                let h = u32::from_be_bytes(body[4..8].try_into().unwrap()) as usize;
                let (depth, color) = (usize::from(body[8]), body[9]);
                let ok = match color {
                    0 => matches!(depth, 1 | 2 | 4 | 8 | 16),
                    3 => matches!(depth, 1 | 2 | 4 | 8),
                    2 | 4 | 6 => matches!(depth, 8 | 16),
                    _ => false,
                };
                if !ok || body[10] != 0 || body[11] != 0 || body[12] > 1 {
                    return Err(PngError::Damaged);
                }
                hd = Some(Header { w, h, depth, color, interlace: body[12] == 1 });
            }
            _ if hd.is_none() => return Err(PngError::Damaged),
            b"PLTE" => {
                if len % 3 != 0 || len > 768 {
                    return Err(PngError::Damaged);
                }
                plte = body.to_vec();
            }
            b"tRNS" => trns = body.to_vec(),
            b"IDAT" => {
                if !seen_idat {
                    seen_idat = true;
                    let h = hd.as_ref().unwrap();
                    if h.color == 3 && plte.is_empty() {
                        return Err(PngError::Damaged);
                    }
                    if h.w == 0 || h.h == 0 || h.w.saturating_mul(h.h) > 64 << 20 {
                        return Err(PngError::Size);
                    }
                }
                idat.extend_from_slice(body);
            }
            b"IEND" => break,
            _ => {}
        }
        pos = end;
    }
    let hd = hd.ok_or(PngError::Damaged)?;
    if !seen_idat {
        return Err(PngError::Damaged);
    }
    let plan: Vec<_> = passes(&hd)
        .into_iter()
        .map(|p| {
            let (pw, ph) = pass_dims(&hd, p);
            (p, pw, ph)
        })
        .collect();
    let total: usize = plan.iter().filter(|(_, pw, ph)| *pw > 0 && *ph > 0).map(|&(_, pw, ph)| (hd.row_bytes(pw) + 1) * ph).sum();
    let mut raw = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&idat, total).map_err(|_| PngError::Damaged)?;
    if raw.len() < total {
        return Err(PngError::Damaged);
    }
    let mut rgba = vec![0u8; hd.w * hd.h * 4];
    let mut off = 0;
    for (p, pw, ph) in plan {
        if pw == 0 || ph == 0 {
            continue;
        }
        let rb = hd.row_bytes(pw);
        let size = (rb + 1) * ph;
        let block = &mut raw[off..off + size];
        off += size;
        unfilter(&hd, block, rb, ph)?;
        for y in 0..ph {
            let line = &block[y * (rb + 1) + 1..(y + 1) * (rb + 1)];
            for x in 0..pw {
                let px = pixel(&hd, line, x, &plte, &trns);
                let (ox, oy) = (p.0 + x * p.2, p.1 + y * p.3);
                let i = (oy * hd.w + ox) * 4;
                rgba[i..i + 4].copy_from_slice(&px);
            }
        }
    }
    Ok((hd.w, hd.h, rgba))
}

fn sample(line: &[u8], depth: usize, idx: usize) -> u16 {
    match depth {
        16 => u16::from_be_bytes([line[idx * 2], line[idx * 2 + 1]]),
        8 => u16::from(line[idx]),
        _ => {
            let bit = idx * depth;
            let shift = 8 - depth - (bit % 8);
            u16::from((line[bit / 8] >> shift) & ((1u8 << depth) - 1))
        }
    }
}

fn pixel(hd: &Header, line: &[u8], x: usize, plte: &[u8], trns: &[u8]) -> [u8; 4] {
    let dp = hd.depth;
    let top = |v: u16| if dp == 16 { (v >> 8) as u8 } else { v as u8 };
    match hd.color {
        0 => {
            let v = sample(line, dp, x);
            let g = if dp < 8 { (u32::from(v) * 255 / ((1u32 << dp) - 1)) as u8 } else { top(v) };
            let a = if trns.len() >= 2 && u16::from_be_bytes([trns[0], trns[1]]) == v { 0 } else { 255 };
            [g, g, g, a]
        }
        2 => {
            let s = [sample(line, dp, x * 3), sample(line, dp, x * 3 + 1), sample(line, dp, x * 3 + 2)];
            let key = trns.len() >= 6 && (0..3).all(|k| u16::from_be_bytes([trns[k * 2], trns[k * 2 + 1]]) == s[k]);
            [top(s[0]), top(s[1]), top(s[2]), if key { 0 } else { 255 }]
        }
        3 => {
            let i = usize::from(sample(line, dp, x));
            let c = plte.get(i * 3..i * 3 + 3).unwrap_or(&[0, 0, 0]);
            [c[0], c[1], c[2], trns.get(i).copied().unwrap_or(255)]
        }
        4 => {
            let g = top(sample(line, dp, x * 2));
            [g, g, g, top(sample(line, dp, x * 2 + 1))]
        }
        _ => [
            top(sample(line, dp, x * 4)),
            top(sample(line, dp, x * 4 + 1)),
            top(sample(line, dp, x * 4 + 2)),
            top(sample(line, dp, x * 4 + 3)),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u32 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 33) as u32
        }
    }

    /// The decoder this one replaced, kept as the reference.
    fn oracle(d: &[u8]) -> Result<(usize, usize, Vec<u8>), String> {
        let mut dec = png::Decoder::new(std::io::Cursor::new(d));
        dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut rd = dec.read_info().map_err(|e| e.to_string())?;
        let (w, h) = (rd.info().width as usize, rd.info().height as usize);
        if w == 0 || h == 0 || w * h > 64 << 20 {
            return Err("size".into());
        }
        let mut buf = vec![0u8; rd.output_buffer_size().ok_or("big")?];
        let fr = rd.next_frame(&mut buf).map_err(|e| e.to_string())?;
        let px = &buf[..fr.buffer_size()];
        let mut rgba = Vec::with_capacity(w * h * 4);
        match fr.color_type {
            png::ColorType::Rgba => rgba.extend_from_slice(px),
            png::ColorType::Rgb => px.chunks_exact(3).for_each(|c| rgba.extend_from_slice(&[c[0], c[1], c[2], 255])),
            png::ColorType::Grayscale => px.iter().for_each(|&g| rgba.extend_from_slice(&[g, g, g, 255])),
            png::ColorType::GrayscaleAlpha => px.chunks_exact(2).for_each(|c| rgba.extend_from_slice(&[c[0], c[0], c[0], c[1]])),
            png::ColorType::Indexed => return Err("indexed".into()),
        }
        if rgba.len() != w * h * 4 {
            return Err("len".into());
        }
        Ok((w, h, rgba))
    }

    fn pack(samples: &[u16], depth: usize) -> Vec<u8> {
        let mut out = Vec::new();
        match depth {
            16 => samples.iter().for_each(|s| out.extend_from_slice(&s.to_be_bytes())),
            8 => out.extend(samples.iter().map(|&s| s as u8)),
            _ => {
                for ch in samples.chunks(8 / depth) {
                    let mut b = 0u8;
                    for (i, &s) in ch.iter().enumerate() {
                        b |= (s as u8) << (8 - depth * (i + 1));
                    }
                    out.push(b);
                }
            }
        }
        out
    }

    fn filtered(ft: u8, row: &[u8], prev: &[u8], bpp: usize) -> Vec<u8> {
        let mut o = vec![ft];
        for i in 0..row.len() {
            let a = if i >= bpp { row[i - bpp] } else { 0 };
            let b = prev[i];
            let c = if i >= bpp { prev[i - bpp] } else { 0 };
            let pred = match ft {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                _ => {
                    let (ia, ib, ic) = (i16::from(a), i16::from(b), i16::from(c));
                    let p = ia + ib - ic;
                    let (pa, pb, pc) = ((p - ia).abs(), (p - ib).abs(), (p - ic).abs());
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
            };
            o.push(row[i].wrapping_sub(pred));
        }
        o
    }

    fn chunk(out: &mut Vec<u8>, ty: &[u8; 4], body: &[u8]) {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(ty);
        out.extend_from_slice(body);
        out.extend_from_slice(&crc32(&[ty, body]).to_be_bytes());
    }

    struct Case {
        w: usize,
        h: usize,
        color: u8,
        depth: usize,
        interlace: bool,
        ft: u8,
        trns: bool,
        seed: u64,
    }

    fn build(c: &Case, via_crate: bool) -> Vec<u8> {
        let ch = match c.color {
            2 => 3,
            4 => 2,
            6 => 4,
            _ => 1,
        };
        let mut rng = Lcg(c.seed);
        let maxv = if c.depth == 16 { 65535u32 } else { (1u32 << c.depth) - 1 };
        let pal_n = if c.color == 3 { ((1usize << c.depth.min(8)).min(37)).max(1) } else { 0 };
        let key: Vec<u16> = (0..ch).map(|_| (rng.next() % (maxv + 1)) as u16).collect();
        let mut s = vec![0u16; c.w * c.h * ch];
        for px in s.chunks_mut(ch) {
            let hit = rng.next() % 3 == 0;
            for (k, v) in px.iter_mut().enumerate() {
                *v = if c.color == 3 {
                    (rng.next() as usize % pal_n) as u16
                } else if hit && c.trns {
                    key[k]
                } else {
                    (rng.next() % (maxv + 1)) as u16
                };
            }
        }
        let palette: Vec<u8> = (0..pal_n * 3).map(|_| rng.next() as u8).collect();
        let mut trns = Vec::new();
        if c.trns {
            match c.color {
                0 => trns.extend_from_slice(&key[0].to_be_bytes()),
                2 => key.iter().for_each(|k| trns.extend_from_slice(&k.to_be_bytes())),
                3 => trns = (0..pal_n / 2 + 1).map(|_| rng.next() as u8).collect(),
                _ => {}
            }
        }
        let row_of = |xs: usize, dx: usize, y: usize, wid: usize| -> Vec<u8> {
            let mut r = Vec::new();
            let mut x = xs;
            let mut n = 0;
            while n < wid {
                r.extend_from_slice(&s[(y * c.w + x) * ch..(y * c.w + x + 1) * ch]);
                x += dx;
                n += 1;
            }
            pack(&r, c.depth)
        };
        let mut out = png_sig();
        let ct = [0u8, 0, 2, 3, 4, 0, 6][c.color as usize];
        let _ = ct;
        if via_crate {
            out.clear();
            let mut enc = png::Encoder::new(&mut out, c.w as u32, c.h as u32);
            enc.set_color(match c.color {
                0 => png::ColorType::Grayscale,
                2 => png::ColorType::Rgb,
                3 => png::ColorType::Indexed,
                4 => png::ColorType::GrayscaleAlpha,
                _ => png::ColorType::Rgba,
            });
            enc.set_depth(match c.depth {
                1 => png::BitDepth::One,
                2 => png::BitDepth::Two,
                4 => png::BitDepth::Four,
                8 => png::BitDepth::Eight,
                _ => png::BitDepth::Sixteen,
            });
            enc.set_filter(match c.ft {
                0 => png::Filter::NoFilter,
                1 => png::Filter::Sub,
                2 => png::Filter::Up,
                3 => png::Filter::Avg,
                _ => png::Filter::Paeth,
            });
            if c.color == 3 {
                enc.set_palette(palette.clone());
            }
            if !trns.is_empty() {
                enc.set_trns(trns.clone());
            }
            let mut wr = enc.write_header().unwrap();
            let mut data = Vec::new();
            for y in 0..c.h {
                data.extend(row_of(0, 1, y, c.w));
            }
            wr.write_image_data(&data).unwrap();
            wr.finish().unwrap();
            return out;
        }
        let mut hdr = Vec::new();
        hdr.extend_from_slice(&(c.w as u32).to_be_bytes());
        hdr.extend_from_slice(&(c.h as u32).to_be_bytes());
        hdr.extend_from_slice(&[c.depth as u8, c.color, 0, 0, u8::from(c.interlace)]);
        chunk(&mut out, b"IHDR", &hdr);
        if c.color == 3 {
            chunk(&mut out, b"PLTE", &palette);
        }
        if !trns.is_empty() {
            chunk(&mut out, b"tRNS", &trns);
        }
        let bpp = (ch * c.depth).div_ceil(8).max(1);
        let mut raw = Vec::new();
        let list: Vec<(usize, usize, usize, usize)> = if c.interlace { ADAM7.to_vec() } else { vec![(0, 0, 1, 1)] };
        for (xs, ys, dx, dy) in list {
            if xs >= c.w || ys >= c.h {
                continue;
            }
            let wid = (c.w - xs).div_ceil(dx);
            let mut prev = vec![0u8; (wid * ch * c.depth).div_ceil(8)];
            let mut y = ys;
            while y < c.h {
                let row = row_of(xs, dx, y, wid);
                raw.extend(filtered(c.ft, &row, &prev, bpp));
                prev = row;
                y += dy;
            }
        }
        let z = miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6);
        // split over several IDAT chunks
        for part in z.chunks(z.len() / 3 + 1) {
            chunk(&mut out, b"IDAT", part);
        }
        chunk(&mut out, b"tEXt", b"k\0v");
        chunk(&mut out, b"IEND", &[]);
        out
    }

    fn png_sig() -> Vec<u8> {
        SIG.to_vec()
    }

    fn kinds() -> Vec<(u8, usize)> {
        vec![(0, 1), (0, 2), (0, 4), (0, 8), (0, 16), (2, 8), (2, 16), (3, 1), (3, 2), (3, 4), (3, 8), (4, 8), (4, 16), (6, 8), (6, 16)]
    }

    #[test]
    fn matches_png_crate_everywhere() {
        let mut n = 0;
        for (color, depth) in kinds() {
            for interlace in [false, true] {
                for ft in 0..5u8 {
                    for (w, h) in [(1, 1), (3, 5), (7, 3), (9, 10), (13, 2), (17, 9)] {
                        for trns in [false, true] {
                            if trns && !matches!(color, 0 | 2 | 3) {
                                continue;
                            }
                            let case = Case { w, h, color, depth, interlace, ft, trns, seed: (n as u64) * 7919 + 1 };
                            n += 1;
                            // the crate encoder cannot write Adam7, so those files come from the local writer
                            let file = build(&case, !interlace);
                            let want = oracle(&file).unwrap_or_else(|e| panic!("oracle {color}/{depth} i{interlace} f{ft} {w}x{h}: {e}"));
                            let got = decode(&file).unwrap_or_else(|_| panic!("decode {color}/{depth} i{interlace} f{ft} {w}x{h} t{trns}"));
                            assert_eq!(got, want, "{color}/{depth} i{interlace} f{ft} {w}x{h} t{trns}");
                            if !interlace {
                                // same pixels through the local writer too
                                let local = build(&case, false);
                                assert_eq!(decode(&local).unwrap(), want, "local {color}/{depth} f{ft} {w}x{h}");
                            }
                        }
                    }
                }
            }
        }
        assert!(n > 1000);
    }

    fn sample_file() -> Vec<u8> {
        build(&Case { w: 9, h: 10, color: 6, depth: 8, interlace: false, ft: 4, trns: false, seed: 5 }, true)
    }

    #[test]
    fn truncated_is_damaged() {
        let f = sample_file();
        for cut in [0, 7, 8, 12, 20, 33, 40, f.len() / 2, f.len() - 40] {
            assert_eq!(decode(&f[..cut]).err(), Some(PngError::Damaged), "cut {cut}");
            assert!(oracle(&f[..cut]).is_err(), "oracle cut {cut}");
        }
    }

    #[test]
    fn bad_crc_is_damaged() {
        let f = sample_file();
        // IHDR crc ends at 8+8+13+4, IDAT crc is the last IDAT chunk
        for at in [8 + 8 + 13 + 3, f.len() - 12 - 4 - 1] {
            let mut g = f.clone();
            g[at] ^= 0x55;
            assert_eq!(decode(&g).err(), Some(PngError::Damaged), "at {at}");
            assert!(oracle(&g).is_err(), "oracle at {at}");
        }
        let mut g = f.clone();
        g[8 + 8 + 2] ^= 1; // IHDR body
        assert_eq!(decode(&g).err(), Some(PngError::Damaged));
    }

    #[test]
    fn oversize_is_size_error() {
        let mut out = png_sig();
        let mut hdr = Vec::new();
        hdr.extend_from_slice(&8193u32.to_be_bytes());
        hdr.extend_from_slice(&8192u32.to_be_bytes());
        hdr.extend_from_slice(&[8, 0, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &hdr);
        chunk(&mut out, b"IDAT", &miniz_oxide::deflate::compress_to_vec_zlib(&[0], 1));
        chunk(&mut out, b"IEND", &[]);
        assert_eq!(decode(&out).err(), Some(PngError::Size));
        assert_eq!(oracle(&out).err().as_deref(), Some("size"));
    }

    #[test]
    fn not_enough_data_is_damaged() {
        let mut out = png_sig();
        let mut hdr = Vec::new();
        hdr.extend_from_slice(&4u32.to_be_bytes());
        hdr.extend_from_slice(&4u32.to_be_bytes());
        hdr.extend_from_slice(&[8, 0, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &hdr);
        chunk(&mut out, b"IDAT", &miniz_oxide::deflate::compress_to_vec_zlib(&[0, 1, 2], 1));
        chunk(&mut out, b"IEND", &[]);
        assert_eq!(decode(&out).err(), Some(PngError::Damaged));
    }
}
