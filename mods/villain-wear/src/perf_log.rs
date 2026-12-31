//! Lean in-title measurements, written as summary lines to `villain-wear.log` so real runs can be compared with the
//! offline `menu_bench`. One line per start-up milestone, per menu session, and per 30 s window while the menu is
//! closed; nothing is logged per frame. Config key `perf_log = on|off` (default on).
//!
//! Cost: the UI thread records into fixed arrays (no allocation per frame); the title's frame hook does one atomic
//! swap and one atomic add per frame and never takes a lock. Percentiles come from a fixed log-spaced histogram
//! (about 2 % resolution), the maximum is exact.
//!
//! Line formats (times in ms, memory in MiB):
//!   perf startup catalog_ms=N init_ms=N          (since attach; init = the UI's App and presenter built)
//!   perf startup first_ui_frame_ms=N             (since attach; the first menu frame ever drawn)
//!   perf session=K first=0|1 open_latency_ms=N open_ms=N ui_frames=N ui_ms[p50=N p95=N p99=N max=N]
//!        title_frames=N title_ms[p50=N p95=N p99=N max=N] rss_mib=A->B cpu_ms=N cpu_pct=N
//!   perf closed_window secs=N title_frames=N title_ms[p50=N p95=N p99=N max=N]

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::log;

/// Sub-bucket bits: 32 buckets per power of two.
const SUB_BITS: u32 = 5;
const SUB: u32 = 1 << SUB_BITS;
/// Values below `SUB` are exact; above, 32 buckets per octave up to 2^32.
const BUCKETS: usize = (SUB as usize) * (33 - SUB_BITS as usize);

/// Histogram bucket of a value (microseconds).
fn bucket_of(v: u32) -> usize {
    if v < SUB {
        return v as usize;
    }
    let e = 31 - v.leading_zeros(); // floor(log2 v), >= SUB_BITS
    let mant = (v >> (e - SUB_BITS)) & (SUB - 1);
    (SUB + (e - SUB_BITS) * SUB + mant) as usize
}

/// The middle of a bucket's value range.
fn bucket_mid(i: usize) -> u32 {
    let i = i as u32;
    if i < SUB {
        return i;
    }
    let e = (i - SUB) / SUB + SUB_BITS;
    let mant = (i - SUB) % SUB;
    let lo = (SUB + mant) as u64 * (1u64 << (e - SUB_BITS));
    let width = 1u64 << (e - SUB_BITS);
    (lo + width / 2).min(u64::from(u32::MAX)) as u32
}

/// Count, percentiles and maximum of the values recorded (microseconds).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub n: u64,
    pub p50: u32,
    pub p95: u32,
    pub p99: u32,
    pub max: u32,
}

/// A fixed-size, lock-free latency histogram (microseconds).
pub struct Hist {
    buckets: [AtomicU32; BUCKETS],
    n: AtomicU64,
    max: AtomicU32,
}

impl Hist {
    pub const fn new() -> Hist {
        const Z: AtomicU32 = AtomicU32::new(0);
        Hist { buckets: [Z; BUCKETS], n: AtomicU64::new(0), max: AtomicU32::new(0) }
    }

    pub fn record(&self, us: u64) {
        let v = us.min(u64::from(u32::MAX)) as u32;
        self.buckets[bucket_of(v)].fetch_add(1, Relaxed);
        self.n.fetch_add(1, Relaxed);
        self.max.fetch_max(v, Relaxed);
    }

    pub fn reset(&self) {
        for b in &self.buckets {
            b.store(0, Relaxed);
        }
        self.n.store(0, Relaxed);
        self.max.store(0, Relaxed);
    }

    pub fn summary(&self) -> Summary {
        let counts: Vec<u32> = self.buckets.iter().map(|b| b.load(Relaxed)).collect();
        let n: u64 = counts.iter().map(|&c| u64::from(c)).sum();
        let max = self.max.load(Relaxed);
        if n == 0 {
            return Summary::default();
        }
        let at = |p: u64| -> u32 {
            let rank = (n * p).div_ceil(100).max(1);
            let mut seen = 0u64;
            for (i, &c) in counts.iter().enumerate() {
                seen += u64::from(c);
                if seen >= rank {
                    return bucket_mid(i).min(max);
                }
            }
            max
        };
        Summary { n, p50: at(50), p95: at(95), p99: at(99), max }
    }
}

impl Default for Hist {
    fn default() -> Self {
        Hist::new()
    }
}

/// `p50=9.80 p95=15.20 p99=22.00 max=30.10` (ms), or `-` with no samples.
fn stats_text(s: &Summary) -> String {
    if s.n == 0 {
        return "-".to_owned();
    }
    let ms = |us: u32| f64::from(us) / 1000.0;
    format!("p50={:.2} p95={:.2} p99={:.2} max={:.2}", ms(s.p50), ms(s.p95), ms(s.p99), ms(s.max))
}

/// `perf_log = off` turns the lines off; anything else (also no key) leaves them on.
pub fn parse_enabled(cfg: &str) -> bool {
    let mut on = true;
    for line in cfg.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = line.split_once('=') else { continue };
        if k.trim().eq_ignore_ascii_case("perf_log") {
            on = !v.trim().eq_ignore_ascii_case("off");
        }
    }
    on
}

/// CPU use as a percentage of one core over the wall time (0 when no time passed).
fn cpu_pct(cpu_us: u64, wall_us: u64) -> f64 {
    if wall_us == 0 { 0.0 } else { cpu_us as f64 * 100.0 / wall_us as f64 }
}

static ENABLED: AtomicBool = AtomicBool::new(true);
static EPOCH: OnceLock<Instant> = OnceLock::new();
/// Microseconds since attach at each milestone (0: not reached).
static CATALOG_US: AtomicU64 = AtomicU64::new(0);
static INIT_US: AtomicU64 = AtomicU64::new(0);
static FIRST_FRAME_US: AtomicU64 = AtomicU64::new(0);
/// The menu is open (routes the title's frame intervals).
static OPEN: AtomicBool = AtomicBool::new(false);
static LAST_TITLE_NS: AtomicU64 = AtomicU64::new(0);
static UI: Hist = Hist::new();
static TITLE_OPEN: Hist = Hist::new();
static TITLE_CLOSED: Hist = Hist::new();

/// How long the menu stays closed before one window line is written.
const CLOSED_WINDOW: Duration = Duration::from_secs(30);

struct Active {
    start: Instant,
    first: bool,
    latency: Option<Duration>,
    rss0: Option<u64>,
    cpu0: Option<u64>,
}

struct Session {
    count: u32,
    request: Option<Instant>,
    active: Option<Active>,
    window: Option<Instant>,
}

static SESSION: Mutex<Session> = Mutex::new(Session { count: 0, request: None, active: None, window: None });

fn epoch() -> Instant {
    *EPOCH.get_or_init(Instant::now)
}

fn since_attach_us() -> u64 {
    (epoch().elapsed().as_micros() as u64).max(1)
}

fn enabled() -> bool {
    ENABLED.load(Relaxed)
}

/// The mod attached: the start-up milestones count from here.
pub fn attach() {
    let _ = epoch();
}

/// Reads `perf_log` from the render config.
pub fn configure(cfg: &str) {
    ENABLED.store(parse_enabled(cfg), Relaxed);
}

/// The catalog and data tables are loaded.
pub fn mark_catalog() {
    CATALOG_US.compare_exchange(0, since_attach_us(), Relaxed, Relaxed).ok();
}

/// The UI's App and presenter are built; writes the start-up line.
pub fn mark_init() {
    if INIT_US.compare_exchange(0, since_attach_us(), Relaxed, Relaxed).is_err() || !enabled() {
        return;
    }
    let ms = |a: &AtomicU64| match a.load(Relaxed) {
        0 => "n/a".to_owned(),
        us => format!("{:.1}", us as f64 / 1000.0),
    };
    log(&format!("perf startup catalog_ms={} init_ms={}", ms(&CATALOG_US), ms(&INIT_US)));
}

/// The title's frame hook, once per entry (`now_ns` on a monotonic clock). Lock-free; ignores overlapping entries.
pub fn title_frame(now_ns: u64) {
    if !enabled() {
        return;
    }
    let prev = LAST_TITLE_NS.swap(now_ns, Relaxed);
    if prev == 0 || now_ns <= prev {
        return;
    }
    let h = if OPEN.load(Relaxed) { &TITLE_OPEN } else { &TITLE_CLOSED };
    h.record((now_ns - prev) / 1000);
}

/// UI thread: the open key was handled and the menu is about to open.
pub fn open_requested() {
    if let Ok(mut s) = SESSION.try_lock() {
        s.request = Some(Instant::now());
    }
}

/// UI thread: the menu opened. Starts a session.
pub fn opened() {
    if !enabled() {
        return;
    }
    let Ok(mut s) = SESSION.try_lock() else { return };
    flush_closed_window(&mut s);
    UI.reset();
    TITLE_OPEN.reset();
    OPEN.store(true, Relaxed);
    s.count += 1;
    let first = s.count == 1;
    let start = s.request.take().unwrap_or_else(Instant::now);
    s.active = Some(Active { start, first, latency: None, rss0: crate::platform::rss_bytes(), cpu0: crate::platform::cpu_time_us() });
}

/// UI thread: one menu frame was built (`build_us` = update + draw); `published` when a canvas went to the renderer.
pub fn ui_frame(build_us: u32, published: bool) {
    if !enabled() {
        return;
    }
    UI.record(u64::from(build_us));
    if published {
        if FIRST_FRAME_US.compare_exchange(0, since_attach_us(), Relaxed, Relaxed).is_ok() {
            log(&format!("perf startup first_ui_frame_ms={:.1}", FIRST_FRAME_US.load(Relaxed) as f64 / 1000.0));
        }
        if let Ok(mut s) = SESSION.try_lock() {
            if let Some(a) = s.active.as_mut() {
                if a.latency.is_none() {
                    a.latency = Some(a.start.elapsed());
                }
            }
        }
    }
}

/// UI thread, once per tick before the pause: ends the session when the menu is closed; writes a closed-menu window
/// line every 30 s.
pub fn observe(open: bool) {
    if !enabled() {
        return;
    }
    let Ok(mut s) = SESSION.try_lock() else { return };
    if open {
        return;
    }
    if let Some(a) = s.active.take() {
        OPEN.store(false, Relaxed);
        let wall = a.start.elapsed();
        let ui = UI.summary();
        let title = TITLE_OPEN.summary();
        let rss1 = crate::platform::rss_bytes();
        let cpu_us = match (a.cpu0, crate::platform::cpu_time_us()) {
            (Some(c0), Some(c1)) => Some(c1.saturating_sub(c0)),
            _ => None,
        };
        let mib = |b: Option<u64>| b.map_or("n/a".to_owned(), |b| format!("{:.1}", b as f64 / 1_048_576.0));
        log(&format!(
            "perf session={} first={} open_latency_ms={} open_ms={} ui_frames={} ui_ms[{}] title_frames={} title_ms[{}] rss_mib={}->{} cpu_ms={} cpu_pct={}",
            s.count,
            u8::from(a.first),
            a.latency.map_or("n/a".to_owned(), |d| format!("{:.1}", d.as_secs_f64() * 1000.0)),
            wall.as_millis(),
            ui.n,
            stats_text(&ui),
            title.n,
            stats_text(&title),
            mib(a.rss0),
            mib(rss1),
            cpu_us.map_or("n/a".to_owned(), |c| format!("{:.0}", c as f64 / 1000.0)),
            cpu_us.map_or("n/a".to_owned(), |c| format!("{:.1}", cpu_pct(c, wall.as_micros() as u64))),
        ));
        TITLE_CLOSED.reset();
        s.window = Some(Instant::now());
        return;
    }
    match s.window {
        None => s.window = Some(Instant::now()),
        Some(w) if w.elapsed() >= CLOSED_WINDOW => flush_closed_window(&mut s),
        Some(_) => {}
    }
}

/// Writes the title's frame intervals gathered while the menu was closed, then starts the next window.
fn flush_closed_window(s: &mut Session) {
    let Some(w) = s.window else { return };
    let t = TITLE_CLOSED.summary();
    if t.n > 0 {
        log(&format!("perf closed_window secs={:.1} title_frames={} title_ms[{}]", w.elapsed().as_secs_f64(), t.n, stats_text(&t)));
    }
    TITLE_CLOSED.reset();
    s.window = Some(Instant::now());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_values_are_exact_and_buckets_are_monotonic() {
        for v in 0..SUB {
            assert_eq!(bucket_of(v), v as usize);
            assert_eq!(bucket_mid(v as usize), v);
        }
        let mut last = 0;
        for v in (0u32..200_000).chain([u32::MAX - 1, u32::MAX]) {
            let b = bucket_of(v);
            assert!(b >= last && b < BUCKETS, "v={v} b={b}");
            last = b;
        }
    }

    #[test]
    fn bucket_mid_is_within_two_percent() {
        for v in [40u32, 100, 999, 1000, 16_667, 33_333, 250_000, 5_000_000, u32::MAX] {
            let m = f64::from(bucket_mid(bucket_of(v)));
            assert!((m - f64::from(v)).abs() / f64::from(v) < 0.02, "v={v} mid={m}");
        }
    }

    #[test]
    fn percentiles_of_one_to_a_hundred() {
        let h = Hist::new();
        for v in 1..=100u64 {
            h.record(v);
        }
        let s = h.summary();
        assert_eq!(s.n, 100);
        assert_eq!(s.max, 100);
        // 1..=100 us: 50 and 95 and 99 within one bucket (about 2 %) of the exact nearest-rank values
        assert!((i64::from(s.p50) - 50).abs() <= 1, "{s:?}");
        assert!((i64::from(s.p95) - 95).abs() <= 2, "{s:?}");
        assert!((i64::from(s.p99) - 99).abs() <= 2, "{s:?}");
    }

    #[test]
    fn one_outlier_shows_in_max_and_p99_only() {
        let h = Hist::new();
        for _ in 0..990 {
            h.record(16_000);
        }
        for _ in 0..10 {
            h.record(200_000);
        }
        h.record(1_234_567);
        let s = h.summary();
        assert_eq!(s.max, 1_234_567);
        assert!((i64::from(s.p50) - 16_000).abs() < 400);
        assert!((i64::from(s.p95) - 16_000).abs() < 400);
        assert!(s.p99 >= 16_000);
    }

    #[test]
    fn empty_and_reset() {
        let h = Hist::new();
        assert_eq!(h.summary(), Summary::default());
        assert_eq!(stats_text(&h.summary()), "-");
        h.record(5);
        h.reset();
        assert_eq!(h.summary().n, 0);
        h.record(u64::MAX);
        assert_eq!(h.summary().max, u32::MAX);
    }

    #[test]
    fn stats_text_in_ms() {
        let s = Summary { n: 3, p50: 9_800, p95: 15_200, p99: 22_000, max: 30_100 };
        assert_eq!(stats_text(&s), "p50=9.80 p95=15.20 p99=22.00 max=30.10");
    }

    #[test]
    fn config_key_defaults_on() {
        assert!(parse_enabled(""));
        assert!(parse_enabled("frame_hook = on\n"));
        assert!(!parse_enabled("perf_log = off"));
        assert!(!parse_enabled("# c\nPerf_Log=OFF # no\n"));
        assert!(parse_enabled("perf_log = on"));
        assert!(parse_enabled("# perf_log = off"));
    }

    #[test]
    fn cpu_percent() {
        assert_eq!(cpu_pct(500, 1000), 50.0);
        assert_eq!(cpu_pct(5, 0), 0.0);
    }
}
