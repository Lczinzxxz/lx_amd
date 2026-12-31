//! Offline card-picture benchmark on synthetic cards (not shipped).
//! usage: cargo run --release --example image_bench [-- --hash]
//! Times the cache-miss path of `capture_cache` (sha256 check, blob decode, cut-out softening) per card for a BC1 blob and
//! a WebP blob, and a 2048-card cache fill; prints `metric<TAB>value` lines (wall ms p50/p95/p99, allocations, peak heap).
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

use cac_ui::capture_cache::{decode_blob, encode_blob, sha256::sha256, soften_cutout, BLOB_MAGIC};

struct Counting;
static COUNT: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        COUNT.fetch_add(1, Relaxed);
        BYTES.fetch_add(l.size(), Relaxed);
        let live = LIVE.fetch_add(l.size(), Relaxed) + l.size();
        PEAK.fetch_max(live, Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        COUNT.fetch_add(1, Relaxed);
        if n > l.size() {
            BYTES.fetch_add(n - l.size(), Relaxed);
        }
        let live = LIVE.fetch_add(n, Relaxed) + n - l.size();
        LIVE.fetch_sub(l.size(), Relaxed);
        PEAK.fetch_max(live, Relaxed);
        unsafe { System.realloc(p, l, n) }
    }
}
#[global_allocator]
static A: Counting = Counting;

/// A cut-out figure on a transparent ground: shaded body ellipse, head, and noise texture.
fn synth(w: u32, h: u32, seed: u32) -> Vec<u8> {
    let mut px = vec![0u8; (w * h * 4) as usize];
    let mut s = seed.wrapping_mul(2654435761).wrapping_add(1);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = ((x as f32 / w as f32 - 0.5) * 2.0, (y as f32 / h as f32 - 0.5) * 2.0);
            let body = (fx * fx) / 0.35 + (fy - 0.25) * (fy - 0.25) / 0.45 < 1.0;
            let head = fx * fx / 0.05 + (fy + 0.6) * (fy + 0.6) / 0.06 < 1.0;
            if body || head {
                s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                let n = (s >> 28) as u8;
                let i = ((y * w + x) * 4) as usize;
                px[i] = (60.0 + 120.0 * (fx * 0.5 + 0.5)) as u8 + n;
                px[i + 1] = (40.0 + 150.0 * (fy * 0.5 + 0.5)) as u8 + n;
                px[i + 2] = (90 + (seed % 100)) as u8 + n;
                px[i + 3] = 255;
            }
        }
    }
    px
}

fn webp_blob(w: u32, h: u32, px: &[u8]) -> Vec<u8> {
    let mut f = Vec::new();
    image_webp::WebPEncoder::new(&mut f).encode(px, w, h, image_webp::ColorType::Rgba8).unwrap();
    let mut b = b"VWW1".to_vec();
    b.extend_from_slice(&(w as u16).to_le_bytes());
    b.extend_from_slice(&(h as u16).to_le_bytes());
    b.extend_from_slice(&f);
    b
}

/// What `capture_cache` does on a cache miss, from the blob bytes to the pixels the card draws.
fn miss(b: &[u8]) -> Vec<u8> {
    let _ = sha256(b);
    let (w, h, mut px) = decode_blob(b).unwrap();
    if &b[..4] == BLOB_MAGIC {
        soften_cutout(w, h, &mut px);
    }
    px
}

fn measure(name: &str, reps: usize, mut f: impl FnMut(usize)) {
    let (c0, b0) = (COUNT.load(Relaxed), BYTES.load(Relaxed));
    PEAK.store(LIVE.load(Relaxed), Relaxed);
    let live0 = LIVE.load(Relaxed);
    let mut each = Vec::with_capacity(reps);
    for i in 0..reps {
        let t = Instant::now();
        f(i);
        each.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    let (c1, b1) = (COUNT.load(Relaxed), BYTES.load(Relaxed));
    each.sort_by(f64::total_cmp);
    let q = |p: f64| each[((each.len() - 1) as f64 * p).round() as usize];
    println!("{name}.p50_ms\t{:.4}\n{name}.p95_ms\t{:.4}\n{name}.p99_ms\t{:.4}", q(0.50), q(0.95), q(0.99));
    println!("{name}.allocs\t{}", (c1 - c0) / reps);
    println!("{name}.alloc_kib\t{:.1}", (b1 - b0) as f64 / 1024.0 / reps as f64);
    println!("{name}.peak_extra_kib\t{:.1}", PEAK.load(Relaxed).saturating_sub(live0) as f64 / 1024.0);
}

fn main() {
    let n = 64usize;
    let (w, h) = (192u32, 240u32);
    let cards: Vec<Vec<u8>> = (0..n as u32).map(|i| synth(w, h, i)).collect();
    let bc1: Vec<Vec<u8>> = cards.iter().map(|c| encode_blob(w, h, c).unwrap()).collect();
    let webp: Vec<Vec<u8>> = cards.iter().map(|c| webp_blob(w, h, c)).collect();
    if std::env::args().any(|a| a == "--hash") {
        let mut h64 = 0xcbf29ce484222325u64;
        for b in bc1.iter().chain(&webp) {
            for c in miss(b).chunks(8) {
                for &x in c {
                    h64 = (h64 ^ x as u64).wrapping_mul(0x100000001b3);
                }
            }
        }
        println!("pixel_hash\t{h64:016x}");
    }
    measure("sha256_only", 400, |i| {
        std::hint::black_box(sha256(&webp[i % n]));
    });
    measure("miss_bc1", 400, |i| {
        std::hint::black_box(miss(&bc1[i % n]));
    });
    measure("miss_webp", 400, |i| {
        std::hint::black_box(miss(&webp[i % n]));
    });
    // a full cache: 2048 decoded cards held at once (the reader's LRU bound)
    let live0 = LIVE.load(Relaxed);
    let mut held = Vec::new();
    measure("fill_2048", 2048, |i| {
        let px: std::sync::Arc<[u8]> = std::sync::Arc::from(miss(&bc1[i % n]));
        held.push(px);
    });
    println!("fill_2048.held_kib\t{:.1}", LIVE.load(Relaxed).saturating_sub(live0) as f64 / 1024.0);
}
