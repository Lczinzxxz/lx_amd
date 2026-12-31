//! Atlas format 3 (`VWTHUMB3`): card cells stored as QOI images, decoded lazily into an LRU cache. The strict QOI
//! decoder (every op, runs across the 62 limit, the index hash, malformed blobs), the format 3 parser and its
//! refusals, lazy decoding and eviction, a bad blob drawing nothing, and formats 1 and 2 still loading.

use cac_ui::thumbs::{encode, encode2, encode3, encode3_blobs, qoi_decode, qoi_encode, Atlas, AtlasError, ImageKind, Plate, CARD_CACHE};

fn qoi(w: u32, h: u32, body: &[u8]) -> Vec<u8> {
    let mut b = b"qoif".to_vec();
    b.extend_from_slice(&w.to_be_bytes());
    b.extend_from_slice(&h.to_be_bytes());
    b.extend_from_slice(&[4, 0]);
    b.extend_from_slice(body);
    b.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
    b
}

fn cell(w: u32, h: u32, c: [u8; 4]) -> Vec<u8> {
    c.iter().copied().cycle().take((w * h * 4) as usize).collect()
}

#[test]
fn atlas_is_send_and_sync() {
    fn ok<T: Send + Sync>() {}
    ok::<Atlas>();
}

#[test]
fn the_decoder_handles_every_op() {
    // start pixel is (0,0,0,255); RGB keeps alpha; RGBA sets it; DIFF, LUMA, INDEX, RUN
    let body = [
        0xFE, 10, 20, 30, // RGB            -> (10,20,30,255)
        0xFF, 1, 2, 3, 4, // RGBA           -> (1,2,3,4)
        0x40 | (3 << 4) | (2 << 2) | 1, // DIFF +1,0,-1 -> (2,2,2,4)
        0x80 | (32 + 5), (3 + 8) << 4 | (8 - 2), // LUMA dg=5, dr-dg=3, db-dg=-2 -> (10,7,5,4)
        0xC0 | 1, // RUN 2          -> two more (10,7,5,4)
    ];
    let img = qoi(6, 1, &body);
    let px = qoi_decode(&img, 6, 1).unwrap();
    let at = |i: usize| [px[i * 4], px[i * 4 + 1], px[i * 4 + 2], px[i * 4 + 3]];
    assert_eq!(at(0), [10, 20, 30, 255]);
    assert_eq!(at(1), [1, 2, 3, 4]);
    assert_eq!(at(2), [2, 2, 2, 4]);
    assert_eq!(at(3), [10, 7, 5, 4]);
    assert_eq!((at(4), at(5)), ([10, 7, 5, 4], [10, 7, 5, 4]));
    // INDEX: (1,2,3,4) hashes to (1*3+2*5+3*7+4*11) % 64 = 78 % 64 = 14
    let body = [0xFF, 1, 2, 3, 4, 0xFE, 9, 9, 9, 14];
    let px = qoi_decode(&qoi(3, 1, &body), 3, 1).unwrap();
    assert_eq!(px[8..12], [1, 2, 3, 4], "the index slot of the hash");
    // wrap-around arithmetic: DIFF -2 from 0 wraps to 254
    let px = qoi_decode(&qoi(1, 1, &[0x40]), 1, 1).unwrap();
    assert_eq!(px, [254, 254, 254, 255]);
}

#[test]
fn runs_longer_than_62_are_split_and_decode_exactly() {
    for n in [1u32, 61, 62, 63, 124, 125, 1000] {
        let src = cell(n, 1, [9, 8, 7, 255]);
        let blob = qoi_encode(n, 1, &src);
        assert_eq!(qoi_decode(&blob, n, 1).unwrap(), src, "{n} identical pixels");
    }
    // by hand: 62 + 3 pixels = RGB, then RUN 62, then RUN 3... the first pixel is the RGB one
    let body = [0xFE, 5, 5, 5, 0xC0 | 61, 0xC0 | 1];
    let px = qoi_decode(&qoi(65, 1, &body), 65, 1).unwrap();
    assert_eq!(px.len(), 65 * 4);
    assert!(px.chunks(4).all(|p| p == [5, 5, 5, 255]));
}

#[test]
fn the_encoder_and_decoder_agree_on_busy_images() {
    let (w, h) = (37u32, 23u32);
    let mut seed = 12345u32;
    let mut next = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 24) as u8
    };
    for kind in 0..3 {
        let src: Vec<u8> = (0..w * h)
            .flat_map(|i| match kind {
                0 => [next(), next(), next(), next()],
                1 => [(i % w) as u8 * 3, (i / w) as u8 * 5, 40, 255], // smooth: DIFF and LUMA
                _ => [if i % 7 < 3 { 200 } else { 10 }, 90, 90, if i % 11 == 0 { 0 } else { 255 }],
            })
            .collect();
        assert_eq!(qoi_decode(&qoi_encode(w, h, &src), w, h).unwrap(), src, "kind {kind}");
    }
}

#[test]
fn malformed_blobs_are_refused() {
    let good = qoi_encode(4, 4, &cell(4, 4, [1, 2, 3, 255]));
    assert!(qoi_decode(&good, 4, 4).is_ok());
    assert!(qoi_decode(&good, 4, 5).is_err(), "wrong height");
    assert!(qoi_decode(&good, 5, 4).is_err(), "wrong width");
    for cut in 0..good.len() {
        assert!(qoi_decode(&good[..cut], 4, 4).is_err(), "truncated to {cut}");
    }
    let mut bad = good.clone();
    *bad.last_mut().unwrap() = 0;
    assert!(qoi_decode(&bad, 4, 4).is_err(), "bad end marker");
    let mut bad = good.clone();
    bad[0] = b'x';
    assert!(qoi_decode(&bad, 4, 4).is_err(), "bad magic");
    let mut bad = good.clone();
    bad[12] = 3;
    assert!(qoi_decode(&bad, 4, 4).is_err(), "3 channels");
    // too many pixels (a run past the end), too few (data ends), data after the last pixel
    assert!(qoi_decode(&qoi(2, 1, &[0xFE, 1, 2, 3, 0xC0 | 5]), 2, 1).is_err());
    assert!(qoi_decode(&qoi(2, 2, &[0xFE, 1, 2, 3]), 2, 2).is_err());
    assert!(qoi_decode(&qoi(1, 1, &[0xFE, 1, 2, 3, 0xFE, 1, 2, 3]), 1, 1).is_err());
    // an op cut off by the end marker
    assert!(qoi_decode(&qoi(1, 1, &[0xFF, 1, 2]), 1, 1).is_err());
    // a huge claimed size never allocates it
    assert!(qoi_decode(&qoi(u32::MAX, u32::MAX, &[]), u32::MAX, u32::MAX).is_err());
}

fn atlas3(n: usize, bins: Option<Vec<Vec<u8>>>) -> (Vec<u8>, String) {
    let cards: Vec<Vec<u8>> = (0..n).map(|i| cell(8, 10, [(i % 256) as u8, (i / 256) as u8, 77, 255])).collect();
    let bin = match bins {
        Some(b) => encode3_blobs(8, 10, &b, 8, &[], 8, &[]),
        None => encode3(8, 10, &cards, 8, &[], 8, &[]),
    };
    let d = "-";
    let idx: String = (0..n)
        .map(|i| format!("{:08x}\t{i}\t{d}\t{d}\tgarment-icon\t{d}\t{d}\t{d}\t{:08x}\t{d}\t{d}\t{d}\tyes\t{d}\t{d}\t{d}\t{d}\t{d}\t{d}\n", i + 1, i + 1))
        .collect();
    (bin, idx)
}

fn e(what: &'static str) -> AtlasError {
    AtlasError { line: 0, what }
}

#[test]
fn format_3_loads_lazily_and_refuses_a_bad_table() {
    let (bin, idx) = atlas3(3, None);
    let a = Atlas::parse(&bin, &idx).unwrap();
    assert!(a.is_format2() && a.is_format3());
    assert_eq!(a.decode_count(), 0, "nothing is decoded at load");
    let p = a.picture(2).unwrap();
    assert_eq!((p.img.w, p.img.h), (8, 10));
    assert_eq!(p.img.rgba[..4], [1, 0, 77, 255]);
    assert_eq!(a.decode_count(), 1);
    a.picture(2).unwrap();
    assert_eq!(a.decode_count(), 1, "a second look is the cache");
    // refusals: a blob past the file, before the blob area, overflowing, too short to be an image, a short table
    let table_at = 36usize;
    let set = |off: u32, len: u32| {
        let mut b = bin.clone();
        b[table_at..table_at + 4].copy_from_slice(&off.to_le_bytes());
        b[table_at + 4..table_at + 8].copy_from_slice(&len.to_le_bytes());
        b
    };
    let end = bin.len() as u32;
    for (off, len) in [(end - 10, 100), (4, 50), (u32::MAX, 50), (u32::MAX - 3, 10), (60, 3), (end, 0)] {
        assert_eq!(Atlas::parse(&set(off, len), &idx).err(), Some(e("card cell outside the file")), "{off} {len}");
    }
    assert!(Atlas::parse(&bin[..40], &idx).is_err(), "a table cut short");
    assert!(Atlas::parse(&bin[..30], &idx).is_err());
    // an index naming a cell past the table
    assert_eq!(Atlas::parse(&bin, "00000001\t3\t-\t-\tgarment-icon\t-\t-\t-\t00000001\t-\t-\t-\tyes\t-\t-\t-\t-\t-\t-\n").err().unwrap().what, "cell number past the atlas");
    // garbage never panics
    for cut in 0..bin.len().min(200) {
        let _ = Atlas::parse(&bin[..cut], &idx);
    }
}

#[test]
fn many_rows_may_name_one_card_cell() {
    let (bin, _) = atlas3(1, None);
    let d = "-";
    let row = |i: u32| format!("{i:08x}\t0\t{d}\t{d}\tgarment-icon\t{d}\t{d}\t{d}\t{i:08x}\t{d}\t{d}\t{d}\tyes\t{d}\t{d}\t{d}\t{d}\t{d}\t{d}\n");
    let a = Atlas::parse(&bin, &(row(1) + &row(2))).unwrap();
    assert_eq!(a.picture(1).unwrap().img.rgba[..4], a.picture(2).unwrap().img.rgba[..4]);
    assert_eq!(a.decode_count(), 1);
}

#[test]
fn the_cache_evicts_and_pixels_stay_right() {
    let n = CARD_CACHE + 60;
    let (bin, idx) = atlas3(n, None);
    let a = Atlas::parse(&bin, &idx).unwrap();
    for pass in 0..2 {
        for i in 0..n {
            let p = a.picture(i as u32 + 1).unwrap();
            assert_eq!(p.img.rgba[..4], [(i % 256) as u8, (i / 256) as u8, 77, 255], "pass {pass} card {i}");
            assert!(a.cached_cells() <= CARD_CACHE);
        }
    }
    assert_eq!(a.cached_cells(), CARD_CACHE);
    // a sequential sweep of more cells than the cache holds evicts everything each pass: every look decoded again
    assert_eq!(a.decode_count(), 2 * n as u64);
    // the most recent are cached: looking again at the last one does not decode
    let before = a.decode_count();
    a.picture(n as u32).unwrap();
    assert_eq!(a.decode_count(), before);
    // least recently used goes first: touch card 1 after filling, then add others; card 1 stays
    let a = Atlas::parse(&bin, &idx).unwrap();
    a.picture(1).unwrap();
    for i in 2..=CARD_CACHE as u32 {
        a.picture(i).unwrap();
    }
    a.picture(1).unwrap(); // touched again: now the newest
    a.picture(CARD_CACHE as u32 + 1).unwrap(); // evicts card 2, not card 1
    let d = a.decode_count();
    a.picture(1).unwrap();
    assert_eq!(a.decode_count(), d, "card 1 survived");
    a.picture(2).unwrap();
    assert_eq!(a.decode_count(), d + 1, "card 2 was evicted");
}

#[test]
fn a_bad_blob_draws_nothing_and_the_rest_still_do() {
    let good = qoi_encode(8, 10, &cell(8, 10, [5, 6, 7, 255]));
    let mut short = good.clone();
    short.truncate(good.len() - 12);
    short.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
    let wrong = qoi_encode(10, 8, &cell(10, 8, [1, 1, 1, 255]));
    let (bin, idx) = atlas3(3, Some(vec![good.clone(), short, wrong]));
    let a = Atlas::parse(&bin, &idx).unwrap();
    assert!(a.picture(1).is_some());
    for _ in 0..3 {
        assert!(a.picture(2).is_none() && a.picture(3).is_none());
    }
    assert!(matches!(a.plate_for(&[2], 0, false), Plate::Medallion), "a bad cell falls back to the medallion");
    assert!(a.card(2).is_none());
}

#[test]
fn formats_1_and_2_still_load_through_the_same_api() {
    let f1 = encode(8, &[cell(8, 8, [255, 0, 255, 255])], 8, &[]);
    let a = Atlas::parse(&f1, "00000001\t0\t-\t-\tgarment-icon\t-\tsrc\tsha\t00000001\n").unwrap();
    assert!(!a.is_format3());
    assert_eq!(a.picture(1).unwrap().img.rgba[..4], [255, 0, 255, 255]);
    assert_eq!(a.decode_count(), 0);
    let f2 = encode2(8, 10, &[cell(8, 10, [0, 255, 255, 255])], 8, &[], 8, &[]);
    let d = "-";
    let row = format!("00000001\t0\t{d}\t{d}\tgarment-icon\t{d}\t{d}\t{d}\t00000001\t{d}\t{d}\t{d}\tyes\t{d}\t{d}\t{d}\t{d}\t{d}\t{d}\n");
    let a = Atlas::parse(&f2, &row).unwrap();
    assert_eq!(a.picture(1).unwrap().kind, ImageKind::GarmentIcon);
    assert_eq!(a.picture(1).unwrap().img.rgba[..4], [0, 255, 255, 255]);
}
