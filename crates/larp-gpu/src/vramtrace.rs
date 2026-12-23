//! `LARP_VRAM_TRACE=1`: where the card's memory lies, for the shop and editor
//! overflows. Diagnostics only: nothing is allocated, freed or placed
//! differently. The idea is from `larp` ef7e1b51 (`vramtrace.rs`); what is
//! traced here is this layer's own account, so that no driver call is
//! serialized or timed differently.
//!
//! About every five seconds (each frame line) one short probe line: the card's and the shared
//! memory's use, the PC's free RAM and commit, how busy the card was with our queues, the
//! pressure's level and compaction. Once a minute, and in two dumps around a visit of the camera to a
//! director other than the gameplay one (shops, the character editor: when it
//! enters, and [`AFTER_S`] s after it left):
//! - the placed buffers' heaps by kind: held, live and free bytes, empty ones;
//! - the free space of the card's heaps by what pins them: ray tracing,
//!   geometry, both, other pools, nothing (with the streamed textures' free
//!   space it makes `free_in_layer_heaps_mb`);
//! - the PC's memory shared with the card against what the layer holds there,
//!   the card's use against the layer's pools, and the queues of objects
//!   waiting to be released.
//!
//! A dump also lists every card heap with the pools that live in it.
//!
//! Off (the default) a placed piece costs one load of a set flag.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::Instant;

use crate::hostmem::{POOLS, Place, Pool};

const POOL_COUNT: usize = POOLS.len();
/// The heap kinds of `crate::heaps::Kind`, by number.
const KINDS: [&str; 8] = ["Card", "Upload", "ReadBack", "Shared", "CardTiles", "CardBrief", "CardTilesFixed", "CardGeometryTiles"];
/// The kinds whose heaps lie in the card's memory.
const CARD_KINDS: [usize; 5] = [0, 4, 5, 6, 7];
/// Seconds between two lines.
const EVERY_S: f64 = 60.0;
/// Seconds after the camera left for the second dump.
const AFTER_S: f64 = 60.0;
/// Least seconds between two dumps of the camera entering.
const ENTER_APART_S: f64 = 10.0;

/// Whether `LARP_VRAM_TRACE` asks for the trace.
pub(crate) fn on() -> bool {
    static ON: LazyLock<bool> = LazyLock::new(|| asked(std::env::var("LARP_VRAM_TRACE").ok().as_deref()));
    *ON
}

fn asked(value: Option<&str>) -> bool {
    value.map(str::trim).is_some_and(|v| {
        v == "1" || v.eq_ignore_ascii_case("on") || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes")
    })
}

/// Live bytes by pool of each heap, by (kind, heap number).
type Residents = HashMap<(usize, usize), [u64; POOL_COUNT]>;
static RESIDENTS: LazyLock<Mutex<Residents>> = LazyLock::new(Default::default);

fn residents() -> std::sync::MutexGuard<'static, Residents> {
    RESIDENTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A piece of `len` bytes of heap `number` of `kind` was taken for `pool`.
pub(crate) fn piece_taken(kind: usize, number: usize, pool: Pool, len: u64) {
    if on() {
        residents().entry((kind, number)).or_insert([0; POOL_COUNT])[pool as usize] += len;
    }
}

/// A piece [`piece_taken`] counted is being given back.
pub(crate) fn piece_given(kind: usize, number: usize, pool: Pool, len: u64) {
    if !on() {
        return;
    }
    let mut map = residents();
    if let Some(pools) = map.get_mut(&(kind, number)) {
        pools[pool as usize] = pools[pool as usize].saturating_sub(len);
        if pools.iter().all(|&b| b == 0) {
            map.remove(&(kind, number));
        }
    }
}

static CAMERA: OnceLock<fn() -> Option<bool>> = OnceLock::new();

/// Gives the trace its reading of the camera: `Some(true)` while a director
/// other than the gameplay one (not a cinematic one) renders, `None` where
/// that cannot be told (the last answer holds). Read once a second, only with
/// the trace on.
pub fn camera_probe(probe: fn() -> Option<bool>) {
    let _ = CAMERA.set(probe);
}

/// The camera's reading ([`camera_probe`]) for `crate::relief`; `None` where it cannot be told.
pub(crate) fn camera() -> Option<bool> {
    CAMERA.get().and_then(|probe| probe())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dump {
    Enter,
    After,
}

/// The camera's visits, to say when a dump is due.
#[derive(Default)]
struct Visit {
    inside: bool,
    /// When the camera last left, while the dump after it is due.
    left_at: Option<f64>,
    entered_at: Option<f64>,
}

impl Visit {
    fn step(&mut self, now: f64, inside: Option<bool>) -> Option<Dump> {
        if let Some(inside) = inside
            && inside != self.inside
        {
            self.inside = inside;
            if inside {
                // A return before the dump after is due makes it wait for the next leave.
                self.left_at = None;
                if self.entered_at.is_none_or(|at| now - at >= ENTER_APART_S) {
                    self.entered_at = Some(now);
                    return Some(Dump::Enter);
                }
            } else {
                self.left_at = Some(now);
            }
        }
        if self.left_at.is_some_and(|at| now - at >= AFTER_S) {
            self.left_at = None;
            return Some(Dump::After);
        }
        None
    }
}

/// One heap of placed buffers, as the trace reads it.
#[derive(Debug, Clone)]
struct HeapUse {
    kind: usize,
    number: usize,
    free: u64,
    size: u64,
    pools: [u64; POOL_COUNT],
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct KindUse {
    heaps: u64,
    live: u64,
    free: u64,
    empty: u64,
}

fn by_kind(heaps: &[HeapUse]) -> [KindUse; KINDS.len()] {
    let mut out = [KindUse::default(); KINDS.len()];
    for h in heaps {
        let k = &mut out[h.kind];
        k.heaps += 1;
        k.free += h.free;
        k.live += h.size.saturating_sub(h.free);
        k.empty += u64::from(h.free == h.size);
    }
    out
}

/// What keeps a card heap from going back.
const PINS: [&str; 5] = ["ray tracing (no geometry)", "geometry (no ray tracing)", "ray tracing and geometry", "other pools only", "nothing (empty)"];

fn pin(h: &HeapUse) -> usize {
    let has = |p: Pool| h.pools[p as usize] > 0;
    match (has(Pool::RayTracing), has(Pool::Geometry)) {
        _ if h.free == h.size => 4,
        (true, false) => 0,
        (false, true) => 1,
        (true, true) => 2,
        (false, false) => 3,
    }
}

/// The card heaps' count and free bytes by [`PINS`].
fn split_free(heaps: &[HeapUse]) -> [(u64, u64); 5] {
    let mut out = [(0, 0); 5];
    for h in heaps.iter().filter(|h| CARD_KINDS.contains(&h.kind)) {
        let slot = &mut out[pin(h)];
        slot.0 += 1;
        slot.1 += h.free;
    }
    out
}

fn mb(bytes: u64) -> u64 {
    bytes >> 20
}

/// The pools with bytes in `pools`, as `Name MB`.
fn named(pools: &[u64; POOL_COUNT]) -> String {
    POOLS
        .iter()
        .filter(|&&p| pools[p as usize] > 0)
        .map(|&p| format!("{p:?} {:.1}", pools[p as usize] as f64 / (1u64 << 20) as f64))
        .collect::<Vec<_>>()
        .join(", ")
}

fn read_heaps() -> (u64, Vec<HeapUse>) {
    let (size, held) = crate::heaps::occupancy();
    let map = residents();
    let heaps = held
        .into_iter()
        .map(|(kind, number, free, size)| HeapUse { kind, number, free, size, pools: map.get(&(kind, number)).copied().unwrap_or([0; POOL_COUNT]) })
        .collect();
    (size, heaps)
}

fn line(when: &str, per_heap: bool) {
    let (size, heaps) = read_heaps();
    let account = crate::hostmem::now();
    let groups = crate::host::host().and_then(|h| h.video_memory_groups());

    let kinds = by_kind(&heaps)
        .iter()
        .zip(KINDS)
        .map(|(k, name)| format!("{name} {} heaps, live {}, free {}, {} empty", k.heaps, mb(k.live), mb(k.free), k.empty))
        .collect::<Vec<_>>()
        .join("; ");
    let split = split_free(&heaps)
        .iter()
        .zip(PINS)
        .map(|(&(n, free), name)| format!("{name}: {} in {n} heaps", mb(free)))
        .collect::<Vec<_>>()
        .join(", ");
    let mut live = [0; POOL_COUNT];
    for h in heaps.iter().filter(|h| CARD_KINDS.contains(&h.kind)) {
        for (total, bytes) in live.iter_mut().zip(h.pools) {
            *total += bytes;
        }
    }
    let free = account.free[Place::Card as usize];
    let total = account.total(Place::Card);
    let pools = total.saturating_sub(free);
    let dxgi = groups.map_or_else(
        || "the system reports no figures".to_owned(),
        |[own, shared]| {
            let ours = account.total(Place::Pc);
            format!(
                "card in use {} of a budget of {}: pools {}, free in the layer's heaps {}, in no pool {}; the PC's shared \
                 with the card in use {}: the layer's there {}, outside the layer's {}",
                mb(own[1]),
                mb(own[0]),
                mb(pools),
                mb(free),
                (own[1] as i64 - total as i64) / (1 << 20),
                mb(shared[1]),
                mb(ours),
                (shared[1] as i64 - ours as i64) / (1 << 20),
            )
        },
    );
    let commit = crate::host::system_commit().map_or_else(String::new, |(used, limit)| format!(", system commit {} of {}", mb(used), mb(limit)));
    tracing::info!(
        "vram trace ({when}), MB: heaps of {}: {kinds}; free_in_layer_heaps_mb {} (streamed textures' heaps {}), of the \
         placed buffers' card heaps pinned by {split}; live in them: {}; {dxgi}; objects waiting for release {}, reaper \
         bytes queued {}; process commit {}{commit}",
        mb(size),
        mb(free),
        mb(account.streamed_free),
        named(&live),
        crate::host::retired_waiting(),
        mb(crate::host::reaper_bytes()),
        mb(crate::host::private_bytes()),
    );
    if per_heap {
        let list = heaps
            .iter()
            .filter(|h| CARD_KINDS.contains(&h.kind))
            .map(|h| format!("{}#{} live {} [{}]", KINDS[h.kind], h.number, mb(h.size.saturating_sub(h.free)), named(&h.pools)))
            .collect::<Vec<_>>()
            .join("; ");
        tracing::info!("vram trace ({when}), card heaps, MB: {list}");
    }
}

/// The share of `interval` that `part` is, in percent, at most 100.
fn percent(part: u64, interval: u64) -> u64 {
    if interval == 0 { 0 } else { (u128::from(part) * 100 / u128::from(interval)).min(100) as u64 }
}

/// The probe's line. `card_busy_pct` is the time something of ours was queued on either host
/// queue (waits between the queues count as busy), not the driver's own figure. -1: not known.
fn probe() {
    // Since when the clock's counts run, and the compacted bytes then.
    static LAST: Mutex<Option<(Instant, [u64; 2])>> = Mutex::new(None);
    let now = Instant::now();
    let clock = crate::host::card_clock_take();
    let compacted = crate::rt::compacted_bytes();
    let Some((then, before)) = LAST.lock().unwrap_or_else(|e| e.into_inner()).replace((now, compacted)) else {
        return;
    };
    let us = now.duration_since(then).as_micros() as u64;
    let groups = crate::host::host().and_then(|h| h.video_memory_groups());
    let ram = crate::host::memory_status();
    let of = |v: Option<u64>| v.map_or(-1, |b| mb(b) as i64);
    tracing::info!(
        interval_ms = us / 1000,
        card_used_mb = of(groups.map(|g| g[0][1])),
        card_budget_mb = of(groups.map(|g| g[0][0])),
        shared_used_mb = of(groups.map(|g| g[1][1])),
        free_ram_mb = of(ram.map(|m| m.ullAvailPhys)),
        free_commit_mb = of(ram.map(|m| m.ullAvailPageFile)),
        card_busy_pct = 100 - percent(clock[0], us),
        card_idle_behind_us_pct = percent(clock[1], us),
        waiting_for_card_pct = percent(clock[2], us),
        pressure = crate::cardmem::pressure_level(),
        compacted_from_mb = mb(compacted[0].saturating_sub(before[0])),
        compacted_to_mb = mb(compacted[1].saturating_sub(before[1])),
        ray_tracing_mb = mb(crate::hostmem::card_bytes(Pool::RayTracing)),
        "vram probe"
    );
}

/// Once a second, from the frame line.
pub(crate) fn second() {
    if !on() {
        return;
    }
    probe();
    struct State {
        start: Instant,
        written: f64,
        visit: Visit,
    }
    static STATE: Mutex<Option<State>> = Mutex::new(None);
    let inside = CAMERA.get().and_then(|probe| probe());
    let (minute, dump) = {
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let state = state.get_or_insert_with(|| {
            tracing::info!(camera = CAMERA.get().is_some(), "vram trace: on (LARP_VRAM_TRACE)");
            State { start: Instant::now(), written: 0.0, visit: Visit::default() }
        });
        let now = state.start.elapsed().as_secs_f64();
        let minute = now - state.written >= EVERY_S;
        if minute {
            state.written = now;
        }
        (minute, state.visit.step(now, inside))
    };
    if minute {
        line("minute", false);
    }
    match dump {
        Some(Dump::Enter) => line("camera entered a non-gameplay director", true),
        Some(Dump::After) => line("60 s after the camera left the non-gameplay director", true),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_trace_is_off_unless_asked() {
        assert!(!asked(None));
        for off in ["", "0", "off", "no", "2"] {
            assert!(!asked(Some(off)), "{off}");
        }
        for on in ["1", " on ", "TRUE", "yes"] {
            assert!(asked(Some(on)), "{on}");
        }
    }

    #[test]
    fn the_probes_shares_stay_within_the_interval() {
        assert_eq!(percent(0, 0), 0);
        assert_eq!(percent(1, 4), 25);
        assert_eq!(percent(9, 4), 100);
    }

    #[test]
    fn a_visit_is_dumped_entering_and_a_minute_after_leaving() {
        let mut v = Visit::default();
        assert_eq!(v.step(1.0, Some(false)), None);
        assert_eq!(v.step(2.0, Some(true)), Some(Dump::Enter));
        assert_eq!(v.step(3.0, Some(true)), None);
        assert_eq!(v.step(5.0, Some(false)), None);
        assert_eq!(v.step(64.9, Some(false)), None);
        assert_eq!(v.step(65.0, None), Some(Dump::After));
        assert_eq!(v.step(200.0, Some(false)), None);
    }

    #[test]
    fn a_return_holds_the_dump_after_until_the_camera_leaves_again() {
        let mut v = Visit::default();
        assert_eq!(v.step(0.0, Some(true)), Some(Dump::Enter));
        assert_eq!(v.step(3.0, Some(false)), None);
        // Back at once: no second entering dump so soon.
        assert_eq!(v.step(6.0, Some(true)), None);
        assert_eq!(v.step(90.0, Some(true)), None);
        assert_eq!(v.step(91.0, Some(false)), None);
        assert_eq!(v.step(120.0, Some(true)), Some(Dump::Enter));
        assert_eq!(v.step(121.0, Some(false)), None);
        assert_eq!(v.step(181.0, Some(false)), Some(Dump::After));
    }

    #[test]
    fn an_unknown_camera_holds_the_last_answer() {
        let mut v = Visit::default();
        assert_eq!(v.step(0.0, None), None);
        assert_eq!(v.step(1.0, Some(true)), Some(Dump::Enter));
        assert_eq!(v.step(100.0, None), None);
        assert!(v.inside);
    }

    fn heap(kind: usize, free: u64, live: &[Pool]) -> HeapUse {
        let mut pools = [0; POOL_COUNT];
        for &p in live {
            pools[p as usize] = 1;
        }
        HeapUse { kind, number: 0, free, size: 64, pools }
    }

    #[test]
    fn occupancy_and_the_free_split_add_up() {
        let heaps = [
            heap(0, 10, &[Pool::RayTracing]),
            heap(4, 20, &[Pool::Geometry, Pool::Bind]),
            heap(4, 30, &[Pool::Geometry, Pool::RayTracing]),
            heap(0, 40, &[Pool::Bind]),
            heap(0, 64, &[]),
            heap(1, 5, &[Pool::Upload]),
        ];
        let kinds = by_kind(&heaps);
        assert_eq!(kinds[0], KindUse { heaps: 3, live: 78, free: 114, empty: 1 });
        assert_eq!(kinds[1], KindUse { heaps: 1, live: 59, free: 5, empty: 0 });
        assert_eq!(kinds[4], KindUse { heaps: 2, live: 78, free: 50, empty: 0 });
        assert_eq!(split_free(&heaps), [(1, 10), (1, 20), (1, 30), (1, 40), (1, 64)]);
        let geometry = HeapUse { size: 16, ..heap(7, 5, &[Pool::Geometry]) };
        assert_eq!(by_kind(&[geometry])[7], KindUse { heaps: 1, live: 11, free: 5, empty: 0 });
    }
}
