//! Any 4-chunk texture of a `.ttpf` pool (RDS5 / ETPF 634): read its record and tiled bytes out of the game's pool
//! file (read-only), and write a standalone one-entry pool of the same record layout under a new key. The eye-only
//! twin of this is `iris_bc7::{load_eye, build_pool}`; the Windows fur-mask and add-on texture paths need every size
//! and format the title streams (BC1 masks of 512 and 1024, BC7 maps), so the record words and the chunk page
//! counts travel with the data.
//!
//! Villain Wear — Copyright (c) 2026 Villain (Villain-GH), GPL-3.0-or-later.

use crate::iris_bc7::{PAGE, zlib_fixed, zlib_inflate};

/// Chunks per texture in the title's pools (one per streaming level, smallest first).
pub const CHUNKS: usize = 4;
/// Largest texture read: 8 MiB of tiled bytes.
const MAX_PAGES: usize = 2048;

/// One texture of a pool file: its ETPF record words `[a, b, meta, d]` (`meta` is the record's third word without the
/// base page: the title keeps the format/size class there), the page count of each chunk, and the tiled bytes of all
/// chunks in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TexRec {
    pub words: [u32; 4],
    pub meta: u32,
    pub chunk_pages: [usize; CHUNKS],
    pub data: Vec<u8>,
}

struct Row {
    off: u64,
    start: u64,
    codec: u32,
    pad: u32,
}

fn row_of(u: u64) -> Row {
    Row { off: (u & 0x03ff_ffff) * 256, start: ((u >> 30) & 0x003f_ffff) * 4096, codec: ((u >> 26) & 15) as u32, pad: (u >> 52) as u32 }
}

fn le_u32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn le_u64(b: &[u8]) -> u64 {
    u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

/// Reads texture `key` out of a pool file through `rd(offset, buf) -> ok`.
pub fn load_tex<F: FnMut(u64, &mut [u8]) -> bool>(mut rd: F, key: u64) -> Result<TexRec, String> {
    let mut h = [0u8; 16];
    if !rd(0, &mut h) || &h[..4] != b"RDS5" {
        return Err("not a pool file".into());
    }
    let n = le_u32(&h[4..8]);
    if (h[15] != 22) || !(3..=1_000_002).contains(&n) {
        return Err("pool header".into());
    }
    let mut tab = vec![0u8; n as usize * 8];
    if !rd(16, &mut tab) {
        return Err("pool table".into());
    }
    let ix = (16 + (n as u64) * 8 + 255) / 256 * 256;
    let mut eh = [0u8; 16];
    if !rd(ix, &mut eh) || &eh[..4] != b"ETPF" || le_u32(&eh[4..8]) != 634 {
        return Err("pool index".into());
    }
    let count = le_u32(&eh[8..12]);
    if count == 0 || count > 250_000 {
        return Err("pool index count".into());
    }
    let mut keys = vec![0u8; count as usize * 8];
    if !rd(ix + 16 + (count as u64) * 16, &mut keys) {
        return Err("pool keys".into());
    }
    let Some(i) = (0..count as usize).find(|&i| le_u64(&keys[i * 8..i * 8 + 8]) == key) else {
        return Err("key not in this pool".into());
    };
    let mut d = [0u8; 16];
    if !rd(ix + 16 + (i as u64) * 16, &mut d) {
        return Err("pool record".into());
    }
    let words = [le_u32(&d[0..4]), le_u32(&d[4..8]), le_u32(&d[8..12]), le_u32(&d[12..16])];
    let base = ((words[2] & 0x001f_ffff) as u64) * 4096;
    let (mut lo, mut hi) = (0usize, n as usize);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if row_of(le_u64(&tab[mid * 8..mid * 8 + 8])).start < base {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    if lo + CHUNKS >= n as usize {
        return Err("chunk rows".into());
    }
    let row = |k: usize| row_of(le_u64(&tab[(lo + k) * 8..(lo + k) * 8 + 8]));
    if row(0).start != base {
        return Err("chunk rows do not start at the record".into());
    }
    let mut chunk_pages = [0usize; CHUNKS];
    let mut data = Vec::new();
    for k in 0..CHUNKS {
        let (r, nx) = (row(k), row(k + 1));
        let want = nx.start.checked_sub(r.start).filter(|w| *w > 0 && w % PAGE as u64 == 0).ok_or("chunk layout")? as usize;
        chunk_pages[k] = want / PAGE;
        if data.len() + want > MAX_PAGES * PAGE || nx.off <= r.off + r.pad as u64 || nx.off - r.off > (1 << 22) {
            return Err("chunk layout".into());
        }
        let mut part = vec![0u8; (nx.off - r.off - r.pad as u64) as usize];
        if !rd(r.off, &mut part) {
            return Err("chunk read".into());
        }
        if r.codec == 8 {
            data.extend_from_slice(&zlib_inflate(&part, want).ok_or_else(|| "chunk does not inflate".to_string())?);
        } else if r.codec == 0 && part.len() == want {
            data.extend_from_slice(&part);
        } else {
            return Err(format!("chunk codec {}", r.codec));
        }
    }
    Ok(TexRec { words, meta: words[2] >> 21, chunk_pages, data })
}

/// Builds a standalone single-entry pool file for `rec` (its `data` possibly recoloured) under `key`.
pub fn build_pool(rec: &TexRec, key: u64) -> Option<Vec<u8>> {
    build_pool_multi(&[(rec, key)])
}

/// Builds a standalone multi-entry `.ttpf` pool file (RDS5 / ETPF 634) containing every `(rec, key)` in `items`,
/// sorted by `key` ascending so the title's binary search resolves every key.
pub fn build_pool_multi(items: &[(&TexRec, u64)]) -> Option<Vec<u8>> {
    if items.is_empty() {
        return None;
    }
    let mut sorted: Vec<(&TexRec, u64)> = items.to_vec();
    sorted.sort_unstable_by_key(|&(_, k)| k);
    if sorted.windows(2).any(|w| w[0].1 == w[1].1) {
        return None;
    }
    for &(rec, _) in &sorted {
        let total: usize = rec.chunk_pages.iter().sum();
        if rec.data.len() != total * PAGE || total == 0 || rec.chunk_pages.contains(&0) {
            return None;
        }
    }
    let count = sorted.len();
    let row_count = CHUNKS * count + 2;
    let ix = (16 + row_count * 8 + 255) / 256 * 256;
    let page_0 = 1usize;
    if 256 + 16 + count * 24 + 32 > page_0 * PAGE {
        return None;
    }

    let mut buf = vec![0u8; ix + PAGE];
    let mut page = page_0 as u64;
    let mut pad = 0u64;
    let mut rows = vec![0u64; row_count];
    rows[0] = (ix / 256) as u64;

    for (i, &(rec, key)) in sorted.iter().enumerate() {
        if page > 0x1F_FFFF {
            return None;
        }
        let tex_base_page = page as u32;
        {
            let head = &mut buf[ix..ix + PAGE];
            let r_off = 16 + i * 16;
            head[r_off..r_off + 4].copy_from_slice(&rec.words[0].to_le_bytes());
            head[r_off + 4..r_off + 8].copy_from_slice(&rec.words[1].to_le_bytes());
            head[r_off + 8..r_off + 12].copy_from_slice(&((rec.meta << 21) | tex_base_page).to_le_bytes());
            head[r_off + 12..r_off + 16].copy_from_slice(&rec.words[3].to_le_bytes());
            let k_off = 16 + count * 16 + i * 8;
            head[k_off..k_off + 8].copy_from_slice(&key.to_le_bytes());
        }
        let mut at = 0usize;
        for k in 0..CHUNKS {
            let len = rec.chunk_pages[k] * PAGE;
            let (codec, z) = match zlib_fixed(&rec.data[at..at + len]) {
                Some(z) => (8u64, z),
                None => (0u64, rec.data[at..at + len].to_vec()),
            };
            pad = ((256 - (z.len() % 256)) % 256) as u64;
            rows[1 + i * CHUNKS + k] = ((buf.len() / 256) as u64) | (codec << 26) | (page << 30) | (pad << 52);
            buf.extend_from_slice(&z);
            buf.resize(buf.len() + pad as usize, 0);
            at += len;
            page += rec.chunk_pages[k] as u64;
        }
    }
    if page > 0x3F_FFFF {
        return None;
    }

    {
        let head = &mut buf[ix..ix + PAGE];
        head[0..4].copy_from_slice(b"ETPF");
        head[4..8].copy_from_slice(&634u32.to_le_bytes());
        head[8..12].copy_from_slice(&(count as u32).to_le_bytes());
        head[12..16].copy_from_slice(&((24 * count) as u32).to_le_bytes());
        let mut x = sorted[0].1 ^ 0x6d6f_646d_6565_6972u64;
        for &(_, k) in &sorted[1..] {
            x ^= k.rotate_left(13);
        }
        let tail_off = 16 + count * 24;
        for i in 0..32 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            head[tail_off + i] = (x >> 24) as u8;
        }
    }

    let last_chunk_row = rows[CHUNKS * count];
    rows[row_count - 1] = ((buf.len() / 256) as u64) | (last_chunk_row & (15u64 << 26)) | (page << 30) | (pad << 52);
    buf[0..4].copy_from_slice(b"RDS5");
    buf[4..8].copy_from_slice(&(row_count as u32).to_le_bytes());
    buf[8..16].copy_from_slice(&((22u64 << 56) | (page * PAGE as u64)).to_le_bytes());
    for (k, &r) in rows.iter().enumerate() {
        buf[16 + k * 8..24 + k * 8].copy_from_slice(&r.to_le_bytes());
    }
    Some(buf)
}

/// A stable pool key for the texture `stock` recoloured by the content `salt` (low 2 bits 0, never 0).
pub fn key_for(stock: u64, salt: u64) -> u64 {
    let mut x = 0x9e37_79b9_7f4a_7c15u64 ^ stock.rotate_left(17) ^ salt.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    x &= !3u64;
    if x != 0 { x } else { 0x5657_4952_4954_0000 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> TexRec {
        let chunk_pages = [3, 8, 32, 128];
        let total: usize = chunk_pages.iter().sum();
        let data: Vec<u8> = (0..total * PAGE).map(|i| ((i * 7) ^ (i >> 9)) as u8 & 0xf0).collect();
        TexRec { words: [0x60ff_c3ff, 0x0220_0243, 1283 << 21 | 9, 0x00b0_0106], meta: 1283, chunk_pages, data }
    }

    #[test]
    fn built_pool_reads_back_with_record_words_and_pages() {
        let rec = sample();
        let key = key_for(0x535c_c4de_b6bb_ec59, 7);
        let pool = build_pool(&rec, key).unwrap();
        let back = load_tex(|off, dst| {
            let o = off as usize;
            o + dst.len() <= pool.len() && {
                dst.copy_from_slice(&pool[o..o + dst.len()]);
                true
            }
        }, key)
        .unwrap();
        assert_eq!(back.words[0], rec.words[0]);
        assert_eq!(back.words[1], rec.words[1]);
        assert_eq!(back.words[3], rec.words[3]);
        assert_eq!(back.meta, 1283);
        assert_eq!(back.chunk_pages, rec.chunk_pages);
        assert_eq!(back.data, rec.data);
    }

    #[test]
    fn wrong_key_and_wrong_size_are_refused() {
        let mut rec = sample();
        let pool = build_pool(&rec, 4).unwrap();
        let rd = |off: u64, dst: &mut [u8]| {
            let o = off as usize;
            o + dst.len() <= pool.len() && {
                dst.copy_from_slice(&pool[o..o + dst.len()]);
                true
            }
        };
        assert!(load_tex(rd, 8).is_err());
        rec.data.pop();
        assert!(build_pool(&rec, 4).is_none());
    }

    #[test]
    fn keys_differ_by_salt_and_have_zero_low_bits() {
        let a = key_for(1, 1);
        assert_ne!(a, key_for(1, 2));
        assert_ne!(a, key_for(2, 1));
        assert_eq!(a & 3, 0);
    }

    /// Reads the real Cat fur mask out of an installed title (skipped when it is not there).
    #[test]
    fn real_cat_mask_loads_when_the_title_is_installed() {
        use std::io::{Read, Seek, SeekFrom};
        let Ok(mut f) = std::fs::File::open("/mnt/game/Games/Goose/data/ttdb/peds/ttdb_peds_1_3.ttpf") else { return };
        let rec = load_tex(|off, dst| f.seek(SeekFrom::Start(off)).is_ok() && f.read_exact(dst).is_ok(), 0x535c_c4de_b6bb_ec59).unwrap();
        assert_eq!(rec.chunk_pages, [3, 8, 32, 128]);
        assert_eq!(rec.data.len(), 700_416);
        assert_eq!(rec.words[0], 0x60ff_c3ff);
    }

    fn sample_with(chunk_pages: [usize; CHUNKS], meta: u32, seed: u8) -> TexRec {
        let total: usize = chunk_pages.iter().sum();
        let data: Vec<u8> = (0..total * PAGE).map(|i| (((i * 11) ^ (i >> 7)) as u8 ^ seed) & 0xf0).collect();
        TexRec { words: [0x60ff_c3ff, 0x0220_0243, (meta << 21) | 9, 0x00b0_0106], meta, chunk_pages, data }
    }

    fn read_from_slice(pool: &[u8], key: u64) -> Result<TexRec, String> {
        load_tex(
            |off, dst| {
                let o = off as usize;
                o + dst.len() <= pool.len() && {
                    dst.copy_from_slice(&pool[o..o + dst.len()]);
                    true
                }
            },
            key,
        )
    }

    #[test]
    fn multi_pool_sorts_keys_and_roundtrips_two_and_three_textures() {
        let r_a = sample_with([2, 4, 16, 64], 1154, 0x11);
        let r_b = sample_with([3, 8, 32, 128], 1283, 0x37);
        let r_c = sample_with([1, 2, 8, 16], 1400, 0x5d);
        let k_low = key_for(0x1000, 1);
        let k_mid = key_for(0x2000, 2);
        let k_high = key_for(0x3000, 3);
        let mut keys = [k_low, k_mid, k_high];
        keys.sort_unstable();
        let (k1, k2, k3) = (keys[0], keys[1], keys[2]);

        // Unsorted 2-texture input
        let pool2 = build_pool_multi(&[(&r_b, k2), (&r_a, k1)]).unwrap();
        assert_eq!(&pool2[0..4], b"RDS5");
        assert_eq!(le_u32(&pool2[4..8]), 4 * 2 + 2);
        assert_eq!(&pool2[256..260], b"ETPF");
        assert_eq!(le_u32(&pool2[264..268]), 2);
        assert_eq!(le_u32(&pool2[268..272]), 48);
        assert_eq!(le_u64(&pool2[256 + 16 + 2 * 16..256 + 16 + 2 * 16 + 8]), k1);
        assert_eq!(le_u64(&pool2[256 + 16 + 2 * 16 + 8..256 + 16 + 2 * 24]), k2);
        assert_eq!(read_from_slice(&pool2, k1).unwrap().data, r_a.data);
        assert_eq!(read_from_slice(&pool2, k2).unwrap().data, r_b.data);

        // Unsorted 3-texture input
        let pool3 = build_pool_multi(&[(&r_c, k3), (&r_a, k1), (&r_b, k2)]).unwrap();
        assert_eq!(&pool3[0..4], b"RDS5");
        assert_eq!(le_u32(&pool3[4..8]), 4 * 3 + 2);
        assert_eq!(&pool3[256..260], b"ETPF");
        assert_eq!(le_u32(&pool3[264..268]), 3);
        assert_eq!(le_u32(&pool3[268..272]), 72);
        assert_eq!(le_u64(&pool3[256 + 16 + 3 * 16..256 + 16 + 3 * 16 + 8]), k1);
        assert_eq!(le_u64(&pool3[256 + 16 + 3 * 16 + 8..256 + 16 + 3 * 16 + 16]), k2);
        assert_eq!(le_u64(&pool3[256 + 16 + 3 * 16 + 16..256 + 16 + 3 * 24]), k3);
        let back1 = read_from_slice(&pool3, k1).unwrap();
        let back2 = read_from_slice(&pool3, k2).unwrap();
        let back3 = read_from_slice(&pool3, k3).unwrap();
        assert_eq!(back1.meta, 1154);
        assert_eq!(back1.data, r_a.data);
        assert_eq!(back2.meta, 1283);
        assert_eq!(back2.data, r_b.data);
        assert_eq!(back3.meta, 1400);
        assert_eq!(back3.data, r_c.data);
    }

    #[test]
    fn multi_pool_rejects_empty_and_duplicate_keys() {
        let rec = sample();
        assert!(build_pool_multi(&[]).is_none());
        assert!(build_pool_multi(&[(&rec, 100), (&rec, 100)]).is_none());
        assert!(build_pool_multi(&[(&rec, 200), (&rec, 100), (&rec, 200)]).is_none());
    }
}
