//! Game-native card captures (findings/CI-card-capture.md): small pictures of exactly one catalog item, worn by the
//! preview copy of the loaded body, framed by the section camera and copied from the game's own frame before any of
//! our UI is drawn. Written by the DLL's capture driver (`dll/src/card_capture.rs`) into a local folder beside the
//! DLL; never shipped (local game-derived data, like `thumbs-atlas.bin`).
//!
//! Folder `villain-wear-captures/`, two append-only files:
//!
//! `cards.pack`: the 8-byte magic `VWCPACK1`, then blobs back to back. A blob is one picture:
//! `b"VWC1"`, u16 LE width, u16 LE height (both multiples of 4, 16..=512), then the raw-deflate stream (miniz_oxide) of
//! the picture's BC1 blocks (row-major 4x4 blocks, 8 bytes each: two RGB565 end points LE, 32 bits of 2-bit indices,
//! pixel (x, y) of the block at bits 2*(4y+x); colour0 > colour1 = four colours, else three colours and index 3 =
//! transparent black). 96x120 px = 720 blocks = 5,760 bytes before deflate. Identical pictures are stored once (the
//! index rows share offset and length).
//!
//! `index.tsv`: UTF-8, `\n`, `#` comments, tab separated, `-` = none. One line per capture, appended AFTER its blob is
//! in the pack and synced, so a crash leaves at most unreferenced pack bytes or a torn last line (skipped). A later
//! line for the same key replaces the earlier one (a recapture).
//! ```text
//!  0 item       8 lower-case hex, the exact catalog item id (one id per variation: core/src/catalog.rs)
//!  1 pack       8 lower-case hex, the pack the item was equipped from (0 = the takeover's default)
//!  2 body       16 lower-case hex, the model key of the body that wore it (the preview copy's model)
//!  3 view       token: section camera framing (whole upper legs feet head face neck ear wrist hand hips)
//!  4 variation  the catalog's variation label (no tabs or control characters, at most 64 bytes) or -
//!  5 crop       x,y,w,h: the box of the game's frame the picture was taken from (backbuffer pixels)
//!  6 w          picture width
//!  7 h          picture height
//!  8 fmt        DXGI format number of the backbuffer
//!  9 qc         ok | suspect:<token>   (only ok rows are shown; a suspect row keeps the item from being retaken)
//! 10 sha256     64 lower-case hex of the blob (dedup key, checked on every read)
//! 11 offset     byte offset of the blob in cards.pack
//! 12 len        blob length in bytes (at most 64 KiB)
//! 13 captured   unix seconds
//! ```
//! Split packs (shipped form): `cards.pack` may be followed by `cards.1.pack`, `cards.2.pack`, ... (each its own file
//! with the `VWCPACK1` magic, each under GitHub's 100 MB limit). Index offsets are then global: part N starts at the
//! summed sizes of the parts before it, and a blob never straddles two parts. Parts are read while consecutive names
//! exist. A folder with only `cards.pack` is the single-pack form (offsets are plain file offsets), so old folders
//! read unchanged. The capture writer (`Store`) only ever appends to `cards.pack`; the shipped parts come from
//! `split_dir` (example `cards_split`).
//!
//! Key = (item, pack, body). The browser asks `picture_in(items, shown, strip)`: the capture of the shown variation on
//! the body loaded now, when one exists and passed its check. It replaces the atlas card for that item and is drawn as a
//! verified picture (no "approx." mark). The same call records demand (the card is on screen now; the other
//! variations of the open card), which orders the capture queue (`demand_snapshot`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
#[cfg(any(test, feature = "testkit"))]
use std::sync::OnceLock;
use std::sync::{Arc, Mutex, RwLock};
#[cfg(any(test, feature = "testkit"))]
use std::time::Instant;

use crate::thumbs::{next_card_img_id, CardImg, ImageKind, Picture};

/// SHA-256 shared with the offline capture tools (std only).
#[path = "sha256.rs"]
pub mod sha256;

pub const DIR: &str = "villain-wear-captures";
/// Sibling folder written by `tools/cards-cutout.py` (background-removed BC1 transparent cards).
/// When present beside `DIR`, its cards take priority over raw captures for display.
pub const CUTOUT_DIR: &str = "villain-wear-captures-cutout";
pub const INDEX: &str = "index.tsv";
pub const PACK: &str = "cards.pack";
pub const MAX_PARTS: usize = 64;
pub const PACK_MAGIC: &[u8; 8] = b"VWCPACK1";
pub const BLOB_MAGIC: &[u8; 4] = b"VWC1";
pub const CARD_W: u32 = 96;
pub const CARD_H: u32 = 120;
pub const FIELDS: usize = 14;
pub const MAX_INDEX_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_LINE: usize = 4096;
pub const MAX_ROWS: usize = 200_000;
pub const MAX_BLOB: u32 = 64 * 1024;
pub const MIN_SIDE: u32 = 16;
pub const MAX_SIDE: u32 = 512;
pub const MAX_VARIATION: usize = 64;
/// Decoded pictures kept (46 KB each at 96x120).
pub const LRU: usize = 2048;
/// Decoded bytes kept at most: larger pictures than 96x120 (a card may be up to 512x512) evict sooner than `LRU` says.
pub const LRU_BYTES: usize = 128 << 20;
/// Unix time of the close hair-card camera (villain-wear 96e853851, 12-14: 0.85 m instead of 1.3 m). Head cards
/// captured since fill the card; older ones are drawn through the browser's head window.
pub const HEAD_FRAMING_SINCE: u64 = 1_797_222_481;

/// Whether a capture is a head card of the close hair-card camera (see `HEAD_FRAMING_SINCE`).
pub fn head_framed(view: &str, captured: u64) -> bool {
    view == "head" && captured >= HEAD_FRAMING_SINCE
}

pub const HEADER: &str = "# villain-wear card captures v1 (ui/src/capture_cache.rs); append-only, a later line for the same key wins\n# columns: item pack body view variation crop w h fmt qc sha256 offset len captured\n";

/// (item, pack, body model key).
pub type Key = (u32, u32, u64);

// ------------------------------------------------------------------------------------------------------ BC1 codec

fn to565(c: [f32; 3]) -> u16 {
    let q = |v: f32, m: f32| (v.clamp(0.0, 255.0) * m / 255.0).round() as u16;
    (q(c[0], 31.0) << 11) | (q(c[1], 63.0) << 5) | q(c[2], 31.0)
}

fn from565(c: u16) -> [u8; 3] {
    let (r, g, b) = ((c >> 11) & 31, (c >> 5) & 63, c & 31);
    [((r << 3) | (r >> 2)) as u8, ((g << 2) | (g >> 4)) as u8, ((b << 3) | (b >> 2)) as u8]
}

fn palette(c0: u16, c1: u16) -> [[u8; 4]; 4] {
    let (a, b) = (from565(c0), from565(c1));
    let mix = |k: u16, n: u16| -> [u8; 4] {
        let f = |x: u8, y: u8| ((x as u16 * (n - k) + y as u16 * k + n / 2) / n) as u8;
        [f(a[0], b[0]), f(a[1], b[1]), f(a[2], b[2]), 255]
    };
    if c0 > c1 {
        [[a[0], a[1], a[2], 255], [b[0], b[1], b[2], 255], mix(1, 3), mix(2, 3)]
    } else {
        [[a[0], a[1], a[2], 255], [b[0], b[1], b[2], 255], mix(1, 2), [0, 0, 0, 0]]
    }
}

fn dist2(p: [u8; 4], q: [u8; 4]) -> u32 {
    (0..3).map(|i| (p[i] as i32 - q[i] as i32).pow(2) as u32).sum()
}

/// One 4x4 block (16 RGBA pixels) to 8 bytes. End points along the colours' main axis (power iteration on the
/// covariance), indices by nearest palette colour. Any pixel with alpha < 128 makes it a three-colour block with
/// transparent index 3.
fn encode_block(px: &[[u8; 4]; 16]) -> [u8; 8] {
    let transparent = px.iter().any(|p| p[3] < 128);
    let opaque: Vec<[f32; 3]> = px.iter().filter(|p| p[3] >= 128).map(|p| [p[0] as f32, p[1] as f32, p[2] as f32]).collect();
    if opaque.is_empty() {
        let mut o = [0u8; 8];
        o[4..].copy_from_slice(&[0xff; 4]); // c0 = c1 = 0 (three colours), every index 3
        return o;
    }
    let n = opaque.len() as f32;
    let mean = [0, 1, 2].map(|i| opaque.iter().map(|c| c[i]).sum::<f32>() / n);
    let mut cov = [[0f32; 3]; 3];
    for c in &opaque {
        let d = [c[0] - mean[0], c[1] - mean[1], c[2] - mean[2]];
        for i in 0..3 {
            for j in 0..3 {
                cov[i][j] += d[i] * d[j];
            }
        }
    }
    // power iteration from the column of the channel that varies most
    let m = (0..3).max_by(|&a, &b| cov[a][a].total_cmp(&cov[b][b])).unwrap_or(0);
    let mut axis = [cov[0][m], cov[1][m], cov[2][m]];
    let l0 = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
    axis = if l0 < 1e-6 { [0.577, 0.577, 0.577] } else { [axis[0] / l0, axis[1] / l0, axis[2] / l0] };
    for _ in 0..8 {
        let v = [0, 1, 2].map(|i| cov[i][0] * axis[0] + cov[i][1] * axis[1] + cov[i][2] * axis[2]);
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        if l < 1e-6 {
            break;
        }
        axis = [v[0] / l, v[1] / l, v[2] / l];
    }
    let t = |c: &[f32; 3]| (c[0] - mean[0]) * axis[0] + (c[1] - mean[1]) * axis[1] + (c[2] - mean[2]) * axis[2];
    let (lo, hi) = opaque.iter().fold((f32::MAX, f32::MIN), |(lo, hi), c| (lo.min(t(c)), hi.max(t(c))));
    let at = |k: f32| [mean[0] + axis[0] * k, mean[1] + axis[1] * k, mean[2] + axis[2] * k];
    let (mut c0, mut c1) = (to565(at(hi)), to565(at(lo)));
    if transparent {
        if c0 > c1 {
            std::mem::swap(&mut c0, &mut c1);
        }
    } else if c0 < c1 {
        std::mem::swap(&mut c0, &mut c1);
    } else if c0 == c1 {
        // one colour: four-colour mode needs c0 > c1; every index 0 shows c0 exactly either way
        if c1 > 0 {
            c1 -= 1;
        } else {
            c0 += 1;
        }
    }
    let pal = palette(c0, c1);
    let mut bits = 0u32;
    for (i, p) in px.iter().enumerate() {
        let idx = if p[3] < 128 {
            3
        } else {
            let cands = if transparent { 3 } else { 4 };
            (0..cands).min_by_key(|&k| dist2(*p, pal[k])).unwrap_or(0) as u32
        };
        bits |= idx << (2 * i);
    }
    let mut o = [0u8; 8];
    o[..2].copy_from_slice(&c0.to_le_bytes());
    o[2..4].copy_from_slice(&c1.to_le_bytes());
    o[4..].copy_from_slice(&bits.to_le_bytes());
    o
}

/// RGBA (`w * h * 4`, both multiples of 4) to BC1 blocks.
pub fn bc1_encode(w: u32, h: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let (w, h) = (w as usize, h as usize);
    if w == 0 || h == 0 || w % 4 != 0 || h % 4 != 0 || rgba.len() != w * h * 4 {
        return None;
    }
    let mut out = Vec::with_capacity(w * h / 2);
    for by in (0..h).step_by(4) {
        for bx in (0..w).step_by(4) {
            let mut px = [[0u8; 4]; 16];
            for (i, p) in px.iter_mut().enumerate() {
                let at = ((by + i / 4) * w + bx + i % 4) * 4;
                p.copy_from_slice(&rgba[at..at + 4]);
            }
            out.extend_from_slice(&encode_block(&px));
        }
    }
    Some(out)
}

pub fn bc1_decode(w: u32, h: u32, blocks: &[u8]) -> Option<Vec<u8>> {
    let (w, h) = (w as usize, h as usize);
    if w == 0 || h == 0 || w % 4 != 0 || h % 4 != 0 || blocks.len() != w * h / 2 {
        return None;
    }
    let mut out = vec![0u8; w * h * 4];
    for (k, b) in blocks.chunks_exact(8).enumerate() {
        let (bx, by) = ((k % (w / 4)) * 4, (k / (w / 4)) * 4);
        let pal = palette(u16::from_le_bytes([b[0], b[1]]), u16::from_le_bytes([b[2], b[3]]));
        let bits = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
        for i in 0..16 {
            let at = ((by + i / 4) * w + bx + i % 4) * 4;
            out[at..at + 4].copy_from_slice(&pal[((bits >> (2 * i)) & 3) as usize]);
        }
    }
    Some(out)
}

/// A pack blob: magic, size, raw deflate of the BC1 blocks.
pub fn encode_blob(w: u32, h: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    if !(MIN_SIDE..=MAX_SIDE).contains(&w) || !(MIN_SIDE..=MAX_SIDE).contains(&h) {
        return None;
    }
    let blocks = bc1_encode(w, h, rgba)?;
    let mut b = BLOB_MAGIC.to_vec();
    b.extend_from_slice(&(w as u16).to_le_bytes());
    b.extend_from_slice(&(h as u16).to_le_bytes());
    b.extend_from_slice(&miniz_oxide::deflate::compress_to_vec(&blocks, 10));
    (b.len() as u32 <= MAX_BLOB).then_some(b)
}

/// Blob magic of a WebP card (tools/cards-cutout.py): magic, size, then a WebP file whose 8-bit alpha carries the
/// cut-out edge and its glow.
pub const WEBP_MAGIC: &[u8; 4] = b"VWW1";

/// (w, h, RGBA) of a blob; every size bounded before anything is allocated.
pub fn decode_blob(b: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if b.len() < 8 || b.len() > MAX_BLOB as usize || (&b[..4] != BLOB_MAGIC && &b[..4] != WEBP_MAGIC) {
        return None;
    }
    let (w, h) = (u16::from_le_bytes([b[4], b[5]]) as u32, u16::from_le_bytes([b[6], b[7]]) as u32);
    if !(MIN_SIDE..=MAX_SIDE).contains(&w) || !(MIN_SIDE..=MAX_SIDE).contains(&h) || w % 4 != 0 || h % 4 != 0 {
        return None;
    }
    if &b[..4] == WEBP_MAGIC {
        return decode_webp(w, h, &b[8..]).map(|px| (w, h, px));
    }
    let want = (w * h / 2) as usize;
    let blocks = miniz_oxide::inflate::decompress_to_vec_with_limit(&b[8..], want).ok()?;
    Some((w, h, bc1_decode(w, h, &blocks)?))
}

/// RGBA of a WebP card whose size must match the blob header (checked before the pixel buffer is allocated).
fn decode_webp(w: u32, h: u32, data: &[u8]) -> Option<Vec<u8>> {
    let mut d = image_webp::WebPDecoder::new(std::io::Cursor::new(data)).ok()?;
    if d.dimensions() != (w, h) {
        return None;
    }
    let alpha = d.has_alpha();
    let mut buf = vec![0u8; d.output_buffer_size()?];
    d.read_image(&mut buf).ok()?;
    if alpha {
        return Some(buf);
    }
    Some(buf.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect())
}

// ------------------------------------------------------------------------------------------------------ index

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Qc {
    Ok,
    Suspect(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub item: u32,
    pub pack: u32,
    pub body: u64,
    pub view: String,
    pub variation: Option<String>,
    /// x, y, w, h in backbuffer pixels.
    pub crop: [u32; 4],
    pub w: u32,
    pub h: u32,
    pub fmt: u32,
    pub qc: Qc,
    pub sha256: [u8; 32],
    pub offset: u64,
    pub len: u32,
    pub captured: u64,
}

impl Row {
    pub fn key(&self) -> Key {
        (self.item, self.pack, self.body)
    }
}

pub fn is_token(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
}

/// The catalog's variation label made safe for a column: control characters become spaces, trimmed, cut at
/// `MAX_VARIATION` bytes on a character boundary; empty or `-` = none.
pub fn clean_variation(s: &str) -> Option<String> {
    let mut out = String::new();
    for ch in s.chars() {
        let ch = if ch.is_control() { ' ' } else { ch };
        if out.len() + ch.len_utf8() > MAX_VARIATION {
            break;
        }
        out.push(ch);
    }
    let t = out.trim();
    (!t.is_empty() && t != "-").then(|| t.to_string())
}

fn hex_n(s: &str, n: usize) -> Option<u64> {
    (s.len() == n && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))).then(|| u64::from_str_radix(s, 16).ok()).flatten()
}

pub fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn from_hex32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 ||!s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) {
        return None;
    }
    let mut o = [0u8; 32];
    for (i, b) in o.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(o)
}

pub fn validate(r: &Row) -> Result<(), &'static str> {
    if !is_token(&r.view) {
        return Err("view is not a token");
    }
    if let Some(v) = &r.variation {
        if clean_variation(v).as_deref() != Some(v.as_str()) {
            return Err("variation has control characters, padding or is too long");
        }
    }
    if !(MIN_SIDE..=MAX_SIDE).contains(&r.w) || !(MIN_SIDE..=MAX_SIDE).contains(&r.h) || r.w % 4 != 0 || r.h % 4 != 0 {
        return Err("picture size out of range");
    }
    if r.crop[2] == 0 || r.crop[3] == 0 || r.crop.iter().any(|&v| v > 16384) {
        return Err("crop out of range");
    }
    if r.offset < PACK_MAGIC.len() as u64 || r.len < 8 || r.len > MAX_BLOB {
        return Err("blob position out of range");
    }
    if let Qc::Suspect(t) = &r.qc {
        if !is_token(t) {
            return Err("qc reason is not a token");
        }
    }
    Ok(())
}

pub fn parse_line(line: &str) -> Result<Row, &'static str> {
    let f: Vec<&str> = line.split('\t').collect();
    if f.len() != FIELDS {
        return Err("wrong number of fields");
    }
    let num = |s: &str| s.parse::<u32>().map_err(|_| "not a number");
    let crop: Vec<u32> = f[5].split(',').map(|s| s.parse::<u32>()).collect::<Result<_, _>>().map_err(|_| "bad crop")?;
    let crop: [u32; 4] = crop.try_into().map_err(|_| "crop is not x,y,w,h")?;
    let qc = match f[9] {
        "ok" => Qc::Ok,
        q => Qc::Suspect(q.strip_prefix("suspect:").ok_or("bad qc")?.to_string()),
    };
    let r = Row {
        item: hex_n(f[0], 8).ok_or("item is not 8 lower-case hex digits")? as u32,
        pack: hex_n(f[1], 8).ok_or("pack is not 8 lower-case hex digits")? as u32,
        body: hex_n(f[2], 16).ok_or("body is not 16 lower-case hex digits")?,
        view: f[3].to_string(),
        variation: if f[4] == "-" { None } else { Some(f[4].to_string()) },
        crop,
        w: num(f[6])?,
        h: num(f[7])?,
        fmt: num(f[8])?,
        qc,
        sha256: from_hex32(f[10]).ok_or("sha256 is not 64 lower-case hex digits")?,
        offset: f[11].parse::<u64>().map_err(|_| "offset is not a number")?,
        len: num(f[12])?,
        captured: f[13].parse::<u64>().map_err(|_| "captured is not a number")?,
    };
    validate(&r)?;
    Ok(r)
}

/// One index line, without the trailing `\n`.
pub fn write_line(r: &Row) -> String {
    format!(
        "{:08x}\t{:08x}\t{:016x}\t{}\t{}\t{},{},{},{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
        r.item,
        r.pack,
        r.body,
        r.view,
        r.variation.as_deref().unwrap_or("-"),
        r.crop[0],
        r.crop[1],
        r.crop[2],
        r.crop[3],
        r.w,
        r.h,
        r.fmt,
        match &r.qc {
            Qc::Ok => "ok".to_string(),
            Qc::Suspect(t) => format!("suspect:{t}"),
        },
        to_hex(&r.sha256),
        r.offset,
        r.len,
        r.captured
    )
}

/// What reading the index found besides its rows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Loaded {
    /// Lines that did not parse or point past the end of the pack (a torn tail, a hand edit): skipped, never fatal.
    pub bad: usize,
    /// Lines replaced by a later line for the same key.
    pub replaced: usize,
}

/// Parses the append-only index: the last valid line per key wins; rows whose blob would end past `pack_len` are
/// dropped. Never fails as a whole; at most `MAX_ROWS` keys.
pub fn parse_index(text: &str, pack_len: u64) -> (HashMap<Key, Row>, Loaded) {
    let mut rows = HashMap::new();
    let mut l = Loaded::default();
    for line in text.split('\n') {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.len() > MAX_LINE || line.contains('\r') {
            l.bad += 1;
            continue;
        }
        match parse_line(line) {
            Ok(r) if r.offset + r.len as u64 <= pack_len => {
                if rows.len() >= MAX_ROWS && !rows.contains_key(&r.key()) {
                    l.bad += 1;
                    continue;
                }
                if rows.insert(r.key(), r).is_some() {
                    l.replaced += 1;
                }
            }
            _ => l.bad += 1,
        }
    }
    (rows, l)
}

/// The index rewritten without replaced or bad lines, sorted by key (reproducible). The pack is not touched.
pub fn compact(rows: &HashMap<Key, Row>) -> String {
    let mut v: Vec<&Row> = rows.values().collect();
    v.sort_by_key(|r| r.key());
    let mut s = String::from(HEADER);
    for r in v {
        s.push_str(&write_line(r));
        s.push('\n');
    }
    s
}

// ------------------------------------------------------------------------------------------------------ writer

/// The writer side (the DLL's capture worker; one per folder). Appends blobs (deduplicated by sha256) and index lines.
pub struct Store {
    dir: PathBuf,
    pack_len: u64,
    by_hash: HashMap<[u8; 32], (u64, u32)>,
}

/// A capture to store; `offset`, `len` and `sha256` are filled in by `Store::put`.
pub struct NewCapture {
    pub item: u32,
    pub pack: u32,
    pub body: u64,
    pub view: String,
    pub variation: Option<String>,
    pub crop: [u32; 4],
    pub fmt: u32,
    pub qc: Qc,
    pub captured: u64,
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

impl Store {
    /// Opens (creating) the folder and the pack. When the index had replaced or bad lines it is compacted (rewritten
    /// through a temporary file and a rename). Returns the store and the rows for the reader.
    pub fn open(dir: &Path) -> Result<(Store, HashMap<Key, Row>, Loaded), String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let pack = dir.join(PACK);
        let mut f = std::fs::OpenOptions::new().read(true).append(true).create(true).open(&pack).map_err(|e| format!("{}: {e}", pack.display()))?;
        let mut pack_len = f.metadata().map_err(|e| e.to_string())?.len();
        if pack_len == 0 {
            f.write_all(PACK_MAGIC).and_then(|_| f.sync_data()).map_err(|e| e.to_string())?;
            pack_len = PACK_MAGIC.len() as u64;
        } else {
            let mut m = [0u8; 8];
            f.seek(SeekFrom::Start(0)).and_then(|_| f.read_exact(&mut m)).map_err(|e| e.to_string())?;
            if &m != PACK_MAGIC {
                return Err(format!("{} is not a capture pack", pack.display()));
            }
        }
        let (rows, l) = read_index(dir, pack_len)?;
        if l.bad > 0 || l.replaced > 0 {
            let tmp = dir.join("index.tsv.tmp");
            std::fs::write(&tmp, compact(&rows)).and_then(|_| std::fs::rename(&tmp, dir.join(INDEX))).map_err(|e| e.to_string())?;
        }
        let by_hash = rows.values().map(|r| (r.sha256, (r.offset, r.len))).collect();
        Ok((Store { dir: dir.to_path_buf(), pack_len, by_hash }, rows, l))
    }

    pub fn pack_len(&self) -> u64 {
        self.pack_len
    }

    /// Encodes and stores one capture: the blob is appended and synced first (unless an identical one is stored), then
    /// the index line. Returns the row (already durable) and whether the blob was new.
    pub fn put(&mut self, c: NewCapture) -> Result<(Row, bool), String> {
        let blob = encode_blob(c.w, c.h, &c.rgba).ok_or("picture does not encode")?;
        let sha = sha256::sha256(&blob);
        let (offset, len, fresh) = match self.by_hash.get(&sha) {
            Some(&(o, l)) => (o, l, false),
            None => {
                let mut f = std::fs::OpenOptions::new().append(true).open(self.dir.join(PACK)).map_err(|e| e.to_string())?;
                f.write_all(&blob).and_then(|_| f.sync_data()).map_err(|e| e.to_string())?;
                let o = self.pack_len;
                self.pack_len += blob.len() as u64;
                self.by_hash.insert(sha, (o, blob.len() as u32));
                (o, blob.len() as u32, true)
            }
        };
        let row = Row { item: c.item, pack: c.pack, body: c.body, view: c.view, variation: c.variation, crop: c.crop, w: c.w, h: c.h, fmt: c.fmt, qc: c.qc, sha256: sha, offset, len, captured: c.captured };
        validate(&row)?;
        let idx = self.dir.join(INDEX);
        let new_file = !idx.exists();
        let mut f = std::fs::OpenOptions::new().append(true).create(true).open(&idx).map_err(|e| e.to_string())?;
        let mut line = if new_file { HEADER.to_string() } else { String::new() };
        line.push_str(&write_line(&row));
        line.push('\n');
        f.write_all(line.as_bytes()).and_then(|_| f.sync_data()).map_err(|e| e.to_string())?;
        Ok((row, fresh))
    }
}

/// File name of pack part `i` (0 = `cards.pack`).
pub fn part_name(i: usize) -> String {
    if i == 0 {
        PACK.to_string()
    } else {
        format!("cards.{i}.pack")
    }
}

/// The pack parts of a folder, in order, as (global base offset, size, path). Only consecutive non-empty parts count.
pub fn pack_parts(dir: &Path) -> Vec<(u64, u64, PathBuf)> {
    let mut v = Vec::new();
    let mut base = 0u64;
    for i in 0..MAX_PARTS {
        let p = dir.join(part_name(i));
        match std::fs::metadata(&p) {
            Ok(m) if m.is_file() && m.len() > 0 => {
                v.push((base, m.len(), p));
                base += m.len();
            }
            _ => break,
        }
    }
    v
}

/// Total size of the (possibly split) pack: the bound for index offsets.
pub fn pack_total_len(dir: &Path) -> u64 {
    pack_parts(dir).iter().map(|p| p.1).sum()
}

/// The open parts of one pack folder.
struct PackSet {
    parts: Vec<(u64, u64, PathBuf, Option<std::fs::File>)>,
}

impl PackSet {
    fn open(dir: &Path) -> PackSet {
        PackSet { parts: pack_parts(dir).into_iter().map(|(b, l, p)| { let f = std::fs::File::open(&p).ok(); (b, l, p, f) }).collect() }
    }

    /// `len` bytes at global offset `off`; None when not inside one part, or inside a part's magic.
    fn read(&self, off: u64, len: usize) -> Option<Vec<u8>> {
        let (base, plen, path, file) = self.parts.iter().rev().find(|p| p.0 <= off)?;
        let local = off - base;
        if local < PACK_MAGIC.len() as u64 || local.checked_add(len as u64)? > *plen {
            return None;
        }
        let mut b = vec![0u8; len];
        #[cfg(unix)]
        if let Some(f) = file {
            use std::os::unix::fs::FileExt;
            f.read_exact_at(&mut b, local).ok()?;
            return Some(b);
        }
        let _ = file;
        let mut f = std::fs::File::open(path).ok()?;
        f.seek(SeekFrom::Start(local)).ok()?;
        f.read_exact(&mut b).ok()?;
        Some(b)
    }
}

/// Splits the single `cards.pack` + `index.tsv` of `src` into parts of at most `max_part` bytes in `dst` (new folder,
/// must not hold packs). Blobs are copied in index order of first use, shared blobs stay shared, and the index is
/// rewritten (compacted) with global offsets. Returns (rows, parts).
pub fn split_dir(src: &Path, dst: &Path, max_part: u64) -> Result<(usize, usize), String> {
    let parts = pack_parts(src);
    let total: u64 = parts.iter().map(|p| p.1).sum();
    let (rows, _) = read_index(src, total)?;
    let set = PackSet::open(src);
    std::fs::create_dir_all(dst).map_err(|e| e.to_string())?;
    if dst.join(PACK).exists() {
        return Err(format!("{} already holds a pack", dst.display()));
    }
    let mut keys: Vec<Key> = rows.keys().copied().collect();
    keys.sort_by_key(|k| (rows[k].offset, *k));
    let mut out: Vec<Vec<u8>> = vec![PACK_MAGIC.to_vec()];
    let mut done: HashMap<(u64, u32), u64> = HashMap::new();
    let mut new_rows: HashMap<Key, Row> = HashMap::new();
    let mut sizes: Vec<u64> = Vec::new();
    let mut flushed = 0u64;
    let mut part_idx = 0usize;
    let flush = |idx: usize, buf: &[u8]| -> Result<(), String> { std::fs::write(dst.join(part_name(idx)), buf).map_err(|e| e.to_string()) };
    for k in keys {
        let mut r = rows[&k].clone();
        let b = set.read(r.offset, r.len as usize).ok_or_else(|| format!("row {:08x} reads past the pack", r.item))?;
        if sha256::sha256(&b) != r.sha256 {
            return Err(format!("row {:08x}: blob sha mismatch", r.item));
        }
        let g = match done.get(&(r.offset, r.len)) {
            Some(g) => *g,
            None => {
                if PACK_MAGIC.len() as u64 + b.len() as u64 > max_part {
                    return Err(format!("part size {max_part} is below one blob"));
                }
                if out[0].len() as u64 + b.len() as u64 > max_part {
                    flush(part_idx, &out[0])?;
                    flushed += out[0].len() as u64;
                    sizes.push(out[0].len() as u64);
                    part_idx += 1;
                    out[0] = PACK_MAGIC.to_vec();
                }
                let g = flushed + out[0].len() as u64;
                out[0].extend_from_slice(&b);
                done.insert((r.offset, r.len), g);
                g
            }
        };
        r.offset = g;
        new_rows.insert(k, r);
    }
    flush(part_idx, &out[0])?;
    sizes.push(out[0].len() as u64);
    std::fs::write(dst.join(INDEX), compact(&new_rows)).map_err(|e| e.to_string())?;
    Ok((new_rows.len(), sizes.len()))
}

fn read_index(dir: &Path, pack_len: u64) -> Result<(HashMap<Key, Row>, Loaded), String> {
    let p = dir.join(INDEX);
    let text = match std::fs::metadata(&p) {
        Ok(m) if m.len() > MAX_INDEX_BYTES => return Err(format!("{} is over {MAX_INDEX_BYTES} bytes", p.display())),
        Ok(_) => std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?,
        Err(_) => Vec::new(),
    };
    Ok(parse_index(&String::from_utf8_lossy(&text), pack_len))
}

// ------------------------------------------------------------------------------------------------------ reader

#[derive(Default)]
struct Lru {
    /// Decoded pixels, the stamp of the key's newest entry in `order`, and the monotonic `CardImg::id`.
    map: HashMap<Key, (Arc<[u8]>, u64, u64)>,
    /// Use order, oldest first. A touch pushes a new (key, stamp) and leaves the old entry to go stale (a stale entry
    /// is one whose stamp is not the map's); eviction skips those and `touch` sweeps them when they pile up.
    order: VecDeque<(Key, u64)>,
    stamp: u64,
    bad: HashSet<Key>,
    /// Sum of the pixel bytes in `map`.
    bytes: usize,
}

impl Lru {
    fn remove(&mut self, k: &Key) {
        if let Some(e) = self.map.remove(k) {
            self.bytes -= e.0.len();
        }
    }

    /// Evicts the least recently used pictures until the count and byte bounds hold (the newest always stays).
    fn evict(&mut self) {
        while self.map.len() > LRU || (self.bytes > LRU_BYTES && self.map.len() > 1) {
            match self.order.pop_front() {
                // a stale entry (touched since) is not the key's use
                Some((old, st)) => {
                    if self.map.get(&old).is_some_and(|e| e.1 == st) {
                        self.remove(&old);
                    }
                }
                None => break,
            }
        }
    }

    /// Marks `k` (in `map`) as the most recently used: O(1) amortised.
    fn touch(&mut self, k: Key) {
        self.stamp += 1;
        let st = self.stamp;
        if let Some(e) = self.map.get_mut(&k) {
            e.1 = st;
        }
        self.order.push_back((k, st));
        if self.order.len() > LRU * 4 {
            let map = &self.map;
            self.order.retain(|(key, s)| map.get(key).is_some_and(|e| e.1 == *s));
        }
    }
}

/// The capture folder as the browser sees it: the index rows and a few decoded pictures.
fn load_sibling_cutout(dir: &Path) -> (Option<PathBuf>, HashMap<Key, Row>) {
    let Some(cdir) = dir.parent().map(|p| p.join(CUTOUT_DIR)) else {
        return (None, HashMap::new());
    };
    if cdir == dir || !cdir.is_dir() {
        return (None, HashMap::new());
    }
    let pack_len = pack_total_len(&cdir);
    if pack_len == 0 {
        return (None, HashMap::new());
    }
    match read_index(&cdir, pack_len) {
        Ok((rows, _)) if !rows.is_empty() => (Some(cdir), rows),
        _ => (None, HashMap::new()),
    }
}

/// What the decoded-picture cache says about a key.
enum Hit {
    Bad,
    Px(Arc<[u8]>, u64),
    Miss,
}

pub struct CaptureCache {
    dir: PathBuf,
    cutout_dir: Option<PathBuf>,
    packs: PackSet,
    cutout_packs: Option<PackSet>,
    rows: RwLock<HashMap<Key, Row>>,
    cutout_rows: RwLock<HashMap<Key, Row>>,
    lru: Mutex<Lru>,
}

impl CaptureCache {
    pub fn new(dir: &Path, rows: HashMap<Key, Row>) -> CaptureCache {
        let (cutout_dir, cutout_rows) = load_sibling_cutout(dir);
        let packs = PackSet::open(dir);
        let cutout_packs = cutout_dir.as_ref().map(|d| PackSet::open(d));
        CaptureCache {
            dir: dir.to_path_buf(),
            cutout_dir,
            packs,
            cutout_packs,
            rows: RwLock::new(rows),
            cutout_rows: RwLock::new(cutout_rows),
            lru: Mutex::new(Lru::default()),
        }
    }

    /// Reads the folder without writing anything (a missing folder is an empty cache).
    pub fn load_dir(dir: &Path) -> Result<(CaptureCache, Loaded), String> {
        let pack_len = pack_total_len(dir);
        let (rows, l) = read_index(dir, pack_len)?;
        Ok((CaptureCache::new(dir, rows), l))
    }

    pub fn cutout_len(&self) -> usize {
        self.cutout_rows.read().map_or(0, |r| r.len())
    }

    pub fn len(&self) -> usize {
        self.rows.read().map_or(0, |r| r.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0 && self.cutout_len() == 0
    }

    pub fn keys(&self) -> Vec<Key> {
        self.rows.read().map_or(Vec::new(), |r| r.keys().copied().collect())
    }

    pub fn row(&self, k: Key) -> Option<Row> {
        self.rows.read().ok()?.get(&k).cloned()
    }

    /// A new or replaced capture (its blob and line are durable): the next `picture_for` reads it.
    pub fn insert(&self, r: Row) {
        let k = r.key();
        if let Ok(mut rows) = self.rows.write() {
            if rows.len() < MAX_ROWS || rows.contains_key(&k) {
                rows.insert(k, r);
            }
        }
        // A freshly captured card supersedes any older cutout until `cards-cutout.py` runs again.
        if let Ok(mut crows) = self.cutout_rows.write() {
            crows.remove(&k);
        }
        if let Ok(mut l) = self.lru.lock() {
            l.remove(&k);
            l.bad.remove(&k);
        }
    }

    fn qc_shown(item: u32, qc: &Qc) -> bool {
        let bare = cac_core::bare::shows_nudity(item) || matches!(qc, Qc::Suspect(t) if t == "bare");
        if bare {
            cac_core::addon::is_loaded() && (*qc == Qc::Ok || matches!(qc, Qc::Suspect(t) if t == "bare"))
        } else {
            *qc == Qc::Ok
        }
    }

    /// Index-only check: true when `k` has a displayable capture in either the cutout or raw index (no disk I/O, no LRU).
    pub fn has_ok(&self, k: Key) -> bool {
        if self.cutout_dir.is_some()
            && self.cutout_rows.read().is_ok_and(|rows| rows.get(&k).is_some_and(|r| Self::qc_shown(k.0, &r.qc)))
        {
            return true;
        }
        self.rows.read().is_ok_and(|rows| rows.get(&k).is_some_and(|r| Self::qc_shown(k.0, &r.qc)))
    }

    /// The capture of `k` as a card picture, when its check passed and its blob reads, hashes and decodes.
    /// Prefers the background-removed cutout when present in the sibling `villain-wear-captures-cutout` folder
    /// and at least as recent as the raw capture.
    pub fn picture_for(&self, k: Key) -> Option<Picture> {
        let raw_captured = self.rows.read().ok().and_then(|rows| rows.get(&k).filter(|r| Self::qc_shown(k.0, &r.qc)).map(|r| r.captured));
        if let Some(cdir) = &self.cutout_dir {
            let mut crow = None;
            if let Ok(rows) = self.cutout_rows.read() {
                if let Some(r) = rows.get(&k).filter(|r| Self::qc_shown(k.0, &r.qc) && raw_captured.is_none_or(|ts| r.captured >= ts)) {
                    if let Hit::Px(px, id) = self.lru_hit(k, false) {
                        return Some(Picture { head_framed: head_framed(&r.view, r.captured), img: CardImg { w: r.w, h: r.h, rgba: px, id }, kind: ImageKind::GarmentIcon, shared_from: None, verified: true, mesh_only: false, suspect: false, sock: None });
                    }
                    crow = Some(r.clone());
                }
            }
            if let Some(r) = crow {
                if let Some((px, id)) = self.pixels_from(cdir, &r, false) {
                    return Some(Picture { head_framed: head_framed(&r.view, r.captured), img: CardImg { w: r.w, h: r.h, rgba: px, id }, kind: ImageKind::GarmentIcon, shared_from: None, verified: true, mesh_only: false, suspect: false, sock: None });
                }
            }
        }
        let r = {
            let rows = self.rows.read().ok()?;
            let r = rows.get(&k)?;
            if !Self::qc_shown(k.0, &r.qc) {
                return None;
            }
            // a decoded picture is usually there already: no copy of the row then
            match self.lru_hit(k, true) {
                Hit::Bad => return None,
                Hit::Px(px, id) => return Some(Picture { head_framed: head_framed(&r.view, r.captured), img: CardImg { w: r.w, h: r.h, rgba: px, id }, kind: ImageKind::GarmentIcon, shared_from: None, verified: true, mesh_only: false, suspect: false, sock: None }),
                Hit::Miss => {}
            }
            r.clone()
        };
        let (px, id) = self.pixels_from(&self.dir, &r, true)?;
        Some(Picture { head_framed: head_framed(&r.view, r.captured), img: CardImg { w: r.w, h: r.h, rgba: px, id }, kind: ImageKind::GarmentIcon, shared_from: None, verified: true, mesh_only: false, suspect: false, sock: None })
    }

    /// The cached pixels of `k` (touched as most recently used), or that it is known bad, or neither.
    fn lru_hit(&self, k: Key, mark_bad: bool) -> Hit {
        let Ok(mut l) = self.lru.lock() else { return Hit::Miss };
        if mark_bad && l.bad.contains(&k) {
            return Hit::Bad;
        }
        match l.map.get(&k).map(|e| (e.0.clone(), e.2)) {
            Some((px, id)) => {
                l.touch(k);
                Hit::Px(px, id)
            }
            None => Hit::Miss,
        }
    }

    fn pixels_from(&self, dir: &Path, r: &Row, mark_bad: bool) -> Option<(Arc<[u8]>, u64)> {
        let k = r.key();
        match self.lru_hit(k, mark_bad) {
            Hit::Bad => return None,
            Hit::Px(px, id) => return Some((px, id)),
            Hit::Miss => {}
        }
        let decoded = (|| {
            let set = if self.cutout_dir.as_deref() == Some(dir) { self.cutout_packs.as_ref()? } else { &self.packs };
            let b = set.read(r.offset, r.len as usize)?;
            if sha256::sha256(&b) != r.sha256 {
                return None;
            }
            let (w, h, mut px) = decode_blob(&b)?;
            if &b[..4] == BLOB_MAGIC {
                soften_cutout(w, h, &mut px); // a WebP card has its glow baked in
            }
            ((w, h) == (r.w, r.h)).then_some(px)
        })();
        let mut l = self.lru.lock().ok()?;
        match decoded {
            Some(px) => {
                let px: Arc<[u8]> = Arc::from(px);
                let id = next_card_img_id();
                l.bytes += px.len();
                if let Some(e) = l.map.insert(k, (px.clone(), 0, id)) {
                    l.bytes -= e.0.len();
                }
                l.touch(k);
                l.evict();
                Some((px, id))
            }
            None => {
                if mark_bad {
                    l.bad.insert(k);
                }
                None
            }
        }
    }
}

/// Halo strength (0..1) of the dark glow around a cut-out character.
const GLOW: f32 = 0.55;

/// A cut-out card (BC1 keeps 1-bit alpha only) gets its soft edge back at decode time, in memory only: the
/// silhouette edge is feathered and a dark glow spreads a few pixels into the transparent background. A card with
/// no transparent texel (not a cut-out) is left as is.
pub fn soften_cutout(w: u32, h: u32, px: &mut [u8]) {
    let (w, h) = (w as usize, h as usize);
    if px.len() != w * h * 4 || !px.chunks_exact(4).any(|p| p[3] == 0) {
        return;
    }
    let mask: Vec<f32> = px.chunks_exact(4).map(|p| if p[3] > 0 { 1.0 } else { 0.0 }).collect();
    let edge = box_blur(&mask, w, h, 1);
    let glow = box_blur(&box_blur(&mask, w, h, 2), w, h, 2);
    for (i, p) in px.chunks_exact_mut(4).enumerate() {
        let halo = GLOW * glow[i];
        if mask[i] == 0.0 {
            p.copy_from_slice(&[0, 0, 0, (halo * 255.0).round() as u8]);
            continue;
        }
        let a = (0.3 + edge[i]).min(1.0);
        if a >= 1.0 {
            continue;
        }
        // the feathered texel over its own dark halo: colour at `a`, black beneath
        let out = a + halo * (1.0 - a);
        for c in &mut p[..3] {
            *c = (*c as f32 * a / out).round() as u8;
        }
        p[3] = (out * 255.0).round() as u8;
    }
}

/// Mean over the (2r+1)^2 window, edges clamped; separable. Each output sums its window taps in tap order (the same
/// float result as a per-texel clamped sum), done a whole row at a time so the adds vectorise.
fn box_blur(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let n = (2 * r + 1) as f32;
    let mut tmp = vec![0.0f32; src.len()];
    let mut ext = vec![0.0f32; w + 2 * r];
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        ext[..r].fill(row[0]);
        ext[r..r + w].copy_from_slice(row);
        ext[r + w..].fill(row[w - 1]);
        let acc = &mut tmp[y * w..(y + 1) * w];
        for k in 0..=2 * r {
            for (a, e) in acc.iter_mut().zip(&ext[k..k + w]) {
                *a += *e;
            }
        }
        for a in acc.iter_mut() {
            *a /= n;
        }
    }
    let mut out = vec![0.0f32; src.len()];
    for y in 0..h {
        let acc = &mut out[y * w..(y + 1) * w];
        for k in 0..=2 * r {
            let sy = (y + k).saturating_sub(r).min(h - 1);
            for (a, e) in acc.iter_mut().zip(&tmp[sy * w..(sy + 1) * w]) {
                *a += *e;
            }
        }
        for a in acc.iter_mut() {
            *a /= n;
        }
    }
    out
}

// ------------------------------------------------------------------------------------------------------ demand

/// What the browser showed recently, for the capture queue's order (testkit / tests only).
#[cfg(any(test, feature = "testkit"))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Demand {
    /// The shown variation of every card drawn in the last redraw, in drawing order.
    pub visible: Vec<u32>,
    /// The other variations of the open (strip) card and the items the owner hovered, newest first.
    pub strip: Vec<u32>,
}

#[cfg(any(test, feature = "testkit"))]
#[derive(Default)]
struct DemandState {
    /// (item, ms) per card drawn; the last redraw = notes within `BATCH_MS` of the newest.
    visible: VecDeque<(u32, u64)>,
    strip: VecDeque<u32>,
}

#[cfg(any(test, feature = "testkit"))]
const DEMAND_CAP: usize = 128;
#[cfg(any(test, feature = "testkit"))]
const BATCH_MS: u64 = 250;

#[cfg(any(test, feature = "testkit"))]
fn demand() -> &'static Mutex<DemandState> {
    static D: OnceLock<Mutex<DemandState>> = OnceLock::new();
    D.get_or_init(|| Mutex::new(DemandState::default()))
}

#[cfg(any(test, feature = "testkit"))]
fn ms() -> u64 {
    static T0: OnceLock<Instant> = OnceLock::new();
    T0.get_or_init(Instant::now).elapsed().as_millis() as u64
}

#[cfg(any(test, feature = "testkit"))]
fn note_strip_locked(d: &mut DemandState, item: u32) {
    d.strip.retain(|&x| x != item);
    d.strip.push_front(item);
    d.strip.truncate(DEMAND_CAP);
}

/// The owner hovered `item` (its capture goes ahead of the background fill).
#[cfg(any(test, feature = "testkit"))]
pub fn note_hovered(item: u32) {
    if let Ok(mut d) = demand().try_lock() {
        note_strip_locked(&mut d, item);
    }
}

#[cfg(any(test, feature = "testkit"))]
fn note_drawn(items: &[u32], shown: usize, strip: bool) {
    let Some(&it) = items.get(shown) else { return };
    let now = ms();
    let Ok(mut d) = demand().try_lock() else { return };
    // Throttle redundant 120 Hz notes for the same card when it was already noted within 150 ms.
    if !strip && d.visible.iter().rev().take(32).any(|&(x, t)| x == it && now.saturating_sub(t) < 150) {
        return;
    }
    d.visible.retain(|&(x, _)| x != it);
    d.visible.push_back((it, now));
    while d.visible.len() > DEMAND_CAP {
        d.visible.pop_front();
    }
    if strip {
        for (i, &it) in items.iter().enumerate().rev() {
            if i != shown {
                note_strip_locked(&mut d, it);
            }
        }
    }
}

/// The demand as of now: `visible` = the cards of the newest redraw (an idle screen keeps its last cards).
#[cfg(any(test, feature = "testkit"))]
pub fn demand_snapshot() -> Demand {
    let Ok(d) = demand().lock() else { return Demand::default() };
    let newest = d.visible.iter().map(|&(_, t)| t).max().unwrap_or(0);
    Demand { visible: d.visible.iter().filter(|&&(_, t)| t + BATCH_MS >= newest).map(|&(x, _)| x).collect(), strip: d.strip.iter().copied().collect() }
}

// ------------------------------------------------------------------------------------------------------ global

static GLOBAL: RwLock<Option<Arc<CaptureCache>>> = RwLock::new(None);
/// The model key of the body loaded now (0 = unknown: no capture is shown).
static BODY: AtomicU64 = AtomicU64::new(0);
/// The model key of the character whose Outfits cards are shown now (e.g. a Protagonist Swap character; 0 = fall back to `BODY`).
static OUTFIT_BODY: AtomicU64 = AtomicU64::new(0);

/// Makes `cache` the one the browser reads (None = none).
pub fn install(cache: Option<Arc<CaptureCache>>) {
    if let Ok(mut g) = GLOBAL.write() {
        *g = cache;
    }
}

pub fn installed() -> Option<Arc<CaptureCache>> {
    GLOBAL.read().ok()?.clone()
}

/// Identity of what `has_capture` / `picture` answer from: the installed cache (its address, 0 = none), the body, and the outfit body.
/// A change means cards hidden for having no capture must be decided again.
pub fn state_key() -> (usize, u64, u64) {
    (installed().map_or(0, |c| Arc::as_ptr(&c) as usize), body(), outfit_body())
}

/// The body whose captures the browser shows (the preview copy's model key; 0 = unknown).
pub fn set_body(model_key: u64) {
    BODY.store(model_key, Relaxed);
}

pub fn body() -> u64 {
    BODY.load(Relaxed)
}

/// The model key whose Outfit captures the browser shows (0 = fall back to `body()`).
pub fn set_outfit_body(model_key: u64) {
    OUTFIT_BODY.store(model_key, Relaxed);
}

pub fn outfit_body() -> u64 {
    let o = OUTFIT_BODY.load(Relaxed);
    if o != 0 { o } else { body() }
}

/// Capture body key for `item`: per-character synthetic outfit IDs key under `outfit_body()` so swapped characters
/// never collide with the lead's outfits; shared Fur suit presets (`mat_override::SUIT_PRESETS`) key under `body()`.
pub fn key_body(item: u32) -> u64 {
    if cac_core::outfits::is_outfit(item) && cac_core::mat_override::preset_of(item).is_none() {
        outfit_body()
    } else {
        body()
    }
}

/// The card picture for `item` on the loaded body, if a capture of it exists and passed (pack 0, the only pack the
/// wardrobe takeover equips from).
pub fn picture(item: u32) -> Option<Picture> {
    let b = key_body(item);
    if b == 0 {
        return None;
    }
    installed()?.picture_for((item, 0, b))
}

/// For the card drawer: notes the card as on screen (and, for the open card, its other variations as wanted) and
/// returns the capture of the shown variation, if there is one. Cheap when no cache is installed.
/// Whether any item of a card has a game capture on the loaded body; `None` before the captures are installed or the
/// body is known (nothing is decided then).
pub fn has_capture(items: &[u32]) -> Option<bool> {
    let c = installed()?;
    let b = items.first().map_or_else(body, |&i| key_body(i));
    if b == 0 {
        return None;
    }
    Some(items.iter().any(|&i| {
        let kb = key_body(i);
        kb != 0 && c.has_ok((i, 0, kb))
    }))
}

pub fn picture_in(items: &[u32], shown: usize, strip: bool) -> Option<Picture> {
    let c = installed()?;
    #[cfg(any(test, feature = "testkit"))]
    note_drawn(items, shown, strip);
    #[cfg(not(any(test, feature = "testkit")))]
    let _ = strip;
    let at = |i: u32| {
        let b = key_body(i);
        (b != 0).then(|| c.picture_for((i, 0, b))).flatten()
    };
    // 12-11 owner: capture takes one picture per card (its lead, items[0]); a sibling colour has none of its own,
    // so the card shows the lead's picture (the colour is on the swatch), then any picture on the card.
    let shown_item = *items.get(shown)?;
    let first_item = *items.first()?;
    if let Some(p) = at(shown_item) {
        return Some(p);
    }
    if first_item != shown_item {
        if let Some(p) = at(first_item) {
            return Some(p);
        }
    }
    items.iter().copied().filter(|&i| i != shown_item && i != first_item).find_map(at)
}

#[cfg(test)]
mod tests {
    #[test]
    fn soften_cutout_glows_only_cutouts() {
        let (w, h) = (8u32, 8u32);
        let mut opaque = vec![200u8; 8 * 8 * 4];
        let before = opaque.clone();
        soften_cutout(w, h, &mut opaque);
        assert_eq!(opaque, before);
        let mut px = vec![0u8; 8 * 8 * 4];
        for y in 2..6 {
            for x in 2..6 {
                px[(y * 8 + x) * 4..][..4].copy_from_slice(&[200, 100, 50, 255]);
            }
        }
        soften_cutout(w, h, &mut px);
        let at = |x: usize, y: usize| &px[(y * 8 + x) * 4..][..4];
        assert_eq!(at(3, 3), &[200, 100, 50, 255]);
        assert!(at(1, 3)[3] > 0 && at(1, 3)[..3] == [0, 0, 0]);
        assert!(at(2, 2)[3] > 0 && at(2, 2)[3] < 255);
    }

    use super::*;

    /// The per-texel clamped form `box_blur` replaced: the row-wise form must give the same bits.
    fn box_blur_ref(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
        let n = (2 * r + 1) as f32;
        let mut tmp = vec![0.0; src.len()];
        for y in 0..h {
            for x in 0..w {
                let s: f32 = (0..=2 * r).map(|k| src[y * w + (x + k).saturating_sub(r).min(w - 1)]).sum();
                tmp[y * w + x] = s / n;
            }
        }
        let mut out = vec![0.0; src.len()];
        for y in 0..h {
            for x in 0..w {
                let s: f32 = (0..=2 * r).map(|k| tmp[(y + k).saturating_sub(r).min(h - 1) * w + x]).sum();
                out[y * w + x] = s / n;
            }
        }
        out
    }

    #[test]
    fn box_blur_matches_the_per_texel_form_bit_for_bit() {
        let mut s = 7u32;
        for (w, h) in [(1usize, 1usize), (3, 2), (5, 9), (96, 120), (37, 11)] {
            let src: Vec<f32> = (0..w * h)
                .map(|_| {
                    s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                    (s >> 16) as f32 / 65535.0
                })
                .collect();
            for r in [1, 2] {
                let (a, b) = (box_blur(&src, w, h, r), box_blur_ref(&src, w, h, r));
                assert!(a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits()), "{w}x{h} r={r}");
            }
        }
    }

    #[test]
    fn lru_keeps_to_its_byte_bound() {
        let mut l = Lru::default();
        let px: Arc<[u8]> = Arc::from(vec![0u8; 4 << 20]);
        for i in 0..100u32 {
            let k: Key = (i, 0, 0);
            l.bytes += px.len();
            l.map.insert(k, (px.clone(), 0, u64::from(i) + 1));
            l.touch(k);
            l.evict();
            assert!(l.bytes <= LRU_BYTES);
        }
        assert_eq!(l.map.len(), LRU_BYTES / (4 << 20));
        assert_eq!(l.bytes, l.map.len() * (4 << 20));
    }


    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vw-capture-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// A photo-like test card: gradients, an edge, noise.
    fn card(seed: u32) -> Vec<u8> {
        let mut px = Vec::with_capacity((CARD_W * CARD_H * 4) as usize);
        let mut s = seed.wrapping_mul(2654435761).max(1);
        for y in 0..CARD_H {
            for x in 0..CARD_W {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                let n = (s % 9) as i32 - 4;
                let inside = (x as i32 - 48).pow(2) + (y as i32 - 60).pow(2) < 30 * 30;
                let base = if inside { [180 + (y / 4) as i32, 60 + (x / 3) as i32, 40] } else { [30 + (y / 6) as i32, 34, 40 + (x / 5) as i32] };
                px.extend_from_slice(&[(base[0] + n).clamp(0, 255) as u8, (base[1] + n).clamp(0, 255) as u8, (base[2] + n).clamp(0, 255) as u8, 255]);
            }
        }
        px
    }

    fn err(a: &[u8], b: &[u8]) -> (f64, u8) {
        let mut sum = 0u64;
        let mut max = 0u8;
        let mut n = 0u64;
        for (p, q) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
            for i in 0..3 {
                let d = p[i].abs_diff(q[i]);
                sum += d as u64;
                max = max.max(d);
                n += 1;
            }
        }
        (sum as f64 / n as f64, max)
    }

    #[test]
    fn bc1_solid_blocks_are_exact_within_565() {
        for c in [[0u8, 0, 0, 255], [255, 255, 255, 255], [200, 13, 77, 255], [8, 4, 8, 255]] {
            let px: Vec<u8> = (0..16).flat_map(|_| c).collect();
            let back = bc1_decode(4, 4, &bc1_encode(4, 4, &px).unwrap()).unwrap();
            for p in back.chunks_exact(4) {
                assert!(p[0].abs_diff(c[0]) <= 4 && p[1].abs_diff(c[1]) <= 2 && p[2].abs_diff(c[2]) <= 4 && p[3] == 255, "{c:?} -> {p:?}");
            }
        }
    }

    #[test]
    fn bc1_two_colour_block_and_alpha() {
        let (a, b) = ([255u8, 0, 0, 255], [0u8, 0, 255, 255]);
        let px: Vec<u8> = (0..16).flat_map(|i| if i % 3 == 0 { a } else { b }).collect();
        let back = bc1_decode(4, 4, &bc1_encode(4, 4, &px).unwrap()).unwrap();
        assert_eq!(back, px, "end point colours are exact in 565");
        // 1-bit alpha: transparent pixels come back transparent, opaque ones opaque
        let px: Vec<u8> = (0..16).flat_map(|i| if i < 5 { [0, 0, 0, 0] } else { [120, 130, 140, 255] }).collect();
        let back = bc1_decode(4, 4, &bc1_encode(4, 4, &px).unwrap()).unwrap();
        for (p, q) in px.chunks_exact(4).zip(back.chunks_exact(4)) {
            assert_eq!(p[3], q[3]);
            if p[3] == 255 {
                assert!(dist2([p[0], p[1], p[2], 255], [q[0], q[1], q[2], 255]) <= 48);
            }
        }
        let clear = vec![0u8; 64];
        assert!(bc1_decode(4, 4, &bc1_encode(4, 4, &clear).unwrap()).unwrap().chunks_exact(4).all(|p| p[3] == 0));
    }

    #[test]
    fn bc1_photo_round_trip_error_bound_and_size() {
        let px = card(1);
        let back = bc1_decode(CARD_W, CARD_H, &bc1_encode(CARD_W, CARD_H, &px).unwrap()).unwrap();
        let (mean, max) = err(&px, &back);
        assert!(mean <= 4.0, "mean error {mean}");
        assert!(max <= 40, "max error {max}");
        let blob = encode_blob(CARD_W, CARD_H, &px).unwrap();
        assert!(blob.len() <= 6 * 1024, "blob {} bytes", blob.len());
        let (w, h, d) = decode_blob(&blob).unwrap();
        assert_eq!((w, h), (CARD_W, CARD_H));
        assert_eq!(d, back);
        eprintln!("bc1+deflate photo-like 96x120: {} bytes (raw BC1 {}), mean err {mean:.2}, max {max}", blob.len(), CARD_W * CARD_H / 2);
    }

    /// A cut-out capture (tools/cards-cutout.py: background texels BC1-transparent) decodes with alpha 0 there and is
    /// drawn over the card's own background: the plate shows through, the figure covers it.
    #[test]
    fn cutout_capture_draws_over_the_card_background() {
        use crate::canvas::{Canvas, Color, Rect};
        let mut px = card(3);
        for y in 0..CARD_H {
            for x in 0..CARD_W {
                if (x as i32 - 48).pow(2) + (y as i32 - 60).pow(2) >= 30 * 30 {
                    px[((y * CARD_W + x) * 4 + 3) as usize] = 0;
                }
            }
        }
        let (w, h, d) = decode_blob(&encode_blob(CARD_W, CARD_H, &px).unwrap()).unwrap();
        let a = |x: u32, y: u32| d[((y * w + x) * 4 + 3) as usize];
        assert_eq!((a(0, 0), a(w - 1, h - 1), a(48, 60)), (0, 0, 255));
        let panel = Color::rgb(0x3A3050);
        let mut cv = Canvas::new(w, h);
        cv.clear(panel);
        cv.blit(&d, w, h, Rect::new(0.0, 0.0, w as f32, h as f32), Color::rgb(0xFFFFFF));
        let at = |x: u32, y: u32| [cv.px[((y * w + x) * 4) as usize], cv.px[((y * w + x) * 4 + 1) as usize], cv.px[((y * w + x) * 4 + 2) as usize]];
        assert_eq!(at(2, 2), [0x3A, 0x30, 0x50], "transparent texels leave the card background");
        assert_eq!(at(w - 3, h - 3), [0x3A, 0x30, 0x50]);
        let c = at(48, 60);
        assert!(c[0] > 150 && c[2] < 80, "the figure covers the background: {c:?}");
    }

    #[test]
    fn blob_refuses_bad_input() {
        let blob = encode_blob(CARD_W, CARD_H, &card(2)).unwrap();
        assert!(decode_blob(&blob[..blob.len() - 3]).is_none());
        let mut b = blob.clone();
        b[0] = b'X';
        assert!(decode_blob(&b).is_none());
        let mut b = blob.clone();
        b[4] = 99; // width 99: not a multiple of 4
        assert!(decode_blob(&b).is_none());
        assert!(encode_blob(8, 8, &[0; 256]).is_none(), "below the minimum side");
        assert!(bc1_encode(6, 4, &[0; 96]).is_none());
    }

    fn row(item: u32) -> Row {
        Row {
            item,
            pack: 0,
            body: 0xfbf1_dae4_1545_b75d,
            view: "upper".into(),
            variation: Some("Black Leather".into()),
            crop: [512, 100, 996, 1245],
            w: CARD_W,
            h: CARD_H,
            fmt: 28,
            qc: Qc::Ok,
            sha256: [7; 32],
            offset: 8,
            len: 4000,
            captured: 1_800_000_000,
        }
    }

    #[test]
    fn line_round_trip() {
        let r = row(0x00ab_cdef);
        assert_eq!(parse_line(&write_line(&r)).unwrap(), r);
        let mut s = r.clone();
        s.qc = Qc::Suspect("not_visible".into());
        s.variation = None;
        assert_eq!(parse_line(&write_line(&s)).unwrap(), s);
    }

    #[test]
    fn bad_lines_are_refused() {
        let good = write_line(&row(5));
        let bad = |from: &str, to: &str| parse_line(&good.replacen(from, to, 1)).is_err();
        assert!(bad("00000005", "0000005"));
        assert!(bad("00000005", "0000000G"));
        assert!(bad("fbf1dae41545b75d", "FBF1DAE41545B75D"));
        assert!(bad("\tupper\t", "\t../x\t"));
        assert!(bad("\t512,100,996,1245\t", "\t512,100,996\t"));
        assert!(bad("\t512,100,996,1245\t", "\t512,100,0,1245\t"));
        assert!(bad("\t96\t", "\t98\t"));
        assert!(bad("\tok\t", "\tsuspect:Bad Reason\t"));
        assert!(bad("\tok\t", "\tmaybe\t"));
        assert!(bad("\tBlack Leather\t", "\t Black\t"));
        assert!(bad("\t8\t4000\t", "\t0\t4000\t"), "offset inside the pack magic");
        assert!(bad("\t8\t4000\t", "\t8\t70000\t"), "blob over 64 KiB");
        assert!(parse_line(&format!("{good}\textra")).is_err());
    }

    #[test]
    fn index_last_wins_torn_tail_and_pack_bound() {
        let a = row(1);
        let mut a2 = row(1);
        a2.captured += 10;
        let b = row(2);
        let mut past = row(3);
        past.offset = 9_000;
        let text = format!("{HEADER}{}\n{}\n{}\n{}\n{}", write_line(&a), write_line(&b), write_line(&a2), write_line(&past), &write_line(&b)[..20]);
        let (rows, l) = parse_index(&text, 8_000);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[&a.key()].captured, a2.captured);
        assert_eq!(l, Loaded { bad: 2, replaced: 1 }, "torn tail and a row past the pack end");
        let c = compact(&rows);
        assert_eq!(parse_index(&c, 8_000), (rows, Loaded::default()));
    }

    #[test]
    fn variation_cleaning() {
        assert_eq!(clean_variation("  Red\tStripes "), Some("Red Stripes".into()));
        assert_eq!(clean_variation(""), None);
        assert_eq!(clean_variation("-"), None);
        let c = clean_variation(&"é".repeat(60)).unwrap();
        assert!(c.len() <= MAX_VARIATION && c.chars().all(|ch| ch == 'é'));
    }

    fn cap(item: u32, px: Vec<u8>, qc: Qc) -> NewCapture {
        NewCapture { item, pack: 0, body: 0xfbf1_dae4_1545_b75d, view: "upper".into(), variation: None, crop: [1, 2, 960, 1200], fmt: 28, qc, captured: 1_800_000_000, w: CARD_W, h: CARD_H, rgba: px }
    }

    #[test]
    fn store_dedups_survives_torn_tail_and_reader_serves_ok_rows() {
        let dir = tmpdir("store");
        let (mut st, rows, _) = Store::open(&dir).unwrap();
        assert!(rows.is_empty());
        let (r1, fresh1) = st.put(cap(0x10, card(5), Qc::Ok)).unwrap();
        let (r2, fresh2) = st.put(cap(0x11, card(5), Qc::Ok)).unwrap();
        assert!(fresh1 && !fresh2, "identical picture stored once");
        assert_eq!((r1.offset, r1.len), (r2.offset, r2.len));
        let (r3, _) = st.put(cap(0x12, card(6), Qc::Suspect("not_visible".into()))).unwrap();
        let pack_after = st.pack_len();
        assert_eq!(std::fs::metadata(dir.join(PACK)).unwrap().len(), pack_after);
        // a crash: half a blob appended to the pack and a torn index line
        std::fs::OpenOptions::new().append(true).open(dir.join(PACK)).unwrap().write_all(b"VWC1garbage").unwrap();
        std::fs::OpenOptions::new().append(true).open(dir.join(INDEX)).unwrap().write_all(&write_line(&r3).as_bytes()[..30]).unwrap();
        let (c, l) = CaptureCache::load_dir(&dir).unwrap();
        assert_eq!((c.len(), l.bad), (3, 1));
        let p = c.picture_for(r1.key()).unwrap();
        assert!(p.verified && p.kind == ImageKind::GarmentIcon && !p.suspect && p.shared_from.is_none());
        assert_eq!((p.img.w, p.img.h), (CARD_W, CARD_H));
        assert!(err(&card(5), &p.img.rgba).0 <= 4.0);
        assert!(c.picture_for(r3.key()).is_none(), "a suspect capture is never shown");
        // reopening for writing compacts the index and appends after the garbage
        drop(st);
        let (mut st, rows, l) = Store::open(&dir).unwrap();
        assert_eq!((rows.len(), l.bad), (3, 1));
        assert_eq!(std::fs::read_to_string(dir.join(INDEX)).unwrap().lines().count(), 2 + 3, "compacted: header and one line per key");
        let (r4, fresh) = st.put(cap(0x13, card(7), Qc::Ok)).unwrap();
        assert!(fresh && r4.offset > pack_after);
        let (c, l) = CaptureCache::load_dir(&dir).unwrap();
        assert_eq!((c.len(), l.bad), (4, 0));
        assert!(c.picture_for(r4.key()).is_some());
        // a blob whose bytes changed on disk fails its hash and falls back to the atlas
        let mut bytes = std::fs::read(dir.join(PACK)).unwrap();
        bytes[r4.offset as usize + 20] ^= 0xff;
        std::fs::write(dir.join(PACK), bytes).unwrap();
        let (c, _) = CaptureCache::load_dir(&dir).unwrap();
        assert!(c.picture_for(r4.key()).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn split_packs_read_back_and_single_pack_still_reads() {
        let src = tmpdir("split-src");
        let dst = tmpdir("split-dst");
        let (mut st, _, _) = Store::open(&src).unwrap();
        let mut keys = Vec::new();
        for i in 0..12u32 {
            // 0x20 and 0x2b share a picture (dedup across parts must keep one copy)
            let seed = if i == 11 { 0 } else { i + 100 };
            let (r, _) = st.put(cap(0x20 + i, card(seed), Qc::Ok)).unwrap();
            keys.push((r.key(), seed));
        }
        let (c, _) = CaptureCache::load_dir(&src).unwrap();
        assert_eq!(keys.iter().filter(|(k, _)| c.picture_for(*k).is_some()).count(), 12, "single pack reads");
        let one = std::fs::metadata(src.join(PACK)).unwrap().len();
        let max = 8 + 3 * (one / 14).max(1);
        let (rows, parts) = split_dir(&src, &dst, max).unwrap();
        assert_eq!(rows, 12);
        assert!(parts >= 2, "tiny limit gives several parts, got {parts}");
        for i in 0..parts {
            let len = std::fs::metadata(dst.join(part_name(i))).unwrap().len();
            assert!(len <= max, "part {i} is {len}");
            assert_eq!(&std::fs::read(dst.join(part_name(i))).unwrap()[..8], PACK_MAGIC);
        }
        assert!(!dst.join(part_name(parts)).exists());
        let (c, l) = CaptureCache::load_dir(&dst).unwrap();
        assert_eq!((c.len(), l.bad), (12, 0));
        for (k, seed) in &keys {
            let p = c.picture_for(*k).expect("row reads back from its part");
            assert!(err(&card(*seed), &p.img.rgba).0 <= 4.0);
        }
        // a part cut short drops the rows that end past it; a flipped byte fails the hash
        let last = dst.join(part_name(parts - 1));
        let mut b = std::fs::read(&last).unwrap();
        b[20] ^= 0xff;
        std::fs::write(&last, &b).unwrap();
        let (c, _) = CaptureCache::load_dir(&dst).unwrap();
        assert!(keys.iter().filter(|(k, _)| c.picture_for(*k).is_some()).count() < 12);
        // global offsets never reach into a part's magic or past its end
        let set = PackSet::open(&dst);
        assert!(set.read(0, 8).is_none());
        let total = pack_total_len(&dst);
        assert!(set.read(total - 2, 8).is_none());
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
    }

    #[test]
    fn global_lookup_needs_a_body_and_records_demand() {
        let dir = tmpdir("global");
        let (mut st, _, _) = Store::open(&dir).unwrap();
        let (r, _) = st.put(cap(0x42, card(9), Qc::Ok)).unwrap();
        let (c, _) = CaptureCache::load_dir(&dir).unwrap();
        install(Some(Arc::new(c)));
        set_body(0);
        assert!(picture_in(&[0x41, 0x42, 0x43], 1, false).is_none());
        set_body(r.body);
        assert!(picture_in(&[0x41, 0x42, 0x43], 1, true).is_some());
        assert!(picture(0x42).is_some());
        set_body(0x1234);
        assert!(picture(0x42).is_none(), "another body: its own captures only");
        let d = demand_snapshot();
        assert!(d.visible.contains(&0x42));
        assert_eq!(&d.strip[..2], &[0x41, 0x43], "the open card's other variations, in card order");
        note_hovered(0x77);
        assert_eq!(demand_snapshot().strip[0], 0x77);
        install(None);
        set_body(0);
        set_outfit_body(0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn outfit_body_keying_isolates_swapped_outfits_and_falls_back_to_body() {
        let dir = tmpdir("outfit-body");
        let (mut st, _, _) = Store::open(&dir).unwrap();
        let outfit0 = cac_core::outfits::look_id(0).unwrap();
        let lucia = 0x6b13_b6b4_3f95_9856u64;
        let mandy = 0x1111_2222_3333_4444u64;
        let mut c_shirt = cap(0x42, card(1), Qc::Ok);
        c_shirt.body = lucia;
        st.put(c_shirt).unwrap();
        let mut c_lucia_outfit = cap(outfit0, card(2), Qc::Ok);
        c_lucia_outfit.body = lucia;
        st.put(c_lucia_outfit).unwrap();
        let mut c_mandy_outfit = cap(outfit0, card(3), Qc::Ok);
        c_mandy_outfit.body = mandy;
        st.put(c_mandy_outfit).unwrap();
        let (c, _) = CaptureCache::load_dir(&dir).unwrap();
        install(Some(Arc::new(c)));
        set_body(lucia);
        set_outfit_body(0);
        assert_eq!(outfit_body(), lucia);
        assert_eq!(key_body(0x42), lucia);
        assert_eq!(key_body(outfit0), lucia);
        let sk0 = state_key();
        assert_eq!(has_capture(&[outfit0]), Some(true));
        let p_lucia = picture(outfit0).unwrap();

        set_outfit_body(mandy);
        assert_eq!(outfit_body(), mandy);
        assert_eq!(key_body(0x42), lucia, "regular items keep BODY");
        assert_eq!(key_body(outfit0), mandy, "outfit items use OUTFIT_BODY");
        assert_ne!(state_key(), sk0, "state_key reflects OUTFIT_BODY");
        assert!(picture(0x42).is_some(), "regular item still resolves under Lucia");
        let p_mandy = picture_in(&[outfit0], 0, false).unwrap();
        assert_ne!(p_lucia.img.rgba, p_mandy.img.rgba, "Mandy outfit 0 does not collide with Lucia outfit 0");

        set_outfit_body(0x9999);
        assert_eq!(has_capture(&[outfit0]), Some(false));
        assert!(picture(outfit0).is_none());

        install(None);
        set_body(0);
        set_outfit_body(0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
