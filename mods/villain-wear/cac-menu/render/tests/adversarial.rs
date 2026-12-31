//! Adversarial tests for cac-render (Package E). Tests named `defect_*` fail on the unpatched crate and
//! demonstrate a finding; the others are guards that pass (negative results are reported in the review).
use cac_render::cursor::Pointer;
use cac_render::dirty::{DirtySet, Rect, TileDiff, MAX_RECTS};
use cac_render::focus::{Call, Focus, Owner, Verdict, WATCHDOG_MS};
use cac_render::triple::{channel, Closed};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Barrier};

fn xs(s: &mut u64) -> u64 {
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    *s
}

// ---------------------------------------------------------------------------------------------------
// 1. triple.rs: exhaustive interleaving model of the atomic protocol
// ---------------------------------------------------------------------------------------------------
const K: usize = 2; // cells ("regions") on the abstract canvas
const D: u8 = 0x80;
const FULL: u8 = 1 << K; // bit in a dirty mask meaning "full"

#[derive(Clone)]
struct M {
    mid: u8,
    slot_c: [[u8; K]; 3],
    slot_d: [u8; 3],
    canvas: [u8; K],
    back: u8,
    front: u8,
    tex: [u8; K],
    need_full: bool,
    // writer
    w_pc: usize,
    w_dirty: u8,
    w_mask: Vec<u8>,
    // reader
    r_pc: usize,
    r_saw: bool,
    lose_at: Option<usize>, // reader loses its texture just before acquire index `lose_at`
    acquires: usize,
}

fn apply_and_check(m: &mut M, label: &str) -> Result<(), String> {
    let d = m.slot_d[m.front as usize];
    for c in 0..K {
        if d & FULL != 0 || d & (1 << c) != 0 {
            m.tex[c] = m.slot_c[m.front as usize][c];
        }
    }
    if m.tex != m.slot_c[m.front as usize] {
        return Err(format!("stale texture {:?} vs frame {:?} dirty {:b} ({label})", m.tex, m.slot_c[m.front as usize], d));
    }
    Ok(())
}

/// Returns Err on the first violated invariant. `lost` scenarios only check after a final drain.
fn explore(m: M, n: usize, check_each: bool, depth_log: &mut Vec<&'static str>) -> Result<u64, String> {
    let mut leaves = 0;
    let w_done = m.w_pc >= 3 * n;
    let r_done = m.acquires >= n + 1 && m.r_pc % 3 == 0 || m.r_pc >= 3 * (n + 1);
    let _ = r_done;
    let r_total = 3 * (n + 1);
    if w_done && m.r_pc >= r_total {
        // terminal: one more writer submit and reader drain, texture must equal the canvas
        let mut t = m.clone();
        let mut mask = 1u8;
        // writer submit (all three steps atomic here)
        t.canvas[0] = t.canvas[0].wrapping_add(10);
        let force = t.need_full;
        t.need_full = false;
        let mut dirty = if force { FULL } else { mask };
        mask = 0;
        let _ = mask;
        t.slot_c[t.back as usize] = t.canvas;
        if t.mid & D != 0 {
            dirty |= t.slot_d[(t.mid & 3) as usize];
        }
        t.slot_d[t.back as usize] = dirty;
        let old = t.mid;
        t.mid = t.back | D;
        t.back = old & 3;
        // reader drain
        let old = t.mid;
        t.mid = t.front;
        t.front = old & 3;
        apply_and_check(&mut t, "drain")?;
        return Ok(1);
    }
    // writer step
    if !w_done {
        let mut s = m.clone();
        let i = s.w_pc / 3;
        match s.w_pc % 3 {
            0 => {
                let mask = s.w_mask[i];
                for c in 0..K {
                    if mask & (1 << c) != 0 {
                        s.canvas[c] = (i as u8 + 1).wrapping_mul(7).wrapping_add(c as u8);
                    }
                }
                let force = s.need_full;
                s.need_full = false;
                s.w_dirty = if force { FULL } else { mask };
                s.slot_c[s.back as usize] = s.canvas;
            }
            1 => {
                if s.mid & D != 0 {
                    s.w_dirty |= s.slot_d[(s.mid & 3) as usize];
                }
            }
            _ => {
                s.slot_d[s.back as usize] = s.w_dirty;
                let old = s.mid;
                s.mid = s.back | D;
                s.back = old & 3;
            }
        }
        s.w_pc += 1;
        depth_log.push("W");
        leaves += explore(s, n, check_each, depth_log)?;
        depth_log.pop();
    }
    // reader step; each acquire is 3 pcs: [maybe-loss, load, swap]
    if m.r_pc < r_total {
        let mut s = m.clone();
        match s.r_pc % 3 {
            0 => {
                if s.lose_at == Some(s.r_pc / 3) {
                    s.tex = [0xEE; K];
                    s.need_full = true;
                }
            }
            1 => {
                s.r_saw = s.mid & D != 0;
                if !s.r_saw {
                    s.r_pc += 1; // skip the swap
                }
            }
            _ => {
                let old = s.mid;
                assert!(old & D != 0, "reader swap on a clean middle");
                s.mid = s.front;
                s.front = old & 3;
                s.acquires += 1;
                if check_each {
                    apply_and_check(&mut s, "acquire")?;
                } else {
                    let d = s.slot_d[s.front as usize];
                    for c in 0..K {
                        if d & FULL != 0 || d & (1 << c) != 0 {
                            s.tex[c] = s.slot_c[s.front as usize][c];
                        }
                    }
                }
            }
        }
        s.r_pc += 1;
        depth_log.push("R");
        leaves += explore(s, n, check_each, depth_log)?;
        depth_log.pop();
    }
    Ok(leaves)
}

fn masks(n: usize) -> Vec<Vec<u8>> {
    let mut out = vec![vec![]];
    for _ in 0..n {
        let mut next = vec![];
        for p in &out {
            for m in 1..(1u8 << K) {
                let mut q = p.clone();
                q.push(m);
                next.push(q);
            }
        }
        out = next;
    }
    out
}

fn model(n: usize, lose_at: Option<usize>, check_each: bool) -> Result<u64, String> {
    let mut total = 0;
    for w_mask in masks(n) {
        let m = M {
            mid: 2,
            slot_c: [[0; K]; 3],
            slot_d: [0; 3],
            canvas: [0; K],
            back: 0,
            front: 1,
            tex: [0xEE; K],
            need_full: true,
            w_pc: 0,
            w_dirty: 0,
            w_mask,
            r_pc: 0,
            r_saw: false,
            lose_at,
            acquires: 0,
        };
        let mut log = vec![];
        total += explore(m, n, check_each, &mut log).map_err(|e| format!("{e}; masks tried"))?;
    }
    Ok(total)
}

#[test]
fn model_no_stale_texture_in_any_interleaving() {
    // 3 submits x 3 atomic steps vs 4 acquire slots, every changed-cell mask. Includes a reader that loads/swaps
    // between the writer's peek and swap.
    let leaves = model(3, None, true).expect("stale texture reachable");
    assert!(leaves > 100);
}

#[test]
fn model_texture_loss_recovers_after_the_next_full_frame() {
    // Loss at any acquire index: only the terminal state is checked (see defect_partial_frame_after_request_full
    // for the transient). The last drained frame must make the texture exact.
    for at in 0..4 {
        model(3, Some(at), false).unwrap_or_else(|e| panic!("loss at {at}: {e}"));
    }
}

// ---------------------------------------------------------------------------------------------------
// 1b. triple.rs on the real code: shadow GPU texture driven only by delivered dirty sets
// ---------------------------------------------------------------------------------------------------
struct Shadow {
    w: u32,
    h: u32,
    px: Vec<u8>,
}
impl Shadow {
    fn new() -> Shadow {
        Shadow { w: 0, h: 0, px: vec![] }
    }
    fn apply(&mut self, w: u32, h: u32, pixels: &[u8], d: &DirtySet) {
        if (self.w, self.h) != (w, h) || d.is_full() {
            self.w = w;
            self.h = h;
            self.px = pixels.to_vec();
            return;
        }
        for r in d.rects() {
            for y in r.y..r.bottom() {
                let a = ((y * w + r.x) * 4) as usize;
                let b = ((y * w + r.right()) * 4) as usize;
                self.px[a..b].copy_from_slice(&pixels[a..b]);
            }
        }
    }
}

fn mutate(c: &mut [u8], w: u32, h: u32, s: &mut u64) {
    let n = 1 + xs(s) % 3;
    for _ in 0..n {
        let rw = 1 + (xs(s) % 40) as u32;
        let rh = 1 + (xs(s) % 40) as u32;
        let x = (xs(s) % w as u64) as u32;
        let y = (xs(s) % h as u64) as u32;
        let col = [(xs(s) & 255) as u8, (xs(s) & 255) as u8, (xs(s) & 255) as u8, (xs(s) & 255) as u8];
        for yy in y..(y + rh).min(h) {
            for xx in x..(x + rw).min(w) {
                let i = ((yy * w + xx) * 4) as usize;
                c[i..i + 4].copy_from_slice(&col);
            }
        }
    }
}

#[test]
fn real_random_schedules_keep_the_shadow_texture_exact() {
    let mut seed = 0xD1B54A32D192ED03u64;
    for _ in 0..25 {
        let (mut w, mut r) = channel();
        let mut sh = Shadow::new();
        let (mut cw, mut chh) = (64u32, 48u32);
        let mut c = vec![0u8; (cw * chh * 4) as usize];
        let mut poisoned = false;
        let mut submits_since = 0;
        for _ in 0..60 {
            match xs(&mut seed) % 10 {
                0..=4 => {
                    if xs(&mut seed) % 15 == 0 {
                        cw = 48 + (xs(&mut seed) % 32) as u32;
                        chh = 32 + (xs(&mut seed) % 32) as u32;
                        c = vec![0u8; (cw * chh * 4) as usize];
                    }
                    mutate(&mut c, cw, chh, &mut seed);
                    w.submit(cw, chh, &c).unwrap();
                    submits_since += 1;
                }
                5..=8 => {
                    if let Some(f) = r.acquire() {
                        if poisoned {
                            sh.px = vec![0xEE; sh.px.len()];
                        }
                        sh.apply(f.w, f.h, f.pixels, &f.dirty);
                        if poisoned && submits_since == 0 {
                            continue;
                        }
                        poisoned = false;
                        assert_eq!(sh.px, f.pixels, "stale texture, seq {}", f.seq);
                    }
                }
                _ => {
                    r.request_full();
                    poisoned = true;
                    submits_since = 0;
                }
            }
        }
    }
}

#[test]
fn real_threaded_stress_shadow_texture_exact() {
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
    let (mut w, mut r) = channel();
    let taken = std::sync::Arc::new(AtomicU32::new(0));
    let seen = std::sync::Arc::downgrade(&taken);
    let wt = std::thread::spawn(move || {
        let mut s = 77u64;
        let (mut cw, mut chh) = (64u32, 48u32);
        let mut c = vec![0u8; (cw * chh * 4) as usize];
        for i in 0..600u32 {
            if i % 150 == 149 {
                cw = 48 + (xs(&mut s) % 32) as u32;
                chh = 32 + (xs(&mut s) % 32) as u32;
                c = vec![0u8; (cw * chh * 4) as usize];
            }
            mutate(&mut c, cw, chh, &mut s);
            if w.submit(cw, chh, &c).is_err() {
                break;
            }
            // a busy or single processor may run this thread to its end first: let the reader take a frame now and then
            while i % 30 == 29 && seen.upgrade().is_some_and(|n| n.load(SeqCst) <= i / 30) {
                std::thread::yield_now();
            }
        }
        w.close();
    });
    let mut sh = Shadow::new();
    let mut n = 0;
    loop {
        if let Some(f) = r.acquire() {
            sh.apply(f.w, f.h, f.pixels, &f.dirty);
            assert_eq!(sh.px, f.pixels, "stale texture at seq {}", f.seq);
            assert!(f.seq > 0 && f.skipped < f.seq);
            n += 1;
            taken.store(n, SeqCst);
        } else if r.is_closed() {
            break;
        } else {
            std::hint::spin_loop();
        }
    }
    wt.join().unwrap();
    assert!(n > 10);
}

#[test]
fn defect_partial_frame_after_request_full() {
    // Documented contract: after request_full "the next frame must be a full upload". A partial frame that was
    // already waiting in `middle` is delivered first, onto a fresh texture.
    let (mut w, mut r) = channel();
    let mut c = vec![0u8; 128 * 128 * 4];
    w.submit(128, 128, &c).unwrap();
    r.acquire().unwrap();
    c[0] = 9;
    w.submit(128, 128, &c).unwrap(); // partial, waiting in middle
    r.request_full(); // renderer just recreated its texture
    let f = r.acquire().unwrap();
    assert!(f.dirty.is_full(), "fresh texture would receive only {:?}", f.dirty.rects());
}

#[test]
fn defect_request_full_cannot_be_served_without_a_new_submit() {
    // If the UI is idle (no submit), the reader has no way to get the canvas again.
    let (mut w, mut r) = channel();
    w.submit(64, 64, &vec![5u8; 64 * 64 * 4]).unwrap();
    r.acquire().unwrap();
    r.request_full();
    assert!(r.acquire().is_some(), "texture lost, nothing to re-upload until the UI happens to draw");
    let _ = &mut w;
}

#[test]
fn defect_writer_drop_never_closes_reader() {
    let (w, r) = channel();
    drop(w);
    assert!(r.is_closed(), "reader loops forever waiting for a writer that is gone");
}

#[test]
fn defect_reader_drop_never_closes_writer() {
    let (mut w, r) = channel();
    drop(r);
    assert_eq!(w.submit(8, 8, &vec![1u8; 256]), Err(Closed), "writer keeps premultiplying for nobody");
}

#[test]
fn defect_huge_dimensions_wrap_the_length_check() {
    // 32768*32768*4 wraps to 0 in u32: an empty slice passes the assert and the failure moves into hash_tile.
    let (mut w, _r) = channel();
    let e = catch_unwind(AssertUnwindSafe(|| {
        let _ = w.submit(32768, 32768, &[]);
    }))
    .unwrap_err();
    let msg = e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
    assert!(msg.contains("assertion"), "wrong failure site: {msg}");
}

#[test]
fn guard_empty_diff_does_not_lose_a_change_after_a_drop() {
    // A, change B (published, dropped), unchanged submit (early return), reader acquires: B must be covered.
    let (mut w, mut r) = channel();
    let mut c = vec![0u8; 256 * 256 * 4];
    w.submit(256, 256, &c).unwrap();
    r.acquire().unwrap();
    c[(100 * 256 + 100) * 4] = 1;
    w.submit(256, 256, &c).unwrap();
    c[(200 * 256 + 20) * 4] = 1;
    w.submit(256, 256, &c).unwrap();
    w.submit(256, 256, &c).unwrap(); // empty diff
    let f = r.acquire().unwrap();
    assert!(f.dirty.covers(&Rect::new(100, 100, 1, 1)) && f.dirty.covers(&Rect::new(20, 200, 1, 1)));
    assert_eq!(f.skipped, 1);
}

// ---------------------------------------------------------------------------------------------------
// 2. dirty.rs
// ---------------------------------------------------------------------------------------------------
fn bitmap(w: u32, h: u32, rects: &[Rect]) -> Vec<bool> {
    let mut b = vec![false; (w * h) as usize];
    for r in rects {
        for y in r.y..r.bottom().min(h) {
            for x in r.x..r.right().min(w) {
                b[(y * w + x) as usize] = true;
            }
        }
    }
    b
}

fn set_pixels(s: &DirtySet, w: u32, h: u32) -> Vec<bool> {
    if s.is_full() {
        vec![true; (w * h) as usize]
    } else {
        bitmap(w, h, s.rects())
    }
}

fn rand_rect(s: &mut u64, w: u32, h: u32) -> Rect {
    match xs(s) % 8 {
        0 => Rect::new((xs(s) % (w as u64 * 2)) as u32, (xs(s) % (h as u64 * 2)) as u32, (xs(s) % 20) as u32, (xs(s) % 20) as u32),
        1 => Rect::new((xs(s) % w as u64) as u32, (xs(s) % h as u64) as u32, 0, (xs(s) % 20) as u32), // zero size
        2 => Rect::new((xs(s) % (1 << 30)) as u32, (xs(s) % (1 << 30)) as u32, (xs(s) % (1 << 30)) as u32, 5), // far outside
        _ => Rect::new((xs(s) % w as u64) as u32, (xs(s) % h as u64) as u32, 1 + (xs(s) % 4) as u32, 1 + (xs(s) % 4) as u32),
    }
}

#[test]
fn dirty_add_is_pixel_exact_covering_and_bounded() {
    let mut seed = 0xA5A5_1234_9999_0001u64;
    for round in 0..250 {
        let (w, h) = [(50u32, 40u32), (97, 31), (1, 1), (200, 200), (7, 300)][round % 5];
        let mut set = DirtySet::empty(w, h);
        let mut added = vec![];
        for _ in 0..(1 + xs(&mut seed) % 60) {
            let r = rand_rect(&mut seed, w, h);
            set.add(r);
            added.push(r);
            assert!(set.rects().len() <= MAX_RECTS);
            for q in set.rects() {
                assert!(q.right() <= w && q.bottom() <= h && !q.is_empty(), "set rect {q:?} outside {w}x{h}");
            }
            if !set.is_full() {
                let sum: u64 = set.rects().iter().map(|q| q.area()).sum();
                assert!(sum * 10 < w as u64 * h as u64 * 6, "60% rule not applied");
            }
        }
        let want = bitmap(w, h, &added);
        let got = set_pixels(&set, w, h);
        for i in 0..want.len() {
            assert!(!want[i] || got[i], "pixel {} lost (round {round}, {w}x{h})", i);
        }
    }
}

#[test]
fn dirty_merge_is_pixel_exact() {
    let mut seed = 0x1357_9bdf_2468_ace0u64;
    for _ in 0..250 {
        let (w, h) = (80u32, 60u32);
        let mut a = DirtySet::empty(w, h);
        let mut b = DirtySet::empty(w, h);
        let (mut ra, mut rb) = (vec![], vec![]);
        for _ in 0..(xs(&mut seed) % 30) {
            let r = rand_rect(&mut seed, w, h);
            a.add(r);
            ra.push(r);
        }
        for _ in 0..(xs(&mut seed) % 30) {
            let r = rand_rect(&mut seed, w, h);
            b.add(r);
            rb.push(r);
        }
        a.merge(&b);
        ra.extend(rb);
        let want = bitmap(w, h, &ra);
        let got = set_pixels(&a, w, h);
        assert!(a.rects().len() <= MAX_RECTS);
        for i in 0..want.len() {
            assert!(!want[i] || got[i], "pixel {i} lost by merge");
        }
    }
}

#[test]
fn defect_rect_near_u32_max_wraps_into_a_huge_rect() {
    // Rect::right / clamp_to use unchecked u32 addition: release wraps, debug panics.
    let c = catch_unwind(|| Rect::new(u32::MAX - 5, 0, 10, 10).clamp_to(100, 100));
    let c = c.expect("clamp_to panicked (debug-style overflow)");
    assert!(c.is_empty(), "clamp_to of an off-canvas rect gave {c:?}");
    let mut s = DirtySet::empty(100, 100);
    let r = catch_unwind(AssertUnwindSafe(|| s.add(Rect::new(u32::MAX - 5, 0, 10, 10))));
    assert!(r.is_ok(), "panicked (debug-style overflow)");
    for q in s.rects() {
        assert!(q.x as u64 + q.w as u64 <= 100 && q.y as u64 + q.h as u64 <= 100, "garbage rect {q:?} for a 100x100 canvas");
    }
    let r2 = catch_unwind(|| Rect::new(u32::MAX, 0, 1, 1).union(&Rect::new(0, 0, 1, 1)));
    assert!(r2.is_ok());
}

#[test]
fn defect_covers_is_a_sampled_check_with_false_positives() {
    let mut s = DirtySet::empty(1000, 1000);
    s.add(Rect::new(0, 0, 101, 10));
    s.add(Rect::new(102, 0, 100, 10)); // one-pixel column x=101 stays clean
    assert_eq!(s.rects().len(), 2);
    assert!(!s.covers(&Rect::new(0, 0, 202, 10)), "column x=101 is not dirty");
}

#[test]
fn guard_touching_and_zero_size_rects() {
    let mut s = DirtySet::empty(100, 100);
    s.add(Rect::new(0, 0, 10, 10));
    s.add(Rect::new(10, 0, 10, 10)); // edge-touching merges
    assert_eq!(s.rects(), &[Rect::new(0, 0, 20, 10)]);
    s.add(Rect::new(50, 50, 0, 10));
    s.add(Rect::new(500, 500, 5, 5));
    assert_eq!(s.rects().len(), 1);
    let mut z = DirtySet::empty(0, 0);
    z.add(Rect::new(0, 0, 5, 5));
    assert!(z.is_empty());
}

#[test]
fn tile_diff_odd_sizes_report_exact_changed_pixels() {
    let mut seed = 99u64;
    for (w, h) in [(1u32, 1u32), (8, 8), (9, 17), (63, 65), (65, 63), (130, 70), (1, 300), (300, 1)] {
        for tile in [1u32, 8, 64] {
            let mut px = vec![0u8; (w * h * 4) as usize];
            let mut d = TileDiff::new(tile);
            assert!(d.update(w, h, &px, false).is_full());
            for _ in 0..50 {
                let i = (xs(&mut seed) % (w as u64 * h as u64 * 4)) as usize;
                px[i] = px[i].wrapping_add(1 + (xs(&mut seed) % 255) as u8);
                let s = d.update(w, h, &px, false);
                let (x, y) = (((i / 4) as u32) % w, ((i / 4) as u32) / w);
                assert!(s.covers(&Rect::new(x, y, 1, 1)) && !s.is_empty());
                for q in s.rects() {
                    assert!(q.right() <= w && q.bottom() <= h);
                }
            }
        }
    }
}

/// Hash collision quantification: a changed tile whose hash is unchanged is reported as clean forever (the stored
/// hash is overwritten with the equal value), so the texture stays stale until that tile changes again.
#[test]
fn hash_single_and_sampled_double_word_changes_never_collide_on_min_tile() {
    let words = 32usize;
    let base = vec![0u8; 8 * 8 * 4];
    let mut missed = 0u64;
    let flip = |px: &mut Vec<u8>, wi: usize, b: usize| px[wi * 8 + b / 8] ^= 1 << (b % 8);
    // Every single-bit flip across the 8x8 tile plus sampled two-bit pairs.
    for wi in 0..words {
        for bi in (0..64).step_by(8) {
            let mut px = base.clone();
            flip(&mut px, wi, bi);
            let mut dd = TileDiff::new(8);
            dd.update(8, 8, &base, false);
            if dd.update(8, 8, &px, false).is_empty() {
                missed += 1;
            }
            let wj = (wi + 13) % words;
            let bj = (bi + 29) % 64;
            flip(&mut px, wj, bj);
            let mut dd = TileDiff::new(8);
            dd.update(8, 8, &base, false);
            if dd.update(8, 8, &px, false).is_empty() {
                missed += 1;
            }
        }
    }
    assert_eq!(missed, 0);
}

#[test]
#[ignore = "stress: 2M hash iterations; run with --release -- --ignored"]
fn hash_single_and_double_word_changes_never_collide_on_min_tile() {
    // 8x8 tile = 32 u64 words. Single-word changes cannot collide (each step is a bijection). Pairs of single-bit
    // flips, every bit pair, every word pair: structured low-entropy changes are the likeliest collision shape.
    let words = 32usize;
    let base = vec![0u8; 8 * 8 * 4];
    let mut d = TileDiff::new(8);
    d.update(8, 8, &base, false);
    let mut missed = 0u64;
    let mut tried = 0u64;
    for i in 0..words {
        for j in i..words {
            for bi in 0..64 {
                for bj in 0..64 {
                    if i == j && bi == bj {
                        continue;
                    }
                    let mut px = base.clone();
                    let flip = |px: &mut Vec<u8>, wi: usize, b: usize| px[wi * 8 + b / 8] ^= 1 << (b % 8);
                    flip(&mut px, i, bi);
                    flip(&mut px, j, bj);
                    if px == base {
                        continue;
                    }
                    tried += 1;
                    let mut dd = TileDiff::new(8);
                    dd.update(8, 8, &base, false);
                    if dd.update(8, 8, &px, false).is_empty() {
                        missed += 1;
                    }
                }
            }
        }
    }
    eprintln!("hash structured pairs tried {tried}, collisions {missed}");
    assert_eq!(missed, 0);
}

#[test]
#[ignore = "stress: 10M hash iterations; run with --release -- --ignored"]
fn hash_random_multiword_changes_no_collision_in_ten_million() {
    let mut s = 0xDEADBEEFCAFEF00Du64;
    let base: Vec<u8> = (0..8 * 8 * 4).map(|_| (xs(&mut s) & 255) as u8).collect();
    let mut d0 = TileDiff::new(8);
    d0.update(8, 8, &base, false);
    let mut missed = 0;
    for _ in 0..10_000_000u32 {
        let mut px = base.clone();
        for _ in 0..(2 + xs(&mut s) % 4) {
            let i = (xs(&mut s) % 256) as usize;
            px[i] ^= 1 + (xs(&mut s) % 255) as u8;
        }
        if px == base {
            continue;
        }
        let mut dd = TileDiff::new(8);
        dd.update(8, 8, &base, false);
        if dd.update(8, 8, &px, false).is_empty() {
            missed += 1;
        }
    }
    assert_eq!(missed, 0);
}

// ---------------------------------------------------------------------------------------------------
// 3. focus.rs
// ---------------------------------------------------------------------------------------------------
#[test]
#[ignore = "models the ORIGINAL two-atomic focus design; fails by construction on the fixed one"]
fn defect_model_of_original_focus_stale_watchdog_trip_undoes_a_fresh_open() {
    // Models the ORIGINAL two-atomic design (always fails there; the patched design has no such interleaving,
    // see defect_real_* for the real-code check).
    // Watchdog (owner()): a1 load owner==1, a2 load heartbeat (stale 0), a3 CAS(1->0).
    // Open: b1 store heartbeat(10_000), b2 store owner=1. Start: opened at 0, nobody polled since.
    // Enumerate all interleavings; a fresh open must never end with owner == Game.
    let mut bad = vec![];
    for mask in 0u32..(1 << 5) {
        if mask.count_ones() != 3 {
            continue; // bit set = A step, clear = B step
        }
        let (mut owner, mut hb) = (1u8, 0u64);
        let (mut a_hb, mut a_pc, mut b_pc) = (0u64, 0, 0);
        let mut a_go = false;
        for s in 0..5 {
            if mask & (1 << s) != 0 {
                match a_pc {
                    0 => a_go = owner == 1,
                    1 => a_hb = hb,
                    _ => {
                        if a_go && 10_000u64.saturating_sub(a_hb) > WATCHDOG_MS && owner == 1 {
                            owner = 0;
                        }
                    }
                }
                a_pc += 1;
            } else {
                if b_pc == 0 {
                    hb = 10_000;
                } else {
                    owner = 1;
                }
                b_pc += 1;
            }
        }
        if owner == 0 {
            bad.push(format!("{mask:05b}"));
        }
    }
    assert!(bad.is_empty(), "fresh open undone by a stale trip in schedules (1=watchdog step): {bad:?}");
}

#[test]
fn defect_real_stale_watchdog_trip_undoes_a_fresh_open_stress() {
    // Probabilistic version on the real code; the window is a few nanoseconds, so a pass proves nothing.
    let f = Arc::new(Focus::new());
    let bar = Arc::new(Barrier::new(2));
    let (f2, b2) = (f.clone(), bar.clone());
    const N: u32 = 5_000;
    let t = std::thread::spawn(move || {
        for _ in 0..N {
            b2.wait();
            let _ = f2.owner(10_000);
            b2.wait();
        }
    });
    let mut lost = 0;
    for _ in 0..N {
        f.close();
        f.open(0);
        bar.wait();
        f.open(10_000);
        bar.wait();
        if f.owner(10_001) != Owner::Studio {
            lost += 1;
        }
    }
    t.join().unwrap();
    assert_eq!(lost, 0, "{lost} fresh opens undone");
}

#[test]
fn guard_kill_then_racing_open_still_yields_game() {
    // open() may store owner=1 after kill(), but owner() checks `dead`: verdicts stay Pass.
    for _ in 0..200 {
        let f = Arc::new(Focus::new());
        let f2 = f.clone();
        let t = std::thread::spawn(move || {
            f2.open(5);
        });
        f.kill();
        t.join().unwrap();
        for c in [Call::AsyncKeyState, Call::SetCursorPos, Call::RawInputMouse] {
            assert_eq!(f.verdict(c, 6), Verdict::Pass);
        }
        assert!(!f.open(7));
    }
}

#[test]
fn guard_clock_going_backwards_does_not_trip_or_panic() {
    let f = Focus::new();
    f.open(10_000);
    assert_eq!(f.owner(9_500), Owner::Studio); // 500 ms skew tolerated
    assert_eq!(f.owner(u64::MAX), Owner::Game); // far future trips, no overflow
    f.open(u64::MAX - 1);
    f.heartbeat(u64::MAX);
    let _ = f.owner(0);
}

#[test]
fn defect_heartbeat_from_the_future_disables_the_watchdog_forever() {
    // A heartbeat stamped from a clock that is ahead (other base, u32 tick wrap extended wrongly, thread skew)
    // makes saturating_sub return 0 until the reader clock catches up: a hung UI is never detected.
    let f = Focus::new();
    f.open(1_000_000_000_000);
    assert_eq!(f.owner(1_000), Owner::Game, "UI silent while the clock reads far earlier than the stamp");
}

#[test]
fn guard_verdict_is_total_and_pass_when_game_owns() {
    let all = [
        Call::AsyncKeyState, Call::KeyState, Call::KeyboardState, Call::RawInputMouse, Call::RawInputKeyboard,
        Call::XInputState, Call::SdlGamepadButton, Call::SdlGamepadAxis, Call::ClipCursor { clear: true },
        Call::ClipCursor { clear: false }, Call::SetCursorPos, Call::ShowCursor, Call::GetCursorPos,
    ];
    let f = Focus::new();
    for c in all {
        assert_eq!(f.verdict(c, 0), Verdict::Pass);
        assert_eq!(f.verdict(c, u64::MAX), Verdict::Pass);
    }
    f.open(0);
    f.set_window_active(false);
    for c in all {
        assert_eq!(f.verdict(c, 1), Verdict::Pass);
    }
    f.set_window_active(true);
    f.heartbeat(1);
    // late heartbeat after trip must not reopen
    assert_eq!(f.owner(WATCHDOG_MS + 5), Owner::Game);
    f.heartbeat(WATCHDOG_MS + 5);
    assert_eq!(f.owner(WATCHDOG_MS + 6), Owner::Game);
}

// ---------------------------------------------------------------------------------------------------
// 4. cursor.rs
// ---------------------------------------------------------------------------------------------------
#[test]
fn defect_zero_size_pointer_panics_on_motion() {
    // f32::clamp(0.0, w - 1.0) with w == 0 has min > max: panics. A minimised window reports a 0x0 backbuffer.
    let r = catch_unwind(|| {
        let mut p = Pointer::new(0, 0);
        p.activate();
        p.motion(1, 1);
    });
    assert!(r.is_ok(), "clamp(0, -1) panic");
}

#[test]
fn defect_resize_to_zero_then_motion_panics_and_loses_relative_position() {
    let r = catch_unwind(|| {
        let mut p = Pointer::new(1000, 500);
        p.activate();
        p.motion(250, 0);
        p.resize(0, 0);
        p.motion(1, 1);
    });
    assert!(r.is_ok(), "panic after resize(0,0)");
    let mut p = Pointer::new(1000, 500);
    p.activate();
    p.motion(250, 0);
    p.resize(0, 0);
    p.resize(1000, 500);
    assert_eq!(p.position(), (750.0, 250.0), "relative position lost across a minimise/restore");
}

#[test]
fn guard_one_pixel_canvas_and_nan_free_clamp() {
    let mut p = Pointer::new(1, 1);
    p.activate();
    p.motion(i32::MAX, i32::MIN);
    assert_eq!(p.position(), (0.0, 0.0));
}

#[test]
fn defect_nan_speed_poisons_the_pointer() {
    let mut p = Pointer::new(100, 100);
    p.activate();
    p.speed = f32::NAN;
    p.motion(1, 1);
    p.speed = 1.0;
    p.motion(1, 1);
    let (x, y) = p.position();
    assert!(x.is_finite() && y.is_finite(), "pointer stuck at NaN: {x} {y}");
}
