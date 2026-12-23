//! Keeping less of what the layer holds for speed on a PC with little
//! memory (`LARP_LOW_RAM`).
//!
//! The layer keeps memory it is done with for a while, so that the next ask
//! finds it made: host copies of title memory nothing asked for in the last
//! seconds (`crate::shadow` `let_go_idle`), an empty spare heap of each kind
//! of placed buffers (`crate::heaps`), the compiled pipelines held in the
//! process when there is no folder for them (`crate::pipeline` blobs). On a
//! PC with 16 GB of memory a long session runs close to what Windows lets
//! the processes commit (its memory and the page file): one run ended with
//! an allocation refused and 1.3 GB of commit left of 27 GB. There the mode
//! is on by itself, and those holders keep less:
//! - a host copy with a side in the PC's memory goes after 5 s with nothing
//!   asking for it, not 10 ([`idle_ms`]), and after 2 s while Windows'
//!   commit headroom is under [`TIGHT_HEADROOM`] ([`look`]);
//! - an empty spare heap of placed buffers in the PC's memory (upload,
//!   read-back, shared) goes once it has stayed empty for 5 s, as the card's
//!   spares go when the card is full;
//!
//! In LX the mode is opt-in: `LARP_LOW_RAM=1`, or `auto` for upstream's
//! rule (on by itself with 16 GiB or less). Off by default for host-copy eviction. LX keeps no pipelines held in the
//! process for want of a folder, so that cap of upstream's has no place here.
//!
//! Whatever the mode, the same look sets the commit pressure ([`Commit`],
//! `LARP_COMMIT_PRESSURE`, on by default): with little commit headroom
//! left, the mip textures kept for speed (`crate::mips`) are held to half
//! their ceiling or none. The existing empty texture block reclaimer can
//! also run under commit pressure. With both options off, no commit
//! headroom is sampled here.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed};

/// The most physical memory, in whole GiB as `crate::pipeline`'s
/// `total_ram_gib` gives it (rounded down), with which the mode is on by
/// itself. A PC sold with 16 GB reports 15 (memory the firmware and the
/// graphics keep).
const SMALL_PC_GIB: u64 = 16;

/// Windows' commit headroom under which, with the mode on, a host copy goes
/// after the shortest wait: the floor under which the drawn pipelines stop
/// being kept as well (`crate::pipeline` make).
const TIGHT_HEADROOM: u64 = 4 << 30;

/// How often the commit headroom is asked for, in milliseconds, with the
/// mode on: the call also counts the system's processes, threads and
/// handles, so not every second.
const LOOK_EVERY_MS: u64 = 5_000;

/// How long a host copy with a side in the PC's memory is kept with nothing
/// asking for it, with the mode on, and while the commit headroom is tight.
const IDLE_MS: u64 = 5_000;
const TIGHT_IDLE_MS: u64 = 2_000;

/// Why the mode is on or off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why {
    /// `LARP_LOW_RAM=1`.
    AskedOn,
    /// Unset (LX's default) or an off word.
    Off,
    /// `auto`: the PC has [`SMALL_PC_GIB`] or less.
    SmallPc,
    /// `auto`: the PC has more.
    LargePc,
    /// `auto`: the PC's memory could not be asked; off.
    Unknown,
}

impl Why {
    /// The reason in the start line.
    fn text(self) -> &'static str {
        match self {
            Why::AskedOn => "asked (LARP_LOW_RAM=1)",
            Why::Off => "not asked for (LARP_LOW_RAM=1 or auto)",
            Why::SmallPc => "16 GiB of physical memory or less",
            Why::LargePc => "more than 16 GiB of physical memory",
            Why::Unknown => "the physical memory could not be read",
        }
    }
}

/// The mode for `LARP_LOW_RAM`'s value (`asked`) and the PC's physical
/// memory in whole GiB (`ram_gib`): `1` (also `on`, `true`, `yes`) on,
/// `auto` by the memory; unset or anything else off (upstream: unset is
/// `auto`).
fn decide(asked: Option<&str>, ram_gib: Option<u64>) -> (bool, Why) {
    let asked = asked.map(|v| v.trim().to_ascii_lowercase());
    match asked.as_deref() {
        Some("1" | "on" | "true" | "yes") => (true, Why::AskedOn),
        Some("auto") => match ram_gib {
            Some(gib) if gib <= SMALL_PC_GIB => (true, Why::SmallPc),
            Some(_) => (false, Why::LargePc),
            None => (false, Why::Unknown),
        },
        _ => (false, Why::Off),
    }
}

/// Whether the mode is on: decided once, and said in the log (at the host
/// device's making, `crate::host`, or at the first holder that asks).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let asked = std::env::var("LARP_LOW_RAM").ok();
        let ram_gib = crate::pipeline::total_ram_gib();
        let (on, why) = decide(asked.as_deref(), ram_gib);
        tracing::info!(
            on,
            why = why.text(),
            ram_gib = ?ram_gib,
            "memory: low-RAM mode (LARP_LOW_RAM; on: idle host copies of title memory, spare heaps in the PC's \
             memory and pipelines held in the process are kept shorter or fewer)"
        );
        on
    })
}

/// Whether, with the mode on, Windows' commit headroom was under
/// [`TIGHT_HEADROOM`] at the last look; when that look was (ms of
/// `crate::host::now_ms`, 0: never); whether a tight look was said.
static TIGHT: AtomicBool = AtomicBool::new(false);
static LOOKED: AtomicU64 = AtomicU64::new(0);
static TIGHT_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a look `headroom` (bytes; `None`: not to be had) finds the
/// commit headroom tight, the mode `on` or not.
fn tight_for(on: bool, headroom: Option<u64>) -> bool {
    on && headroom.is_some_and(|h| h < TIGHT_HEADROOM)
}

/// From the host's sweep, once a second, before the holders are swept:
/// with the mode or the commit pressure on, asks Windows for the commit
/// headroom every [`LOOK_EVERY_MS`] (`crate::pipeline`'s `SystemCommit`, the
/// check the drawn pipelines' retention uses). Both off, nothing is asked.
pub(crate) fn look() {
    let mode = on();
    let cut = commit_cut_on();
    if !mode && !cut {
        return;
    }
    let now = crate::host::now_ms();
    let last = LOOKED.load(Relaxed);
    if last != 0 && now < last + LOOK_EVERY_MS {
        return;
    }
    if LOOKED.compare_exchange(last, now.max(1), Relaxed, Relaxed).is_err() {
        return;
    }
    let commit = crate::pipeline::SystemCommit::sample();
    if cut && let Some(c) = commit.as_ref() {
        note_commit(c.headroom());
    }
    if !mode {
        return;
    }
    let tight = tight_for(true, commit.as_ref().map(|c| c.headroom()));
    let was = TIGHT.swap(tight, Relaxed);
    if tight && !was {
        let headroom_mib = commit.as_ref().map_or(0, |c| c.headroom() >> 20);
        if !TIGHT_SAID.swap(true, Relaxed) {
            tracing::info!(
                headroom_mib,
                floor_mib = TIGHT_HEADROOM >> 20,
                "memory: Windows commit headroom is low (LARP_LOW_RAM); idle host copies of title memory let go after 2 s"
            );
        } else {
            tracing::debug!(headroom_mib, "memory: Windows commit headroom is low again (LARP_LOW_RAM)");
        }
    }
}

/// How long a host copy with a side in the PC's memory is kept with nothing
/// asking for it, for `ms`, what the PC's free memory gives
/// (`crate::host::ram_idle_ms`): at most [`IDLE_MS`] with the mode on, at
/// most [`TIGHT_IDLE_MS`] while the commit headroom is `tight`; `ms` with
/// the mode off.
fn idle_ms_for(ms: u64, on: bool, tight: bool) -> u64 {
    match (on, tight) {
        (false, _) => ms,
        (true, false) => ms.min(IDLE_MS),
        (true, true) => ms.min(TIGHT_IDLE_MS),
    }
}

/// Whether, with the mode on, the last look found the commit headroom tight: no
/// memory is made ahead then (`crate::ahead`).
pub(crate) fn tight() -> bool {
    on() && TIGHT.load(Relaxed)
}

/// [`idle_ms_for`] with the mode and the last look.
pub(crate) fn idle_ms(ms: u64) -> u64 {
    let mode = on();
    idle_ms_for(ms, mode, mode && TIGHT.load(Relaxed))
}

/// The commit pressure: how little of Windows' commit headroom (memory and
/// page files, their growth counted) is left, read at [`look`] every
/// [`LOOK_EVERY_MS`]. Near the commit limit a commit the title or the layer
/// asks for is refused (`os error 1455`) and the run ends; the memory the
/// layer keeps only for speed gives way first:
/// - [`Commit::Normal`]: nothing changes;
/// - [`Commit::Tight`] (headroom under [`TIGHT_BELOW`]): the kept mip
///   textures are held to half their ceiling ([`kept_mips_under`]), the
///   empty texture heaps kept to their floor (`crate::cardmem`);
/// - [`Commit::Critical`] (under [`CRITICAL_BELOW`]): no mip texture kept,
///   the empty heaps at their floor.
///
/// A level is left only well above where it is entered ([`NORMAL_FROM`],
/// [`TIGHT_FROM`]), so a headroom that swings near a threshold does not
/// move it back and forth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub(crate) enum Commit {
    Normal = 0,
    Tight = 1,
    Critical = 2,
}

/// Entered under, and left to the level below from (bytes of headroom).
const TIGHT_BELOW: u64 = 3 << 30;
const CRITICAL_BELOW: u64 = 3 << 29;
const NORMAL_FROM: u64 = 5 << 30;
const TIGHT_FROM: u64 = 5 << 29;

impl Commit {
    fn from_stored(v: u8) -> Self {
        match v {
            1 => Commit::Tight,
            2 => Commit::Critical,
            _ => Commit::Normal,
        }
    }

    /// The level after `was` for a look that finds `headroom` bytes.
    fn after(was: Commit, headroom: u64) -> Commit {
        if headroom >= NORMAL_FROM {
            return Commit::Normal;
        }
        if headroom < CRITICAL_BELOW {
            return Commit::Critical;
        }
        match was {
            Commit::Normal if headroom < TIGHT_BELOW => Commit::Tight,
            Commit::Critical if headroom < TIGHT_FROM => Commit::Critical,
            Commit::Critical => Commit::Tight,
            other => other,
        }
    }

    /// What the level does, for its line.
    fn action(self) -> &'static str {
        match self {
            Commit::Normal => "kept mip textures and kept empty texture heaps back to their usual ceilings",
            Commit::Tight => "kept mip textures held to half their ceiling, kept empty texture heaps to their floor",
            Commit::Critical => "no mip textures kept, kept empty texture heaps to their floor",
        }
    }
}

/// [`Commit`] as last looked at: one relaxed load to read.
static COMMIT: AtomicU8 = AtomicU8::new(Commit::Normal as u8);

/// The commit pressure at the last look: [`Commit::Normal`] with
/// `LARP_COMMIT_PRESSURE` off or before a look. One relaxed load, for the
/// once-a-frame looks at the kept textures and heaps.
pub(crate) fn commit() -> Commit {
    Commit::from_stored(COMMIT.load(Relaxed))
}

/// Whether the commit pressure cuts what is kept for speed
/// (`LARP_COMMIT_PRESSURE`): on unless `0`; under Wine off unless `1`,
/// its commit figures not being Windows'. Read once, said at info.
fn commit_cut_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let name = "LARP_COMMIT_PRESSURE";
        let wine = crate::host::on_wine();
        let on = commit_cut_for(std::env::var_os(name).map(|_| larp_core::switch::on(name)), wine);
        tracing::info!(
            on,
            wine,
            "memory: commit pressure ({name}; on: with little Windows commit headroom, kept mip textures and kept \
             empty texture heaps are cut)"
        );
        on
    })
}

/// [`commit_cut_on`] for the switch as `asked` (`None`: unset) and Wine.
fn commit_cut_for(asked: Option<bool>, wine: bool) -> bool {
    asked.unwrap_or(!wine)
}

/// Steps the commit pressure by a look's `headroom` and says a change.
fn note_commit(headroom: u64) {
    let was = commit();
    let now = Commit::after(was, headroom);
    if now == was {
        return;
    }
    COMMIT.store(now as u8, Relaxed);
    tracing::info!(
        headroom_mib = headroom >> 20,
        "memory: commit pressure {was:?} to {now:?} (LARP_COMMIT_PRESSURE); {}",
        now.action()
    );
}

/// The kept mip textures' ceiling `limit` (`crate::mips`, a launch limit
/// included) at the commit pressure `level`: as it is when normal, half when
/// tight, none when critical.
pub(crate) fn kept_mips_under(limit: u64, level: Commit) -> u64 {
    match level {
        Commit::Normal => limit,
        Commit::Tight => limit / 2,
        Commit::Critical => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    #[test]
    fn commit_pressure_enters_tight_under_3_gib_and_critical_under_1_5_gib() {
        use Commit::*;
        assert_eq!(Commit::after(Normal, 100 * GIB), Normal);
        assert_eq!(Commit::after(Normal, 3 * GIB), Normal);
        assert_eq!(Commit::after(Normal, 3 * GIB - 1), Tight);
        assert_eq!(Commit::after(Normal, 3 * GIB / 2), Tight);
        assert_eq!(Commit::after(Normal, 3 * GIB / 2 - 1), Critical);
        assert_eq!(Commit::after(Normal, 0), Critical);
        assert_eq!(Commit::after(Tight, 3 * GIB / 2 - 1), Critical);
    }

    #[test]
    fn commit_pressure_is_left_well_above_where_it_is_entered() {
        use Commit::*;
        assert_eq!(Commit::after(Tight, 3 * GIB), Tight);
        assert_eq!(Commit::after(Tight, 5 * GIB - 1), Tight);
        assert_eq!(Commit::after(Tight, 5 * GIB), Normal);
        assert_eq!(Commit::after(Critical, 2 * GIB), Critical);
        assert_eq!(Commit::after(Critical, 5 * GIB / 2 - 1), Critical);
        assert_eq!(Commit::after(Critical, 5 * GIB / 2), Tight);
        assert_eq!(Commit::after(Critical, 5 * GIB - 1), Tight);
        assert_eq!(Commit::after(Critical, 5 * GIB), Normal);
    }

    #[test]
    fn a_headroom_that_swings_near_a_threshold_moves_the_level_once() {
        let mut level = Commit::Normal;
        let mut changes = 0;
        for mib in [3_100u64, 2_950, 3_400, 2_990, 4_900, 3_000, 2_900] {
            let next = Commit::after(level, mib << 20);
            changes += usize::from(next != level);
            level = next;
        }
        assert_eq!((level, changes), (Commit::Tight, 1));
    }

    #[test]
    fn only_the_three_levels_are_read_back() {
        for level in [Commit::Normal, Commit::Tight, Commit::Critical] {
            assert_eq!(Commit::from_stored(level as u8), level);
        }
        assert_eq!(Commit::from_stored(3), Commit::Normal);
        assert_eq!(Commit::from_stored(u8::MAX), Commit::Normal);
    }

    #[test]
    fn commit_pressure_halves_then_empties_the_kept_mips_and_normal_changes_nothing() {
        for limit in [0, 128 << 20, 320 << 20, 512 << 20, 1 << 40, u64::MAX] {
            assert_eq!(kept_mips_under(limit, Commit::Normal), limit);
            assert_eq!(kept_mips_under(limit, Commit::Tight), limit / 2);
            assert_eq!(kept_mips_under(limit, Commit::Critical), 0);
        }
    }

    #[test]
    fn the_commit_pressure_is_on_by_default_off_under_wine_and_the_switch_wins() {
        assert!(commit_cut_for(None, false));
        assert!(!commit_cut_for(None, true));
        assert!(!commit_cut_for(Some(false), false));
        assert!(commit_cut_for(Some(true), true));
    }

    #[test]
    fn auto_follows_the_physical_memory() {
        // A PC sold with 16 GB reports 15 whole GiB.
        assert_eq!(decide(Some("auto"), Some(15)), (true, Why::SmallPc));
        assert_eq!(decide(Some("auto"), Some(16)), (true, Why::SmallPc));
        assert_eq!(decide(Some("auto"), Some(17)), (false, Why::LargePc));
        assert_eq!(decide(Some("auto"), None), (false, Why::Unknown));
    }

    #[test]
    fn the_mode_is_off_unless_asked() {
        assert_eq!(decide(Some("1"), Some(64)), (true, Why::AskedOn));
        assert_eq!(decide(Some(" on "), None), (true, Why::AskedOn));
        for asked in [None, Some(""), Some("0"), Some("OFF"), Some("maybe")] {
            assert_eq!(decide(asked, Some(8)), (false, Why::Off), "{asked:?}");
        }
    }

    #[test]
    fn the_commit_headroom_is_tight_only_with_the_mode_on_and_under_the_floor() {
        assert!(tight_for(true, Some(TIGHT_HEADROOM - 1)));
        assert!(tight_for(true, Some(0)));
        assert!(!tight_for(true, Some(TIGHT_HEADROOM)));
        assert!(!tight_for(true, None));
        assert!(!tight_for(false, Some(0)));
    }

    #[test]
    fn with_the_mode_off_the_idle_time_is_as_before() {
        for ms in [2_000, 5_000, 10_000] {
            assert_eq!(idle_ms_for(ms, false, false), ms);
            assert_eq!(idle_ms_for(ms, false, true), ms);
        }
    }

    #[test]
    fn with_the_mode_on_idle_copies_go_sooner_and_sooner_still_when_tight() {
        assert_eq!(idle_ms_for(10_000, true, false), 5_000);
        assert_eq!(idle_ms_for(10_000, true, true), 2_000);
        // What the PC's free memory already shortened stays as short.
        assert_eq!(idle_ms_for(2_000, true, false), 2_000);
        assert_eq!(idle_ms_for(5_000, true, true), 2_000);
    }
}
