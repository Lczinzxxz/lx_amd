//! What of the process's memory the card really holds (`LARP_CARD_RESIDENT=1`; off unless set;
//! ported from Clancy 2.0, `c96b76b6`, `c7c83143`, `a65502f1`).
//!
//! The system's budget and use (`IDXGIAdapter3::QueryVideoMemoryInfo`) count an allocation the
//! system moved to the PC's memory as the card's: on an 8 GB card the budget can read 6.7 GB
//! while only some 6 GB of the process's is on the card, and the rest is read over the bus at a
//! small part of the card's speed, with no refusal and no line past the budget in the log. The
//! system's "GPU Process Memory" counters tell the two apart: `Local Usage` is what of ours is
//! on the card. A thread of its own reads them once a second (never on a frame's path); where
//! a full card holds less of ours than the system counts, what it holds is the room
//! ([`room`]), and `crate::cardmem` goes by the lower of it and the system's budget: the
//! target, the streamed textures' room and the pressure follow. The room grows again by steps
//! while the use fits near it: the system brings memory back to the card by itself once there
//! is space.
//!
//! Only on a card with memory of its own, on Windows (not under Wine, which has no such
//! counters); where the counters cannot be opened, the system's budget stands and the log says
//! so once.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Less than this of ours off the card is the two counts' own difference (allocations counted
/// a moment before they are made resident), not a move to the PC's memory.
const OFF_LEAST: u64 = 128 << 20;

/// The room grows by this at a look where the use comes within [`NEAR`] of it.
const GROW: u64 = 32 << 20;

/// See [`GROW`].
const NEAR: u64 = 64 << 20;

/// The room never goes under this share of the system's budget, in sixteenths: a title in the
/// background has its memory moved off the card on purpose, and a few seconds of it must not
/// throw the streamed textures away.
const FLOOR_SIXTEENTHS: u64 = 12;

/// A card is full, so what is counted and not on it was moved off, once all programs hold this
/// share of its memory, in twentieths. Below it a difference is memory still on its way.
const FULL_TWENTIETHS: u64 = 17;

/// The room found, in bytes; 0 for none (the system's budget stands).
static ROOM: AtomicU64 = AtomicU64::new(0);

/// Readings that fail in a row before the room found is dropped and the
/// system's budget stands again: a room kept from the last good reading
/// would hold the budget down for the rest of the run.
const FAILS_DROP: u32 = 5;

/// A collection of the counters longer than this is said (once every 30 s
/// at most): the system's GPU counters can be slow to collect.
const SLOW_COLLECT: std::time::Duration = std::time::Duration::from_millis(5);

/// The readings' run of failures ([`FAILS_DROP`]).
#[derive(Default)]
struct Fails(u32);

impl Fails {
    /// One reading, `ok` or not: whether the room found goes now.
    fn note(&mut self, ok: bool) -> bool {
        if ok {
            self.0 = 0;
            return false;
        }
        self.0 = self.0.saturating_add(1);
        self.0 == FAILS_DROP
    }
}

/// Whether a counter item's status (`CStatus`) holds a value: valid data,
/// or new data (also a value the counter just gave).
fn status_holds(status: u32) -> bool {
    use windows_sys::Win32::System::Performance::{PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA};
    status == PDH_CSTATUS_VALID_DATA || status == PDH_CSTATUS_NEW_DATA
}

/// What a look saw, for the card memory summary: ours on the card and ours counted off it, in
/// bytes (0 before a look).
static SEEN: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The room the card has for the process: what of ours it really holds, where that is less
/// than the system's budget; `None` where the system's budget stands (switch off, no counters,
/// nothing moved off the card).
pub(crate) fn room() -> Option<u64> {
    Some(ROOM.load(Relaxed)).filter(|&r| r != 0)
}

/// The last look's figures: ours on the card and ours counted but off it, in bytes; `None`
/// before a look (switch off, or no counters).
pub(crate) fn seen() -> Option<[u64; 2]> {
    let on = SEEN[0].load(Relaxed);
    (on != 0).then(|| [on, SEEN[1].load(Relaxed)])
}

/// The budget the layer goes by: the lower of the system's (or the launch's) `budget` and the
/// card's room for the process ([`room`]).
pub(crate) fn budget_with_room(budget: u64, room: Option<u64>) -> u64 {
    match room {
        Some(room) if room < budget => room,
        _ => budget,
    }
}

/// Whether a card of `size` bytes with `taken` of them held by all programs is full
/// ([`FULL_TWENTIETHS`]).
fn full(taken: u64, size: u64) -> bool {
    size != 0 && taken >= size / 20 * FULL_TWENTIETHS
}

/// One look: the room from now on (`None`: the system's budget stands). `room` the room so
/// far, `system` the system's budget, `used` ours as the system counts it, `off` what of that
/// is not on the card, `on` what is.
fn next_room(room: Option<u64>, system: u64, used: u64, off: u64, on: u64) -> Option<u64> {
    if system == 0 {
        return None;
    }
    let floor = system / 16 * FLOOR_SIXTEENTHS;
    let next = if off >= OFF_LEAST {
        on.max(floor)
    } else {
        // Nothing moved off: a room found holds while the use stays clear of it, and grows
        // while the use comes near it (the card had room for that much of ours).
        let room = room?;
        if used.saturating_add(NEAR) >= room { room.saturating_add(GROW).max(on) } else { room }
    };
    (next < system).then_some(next)
}

/// Whether `LARP_CARD_RESIDENT=1` asks for the readings (read once).
fn asked() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_CARD_RESIDENT").is_ok_and(|v| v.trim() == "1"))
}

/// Starts the thread that reads the counters, once, where `LARP_CARD_RESIDENT` asks for it
/// and the host is made. Cheap to call at every look.
pub(crate) fn start() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    if ONCE.is_completed() || crate::host::existing_host().is_none() || !asked() {
        return;
    }
    ONCE.call_once(|| {
        let spawned = std::thread::Builder::new().name("larp-card-held".into()).spawn(watch_guarded);
        if let Err(e) = spawned {
            tracing::warn!("card memory: the thread that reads what the card holds of ours did not start ({e})");
        }
    });
}

/// [`watch`], and should it panic, the system's budget again: a room left
/// as it was would hold the budget down for the rest of the run.
fn watch_guarded() {
    run_guarded(watch, || {
        forget_room();
        tracing::warn!(
            "card memory: the thread that reads the GPU memory counters stopped; the system's budget stands \
             (LARP_CARD_RESIDENT)"
        );
    });
}

/// Runs `body`; `on_panic` should it panic. Whether it did.
fn run_guarded(body: impl FnOnce() + std::panic::UnwindSafe, on_panic: impl FnOnce()) -> bool {
    let panicked = std::panic::catch_unwind(body).is_err();
    if panicked {
        on_panic();
    }
    panicked
}

/// The room and the readings forgotten: the system's budget stands.
fn forget_room() {
    ROOM.store(0, Relaxed);
    SEEN[0].store(0, Relaxed);
    SEEN[1].store(0, Relaxed);
}

/// The thread: a look once a second for the run.
fn watch() {
    let Some(host) = crate::host::existing_host() else { return };
    if host.uma() != Some(false) || crate::host::on_wine() {
        tracing::info!(
            "card memory: no card memory of its own, or under Wine; the system's budget stands (LARP_CARD_RESIDENT)"
        );
        return;
    }
    let size = host.adapter_memory();
    let luid = host.adapter_luid();
    let pid = std::process::id();
    let Some(counters) = Counters::open(pid) else {
        tracing::info!("card memory: the system's GPU memory counters cannot be read here; its budget stands (LARP_CARD_RESIDENT)");
        return;
    };
    tracing::info!("card memory: the budget goes by what the card really holds of ours where that is less (LARP_CARD_RESIDENT)");
    let mut room = None;
    let mut last_on = None::<u64>;
    let mut said = None::<std::time::Instant>;
    let mut slow_said = None::<std::time::Instant>;
    let mut fails = Fails::default();
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
        let started = std::time::Instant::now();
        let read = counters.read(pid, luid);
        let took = started.elapsed();
        if took > SLOW_COLLECT && slow_said.is_none_or(|at| at.elapsed().as_secs() >= 30) {
            slow_said = Some(std::time::Instant::now());
            tracing::info!(
                ms = took.as_secs_f64() * 1000.0,
                "card memory: a reading of the GPU memory counters took long (on the layer's own thread, not a \
                 frame's; LARP_CARD_RESIDENT)"
            );
        }
        let figures = host.video_memory_groups();
        let ok = figures.is_some() && read.is_some_and(|[on, _]| on != 0);
        if fails.note(ok) {
            // The counters stopped answering: the system's budget stands again.
            room = None;
            last_on = None;
            forget_room();
            tracing::info!(
                fails = FAILS_DROP,
                "card memory: the GPU memory counters stopped answering; the system's budget stands (LARP_CARD_RESIDENT)"
            );
        }
        let (Some([[system, used, ..], _]), Some([on_now, taken])) = (figures, read) else { continue };
        if on_now == 0 {
            continue;
        }
        // An allocation is counted a moment before it is on the card: the larger of two looks.
        let on = last_on.replace(on_now).map_or(on_now, |before| before.max(on_now));
        let off = if full(taken, size) { used.saturating_sub(on) } else { 0 };
        SEEN[0].store(on, Relaxed);
        SEEN[1].store(used.saturating_sub(on), Relaxed);
        let next = next_room(room, system, used, off, on);
        if next.is_some() != room.is_some() && said.is_none_or(|at| at.elapsed().as_secs() >= 30) {
            said = Some(std::time::Instant::now());
            tracing::info!(
                counted_mb = used >> 20,
                on_card_mb = on >> 20,
                off_card_mb = off >> 20,
                card_taken_mb = taken >> 20,
                system_budget_mb = system >> 20,
                room_mb = next.map(|r| r >> 20),
                "card memory: what the card really holds of ours changed the budget gone by (LARP_CARD_RESIDENT)"
            );
        }
        room = next;
        ROOM.store(room.unwrap_or(0), Relaxed);
    }
}

/// The two counters: ours on the card (`\GPU Process Memory(pid_<pid>_*)\Local Usage`) and all
/// programs' on the card (`\GPU Adapter Memory(*)\Dedicated Usage`), in one query.
struct Counters {
    query: windows_sys::Win32::System::Performance::PDH_HQUERY,
    ours: windows_sys::Win32::System::Performance::PDH_HCOUNTER,
    card: windows_sys::Win32::System::Performance::PDH_HCOUNTER,
}

// SAFETY: the query's handles are used by the one thread that owns them.
unsafe impl Send for Counters {}

impl Counters {
    fn open(pid: u32) -> Option<Counters> {
        use windows_sys::Win32::System::Performance::{PdhAddEnglishCounterW, PdhCloseQuery, PdhOpenQueryW};
        let mut query = std::ptr::null_mut();
        // SAFETY: a query of our own on this machine.
        if unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut query) } != 0 {
            return None;
        }
        let add = |path: &str| {
            let path: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
            let mut counter = std::ptr::null_mut();
            // SAFETY: an open query, a terminated path, a handle to fill.
            (unsafe { PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counter) } == 0).then_some(counter)
        };
        let ours = add(&format!(r"\GPU Process Memory(pid_{pid}_*)\Local Usage"));
        let card = add(r"\GPU Adapter Memory(*)\Dedicated Usage");
        let (Some(ours), Some(card)) = (ours, card) else {
            // SAFETY: our open query, closed once; its counters go with it.
            unsafe { PdhCloseQuery(query) };
            return None;
        };
        Some(Counters { query, ours, card })
    }

    /// Ours on the card and all programs' on it, in bytes, of the card with `luid` (low, high)
    /// where it is known (else the instance with the most).
    fn read(&self, pid: u32, luid: Option<(u32, i32)>) -> Option<[u64; 2]> {
        use windows_sys::Win32::System::Performance::PdhCollectQueryData;
        // SAFETY: an open query.
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return None;
        }
        let ours = pick(&array(self.ours), luid, Some(pid))?;
        let card = pick(&array(self.card), luid, None)?;
        Some([ours, card])
    }
}

impl Drop for Counters {
    fn drop(&mut self) {
        // SAFETY: our open query, closed once; its counters go with it.
        unsafe { windows_sys::Win32::System::Performance::PdhCloseQuery(self.query) };
    }
}

/// The value of the instance of the card with `luid` (low, high) among `items` (instances
/// named `[pid_<n>_]luid_0x<high>_0x<low>_phys_<n>`), of process `pid` where given; where the
/// card is not known or not among them, the largest (the title's card holds by far the most).
fn pick(items: &[(String, u64)], luid: Option<(u32, i32)>, pid: Option<u32>) -> Option<u64> {
    let ours = luid.map(|(low, high)| format!("luid_0x{:08x}_0x{:08x}_", high as u32, low));
    let process = pid.map(|pid| format!("pid_{pid}_"));
    let of_process = |name: &str| process.as_ref().is_none_or(|p| name.to_ascii_lowercase().starts_with(p.as_str()));
    let candidates = || items.iter().filter(|(name, _)| of_process(name));
    if let Some(ours) = &ours
        && let Some(found) = candidates()
            .filter(|(name, _)| name.to_ascii_lowercase().contains(ours.as_str()))
            .map(|(_, v)| *v)
            .max()
    {
        return Some(found);
    }
    candidates().map(|(_, v)| *v).max()
}

/// A wildcard counter's values by instance, in bytes (an instance without a valid value left
/// out).
fn array(counter: windows_sys::Win32::System::Performance::PDH_HCOUNTER) -> Vec<(String, u64)> {
    use windows_sys::Win32::System::Performance::{
        PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_LARGE, PDH_MORE_DATA, PdhGetFormattedCounterArrayW,
    };
    let (mut bytes, mut count) = (0u32, 0u32);
    // SAFETY: the size asked first, with no buffer.
    let first = unsafe { PdhGetFormattedCounterArrayW(counter, PDH_FMT_LARGE, &mut bytes, &mut count, std::ptr::null_mut()) };
    if first != PDH_MORE_DATA || bytes == 0 {
        return Vec::new();
    }
    // The items, then the names they point to, in one buffer of the size asked (as u64s, for
    // the items' alignment).
    let mut buffer = vec![0u64; (bytes as usize).div_ceil(8)];
    let items = buffer.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
    // SAFETY: a buffer of at least `bytes` bytes, aligned for the items.
    if unsafe { PdhGetFormattedCounterArrayW(counter, PDH_FMT_LARGE, &mut bytes, &mut count, items) } != 0 {
        return Vec::new();
    }
    (0..count as usize)
        .filter_map(|i| {
            // SAFETY: `count` items filled in the buffer; each name a terminated string in it.
            unsafe {
                let item = &*items.add(i);
                if !status_holds(item.FmtValue.CStatus) || item.szName.is_null() {
                    return None;
                }
                let len = (0..).take_while(|&k| *item.szName.add(k) != 0).count();
                let name = String::from_utf16_lossy(std::slice::from_raw_parts(item.szName, len));
                Some((name, item.FmtValue.Anonymous.largeValue.max(0) as u64))
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;

    #[test]
    fn the_system_budget_stands_while_ours_is_on_the_card() {
        let system = 6800 * MB;
        assert_eq!(next_room(None, system, 5600 * MB, 0, 5610 * MB), None);
        // Under the least that counts as moved off: the counts' own difference.
        assert_eq!(next_room(None, system, 5600 * MB, OFF_LEAST - 1, 5500 * MB), None);
        // No figures from the system: nothing to go by.
        assert_eq!(next_room(Some(5000 * MB), 0, 5600 * MB, 900 * MB, 4700 * MB), None);
    }

    #[test]
    fn what_was_moved_off_makes_the_room_what_is_on_the_card() {
        let system = 6800 * MB;
        // 800 MB of ours off the card while the system counts us under its budget.
        let room = next_room(None, system, 6700 * MB, 800 * MB, 5900 * MB);
        assert_eq!(room, Some(5900 * MB));
        // Held while the use is clear of it.
        assert_eq!(next_room(room, system, 5000 * MB, 0, 5000 * MB), room);
        // Grown while the use comes near it, by steps or to what is on the card.
        assert_eq!(next_room(room, system, 5850 * MB, 0, 5850 * MB), Some(5900 * MB + GROW));
        assert_eq!(next_room(room, system, 6300 * MB, 0, 6300 * MB), Some(6300 * MB));
        // Back to the system's budget once it is reached.
        assert_eq!(next_room(Some(system - MB), system, system, 0, system), None);
    }

    #[test]
    fn the_room_never_falls_under_three_quarters_of_the_budget() {
        // A title in the background: nearly all of it moved off on purpose.
        let system = 6800 * MB;
        assert_eq!(next_room(None, system, 6000 * MB, 5900 * MB, 100 * MB), Some(system / 16 * 12));
    }

    #[test]
    fn only_a_full_card_moves_memory_off() {
        let size = 7957 * MB;
        assert!(full(7166 * MB, size));
        assert!(!full(4000 * MB, size));
        assert!(!full(4000 * MB, 0));
    }

    #[test]
    fn the_layer_goes_by_the_lower_of_the_two() {
        assert_eq!(budget_with_room(6800 * MB, None), 6800 * MB);
        assert_eq!(budget_with_room(6800 * MB, Some(5900 * MB)), 5900 * MB);
        // A launch's budget under the room stays.
        assert_eq!(budget_with_room(5000 * MB, Some(5900 * MB)), 5000 * MB);
    }

    #[test]
    fn the_instance_is_the_card_s_and_the_process_s() {
        let items = vec![
            ("pid_10_luid_0x00000000_0x0000D1A2_phys_0".to_owned(), 5000 * MB),
            ("pid_10_luid_0x00000000_0x0000BEEF_phys_0".to_owned(), 9000 * MB),
            ("pid_20_luid_0x00000000_0x0000D1A2_phys_0".to_owned(), 7000 * MB),
        ];
        assert_eq!(pick(&items, Some((0xD1A2, 0)), Some(10)), Some(5000 * MB));
        // The card not among them, or not known: the process's largest.
        assert_eq!(pick(&items, Some((0x1234, 0)), Some(10)), Some(9000 * MB));
        assert_eq!(pick(&items, None, Some(10)), Some(9000 * MB));
        // Another process's never.
        assert_eq!(pick(&items, Some((0xD1A2, 0)), Some(30)), None);
        let cards = vec![
            ("luid_0x00000000_0x0000D1A2_phys_0".to_owned(), 7100 * MB),
            ("luid_0x00000000_0x0000BEEF_phys_0".to_owned(), 300 * MB),
        ];
        assert_eq!(pick(&cards, Some((0xD1A2, 0)), None), Some(7100 * MB));
        assert_eq!(pick(&cards, Some((0xBEEF, 0)), None), Some(300 * MB));
    }

    #[test]
    fn a_panic_of_the_thread_leaves_the_system_s_budget() {
        // The room as the thread had it, then a panic: dropped.
        let room = std::cell::Cell::new(Some(5900u64 << 20));
        assert!(run_guarded(|| panic!("a reading went wrong"), || room.set(None)));
        assert_eq!(room.get(), None);
        // No panic: the room stays.
        let room = std::cell::Cell::new(Some(5900u64 << 20));
        assert!(!run_guarded(|| {}, || room.set(None)));
        assert_eq!(room.get(), Some(5900 << 20));
    }

    #[test]
    fn new_data_is_a_value_too() {
        assert!(status_holds(0), "valid data");
        assert!(status_holds(1), "new data");
        assert!(!status_holds(2) && !status_holds(0xC000_0BC6));
    }

    #[test]
    fn readings_that_keep_failing_drop_the_room() {
        let mut fails = Fails::default();
        for _ in 1..FAILS_DROP {
            assert!(!fails.note(false));
        }
        // A good reading starts the run again.
        assert!(!fails.note(true));
        for _ in 1..FAILS_DROP {
            assert!(!fails.note(false));
        }
        assert!(fails.note(false), "the fifth in a row drops it");
        // Said once a run, not at each failure after.
        assert!(!fails.note(false));
        assert!(!fails.note(true));
    }

    /// What a reading costs the layer's thread: the counters of this
    /// process, collected 20 times. Said, and held under a bound far past the
    /// 5 ms the thread says (the counters' own cost differs by PC and
    /// driver); where the system has no such counters, nothing to measure.
    #[test]
    fn a_reading_of_the_counters_is_cheap() {
        let pid = std::process::id();
        let Some(counters) = Counters::open(pid) else {
            eprintln!("cardheld: no GPU memory counters here; not measured");
            return;
        };
        let _ = counters.read(pid, None);
        let mut times = Vec::new();
        for _ in 0..20 {
            let started = std::time::Instant::now();
            let _ = counters.read(pid, None);
            times.push(started.elapsed());
        }
        times.sort();
        let median = times[times.len() / 2];
        let most = times[times.len() - 1];
        eprintln!("cardheld: PdhCollectQueryData and the two arrays: median {median:?}, most {most:?}");
        assert!(median < std::time::Duration::from_millis(250), "median {median:?}");
    }

    #[test]
    fn with_the_switch_unset_and_no_card_known_no_room_is_found() {
        if std::env::var_os("LARP_CARD_RESIDENT").is_none() {
            start();
            assert_eq!(room(), None);
            assert_eq!(seen(), None);
        }
    }
}
