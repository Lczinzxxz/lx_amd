//! (Test, `PENGVIN_CARD_TIMES=<file>`) What the card spends its time on, by program, on a system without the
//! profiler: a clock stamp before and after each call the marks (`marks.rs`) go around. Every 20 s a window opens,
//! takes 480,000 calls (tens of frames) and closes; its sums are added to the file.
//!
//! Calls overlap on the card, so a call gets only the time from the end of everything that ended before it to
//! its own end. Work no mark goes around (barriers, structure builds, the upscaler) falls to the call after it, or
//! to "gap" where that call began later. Grouped dispatches are recorded one by one while this is on, as with
//! `dev.marks`.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use super::backend::{self, VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT, VkBackend, VkCommandBuffer, VkQueryPool};
use super::marks::Kind;
use crate::vk::ffi;

const CALLS: u64 = 480_000;
const EVERY: Duration = Duration::from_secs(20);

struct Call {
    programs: AtomicU64,
    /// Kind, 1 for a call that was recorded.
    what: AtomicU64,
}

struct Live {
    vk: &'static VkBackend,
    pool: VkQueryPool,
    calls: Box<[Call]>,
    next: AtomicU64,
}

static OPEN: AtomicBool = AtomicBool::new(false);
static LIVE: OnceLock<Option<Live>> = OnceLock::new();
static PROGRAMS: Mutex<Option<HashSet<(u32, u64)>>> = Mutex::new(None);

fn file() -> Option<&'static std::path::PathBuf> {
    static FILE: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    FILE.get_or_init(|| std::env::var_os("PENGVIN_CARD_TIMES").map(Into::into)).as_ref()
}

#[inline]
pub(crate) fn on() -> bool {
    file().is_some()
}

/// Notes which shader file (`hash`, as in the title's archives) a program is, so its name can be looked up.
pub(crate) fn note_program(id: u32, hash: u64) {
    if on() && hash != 0 {
        PROGRAMS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert((id, hash));
    }
}

fn live() -> Option<&'static Live> {
    static STARTED: std::sync::Once = std::sync::Once::new();
    let live = LIVE
        .get_or_init(|| {
            let vk = backend::get()?;
            let pool = vk.create_query_pool(ffi::VK_QUERY_TYPE_TIMESTAMP, 2 * CALLS as u32, 0)?;
            let calls = (0..CALLS).map(|_| Call { programs: AtomicU64::new(0), what: AtomicU64::new(0) }).collect();
            Some(Live { vk, pool, calls, next: AtomicU64::new(CALLS) })
        })
        .as_ref()?;
    STARTED.call_once(|| {
        if let Err(why) = std::thread::Builder::new().name("card-times".into()).spawn(move || run(live)) {
            tracing::error!(%why, "card times: no thread");
        }
    });
    Some(live)
}

fn run(live: &'static Live) {
    loop {
        std::thread::sleep(EVERY);
        for call in &live.calls {
            call.what.store(0, Relaxed);
        }
        live.vk.reset_query_pool(live.pool, 2 * CALLS as u32);
        live.next.store(0, Relaxed);
        let (from, first) = (std::time::Instant::now(), crate::frame::current());
        OPEN.store(true, std::sync::atomic::Ordering::Release);
        while live.next.load(Relaxed) < CALLS && from.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(2));
        }
        OPEN.store(false, std::sync::atomic::Ordering::Release);
        let (frames, took) = (crate::frame::current().saturating_sub(first), from.elapsed());
        // what is recorded but not yet run on the card gets its time.
        std::thread::sleep(Duration::from_secs(2));
        if let Err(why) = report(live, frames, took) {
            tracing::error!(%why, "card times: not written");
        }
    }
}

fn report(live: &Live, frames: u64, took: Duration) -> Result<(), String> {
    let count = live.next.load(Relaxed).min(CALLS) as usize;
    if count == 0 {
        return Ok(());
    }
    // per stamp: the value, and whether it was written.
    let mut raw = vec![0u64; 4 * count];
    // SAFETY: `raw` holds two words for each of the `2 * count` stamps of a pool of `2 * CALLS`.
    unsafe {
        (live.vk.ctx.dev.get_query_pool_results)(
            live.vk.device,
            live.pool,
            0,
            2 * count as u32,
            size_of_val(raw.as_slice()),
            raw.as_mut_ptr().cast(),
            16,
            ffi::VK_QUERY_RESULT_64_BIT | ffi::VK_QUERY_RESULT_WITH_AVAILABILITY_BIT,
        )
    };
    let mut calls: Vec<(u64, u64, usize)> = raw
        .chunks_exact(4)
        .enumerate()
        .filter(|(i, s)| s[1] != 0 && s[3] != 0 && s[2] >= s[0] && live.calls[*i].what.load(Relaxed) != 0)
        .map(|(i, s)| (s[2], s[0], i))
        .collect();
    calls.sort_unstable();
    let ms = f64::from(live.vk.ctx.properties.limits.timestamp_period) / 1e6;
    let mut sums: HashMap<(u64, u64), (f64, u64, f64)> = HashMap::new();
    let (mut until, mut gap) = (calls.first().map_or(0, |c| c.1), 0.0);
    let start = until;
    for &(end, begin, i) in &calls {
        if begin > until {
            gap += (begin - until) as f64 * ms;
        }
        let own = end.saturating_sub(begin.max(until)) as f64 * ms;
        until = until.max(end);
        let call = &live.calls[i];
        let sum = sums.entry((call.programs.load(Relaxed), call.what.load(Relaxed))).or_default();
        *sum = (sum.0 + own, sum.1 + 1, sum.2 + (end - begin) as f64 * ms);
    }
    let mut rows: Vec<_> = sums.into_iter().collect();
    rows.sort_by(|a, b| b.1.0.total_cmp(&a.1.0));
    let per = 1.0 / frames.max(1) as f64;
    let mut out = format!(
        "window frames {frames} seconds {:.3} calls {count} stamped {} card_ms {:.3} gap_ms {:.3}\n",
        took.as_secs_f64(),
        calls.len(),
        (until - start) as f64 * ms * per,
        gap * per
    );
    for ((programs, what), (own, n, whole)) in rows {
        let _ = writeln!(
            out,
            "row {:.4} {:.4} {:.2} {} {:08x} {:08x} {}",
            own * per,
            whole * per,
            n as f64 * per,
            what % 16 - 1,
            programs as u32,
            (programs >> 32) as u32,
            ["-", "card", "ram"][(what / 16) as usize % 3]
        );
    }
    if let Some(programs) = PROGRAMS.lock().unwrap_or_else(|e| e.into_inner()).take() {
        for (id, hash) in programs {
            let _ = writeln!(out, "program {id:08x} {hash:016x}");
        }
    }
    let path = file().ok_or("no file")?;
    // the first calls of the window one by one, microseconds from its start: `path`.calls, of the last window.
    let mut each = String::new();
    for &(end, begin, i) in calls.iter().take(40_000) {
        let (programs, at) = (live.calls[i].programs.load(Relaxed), |t: u64| t.saturating_sub(start) as f64 * ms * 1e3);
        let _ = writeln!(each, "{:.2} {:.2} {} {:08x} {:08x}", at(begin), at(end), live.calls[i].what.load(Relaxed) % 16 - 1, programs as u32, (programs >> 32) as u32);
    }
    let _ = std::fs::write(path.with_extension("calls"), each);
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut f| f.write_all(out.as_bytes()))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// The stamp before a call; what [`end`] takes, 0 while no window is open.
pub(crate) fn begin(cmd: VkCommandBuffer, programs: [u32; 4], kind: Kind, args: u64) -> u64 {
    let Some(live) = live() else { return 0 };
    if !OPEN.load(std::sync::atomic::Ordering::Acquire) {
        return 0;
    }
    let at = live.next.fetch_add(1, Relaxed);
    let Some(call) = live.calls.get(at as usize) else { return 0 };
    call.programs.store(u64::from(programs[0]) | u64::from(programs[1]) << 32, Relaxed);
    // where the call's indirect arguments lie: 1 card memory, 2 RAM.
    let place = match if args == 0 { 0 } else { crate::vk::arena::place_of(args) } {
        0 => 0,
        1..=4 => 1,
        _ => 2,
    };
    call.what.store(kind as u64 + 1 + 16 * place, Relaxed);
    live.vk.write_timestamp(cmd, VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT, live.pool, 2 * at as u32);
    at + 1
}

pub(crate) fn end(cmd: VkCommandBuffer, id: u64) {
    if let (Some(at), Some(live)) = (id.checked_sub(1), live()) {
        live.vk.write_timestamp(cmd, VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, live.pool, 2 * at as u32 + 1);
    }
}
