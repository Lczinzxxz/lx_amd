//! The card's memory as one budget for the whole layer: what the system
//! allows, what the layer aims to stay under, and what each pool may be
//! asked to give up for it.
//!
//! The system accounts a budget of the card's own memory to the process and
//! does not refuse what goes past it: it moves the excess to the PC's
//! memory, the card then reads it from there, and frames take seconds until
//! the device is removed (two release runs on a card with a budget of
//! 7.1 GB, as a Series S: 11.8 and 13.6 GB in use at the removal). Nothing
//! of the title's sizes itself by the host's card (its budgets are constants
//! by console), so the bound is the layer's to keep. `crate::hostmem` is
//! the account of what each pool holds; this module is what is done with it.
//!
//! **The figures.** The system's budget and use ([`figures`]) are asked once
//! a frame and held: every reader in a frame goes by the same figures, and
//! a copy made on a title thread costs no call into the system. The launch
//! may name a lower budget (`larp run --card-budget`, [`ask`]): for a
//! card other programs share, and for a run on a large card that is to
//! behave as a small one.
//!
//! **The target** is the budget less a margin ([`Figures::target`]): the
//! system's budget moves by hundreds of MB while a title runs, and what no
//! pool names (the runtime's and the driver's own) grows with it. The layer
//! aims to keep the use at or under the target.
//!
//! **The classes.** A pool is of one class ([`Class`]), which says what is
//! done with it when the use nears the target, in this order:
//! - a cache is dropped (the kept mip textures, `crate::mips` `Store::trim`;
//!   free space of the layer's heaps);
//! - what can be placed in the PC's memory instead is placed there
//!   ([`may_place`], asked when a copy is made);
//! - the title's own demand is left to the title, which bounds it by its
//!   stream budget: that budget stepped down while the world ran had the
//!   title retry refused loads tens of thousands of times a frame and shed
//!   slowly, so nothing here moves it; the player can ask for coarser
//!   streamed textures (the texture detail, [`ask_texture_drop`]), and the
//!   streaming pressure ([`Pressure`]) thins far textures first while the
//!   pool refuses or the card is past its target, which the title then
//!   streams by its own level choice;
//! - the rest is required and is never refused.
//!
//! What was given up is counted in every build and said with the account's
//! line ([`line`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::hostmem::Pool;

/// What may be done with a pool's memory when the use nears the target
/// (module comment), in the order it is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Class {
    /// Held to save work, made again from what the title or the layer still
    /// has: dropped first.
    Cache = 0,
    /// On the card for speed, with a variant in the PC's memory.
    Placeable,
    /// What the title streams, bounded by its own stream budget.
    TitleDemand,
    /// What the title's frame cannot do without.
    Required,
}

/// Every class, in [`Class`]'s order, with its name in the line.
pub(crate) const CLASSES: [(Class, &str); 4] = [
    (Class::Cache, "cache"),
    (Class::Placeable, "placeable"),
    (Class::TitleDemand, "the title's streaming"),
    (Class::Required, "required"),
];

/// The class of `pool`'s memory on the card. The streamed textures are two
/// classes in one pool: the kept ones are a cache, counted apart by the
/// caller (`crate::mips::kept_bytes`).
pub(crate) fn class(pool: Pool) -> Class {
    match pool {
        Pool::Streamed | Pool::Geometry => Class::TitleDemand,
        Pool::Copies | Pool::Bind => Class::Placeable,
        Pool::Textures
        | Pool::FedHeap
        | Pool::RayTracing
        | Pool::FrameGen
        | Pool::Sharpen
        | Pool::Upload
        | Pool::ReadBack
        | Pool::Diagnostics
        | Pool::AliasPool => Class::Required,
    }
}

/// The budget the launch asked for, in bytes; 0: the system's.
static ASKED: AtomicU64 = AtomicU64::new(0);

/// The launch names a budget of the card's memory (`larp run
/// --card-budget`), in bytes: it takes the place of the system's where it
/// is lower. Call before the title runs.
pub fn ask(budget: Option<u64>) {
    ASKED.store(budget.unwrap_or(0), Relaxed);
    if let Some(b) = budget {
        tracing::info!("card memory: budget {} MB (--card-budget); the lower of it and the system's holds", b >> 20);
    }
}

/// The card's memory as the layer goes by it, in bytes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Figures {
    /// The budget: the system's, or the launch's where that is lower.
    pub(crate) budget: u64,
    /// The system's own budget.
    pub(crate) system: u64,
    /// The card's own memory in use, by the system's count.
    pub(crate) used: u64,
}

impl Figures {
    /// What the layer aims to stay under: the budget less a thirty-second
    /// of it, at least [`MARGIN_LEAST`].
    pub(crate) fn target(&self) -> u64 {
        let target = self.budget.saturating_sub((self.budget / 32).max(MARGIN_LEAST));
        // `LARP_VRAM_TARGET_PCT=<50..95>` (off unless set, jaxe v2026.12.15.3 from bogdy V1.8): a lower
        // target, as a share of the budget.
        match target_pct() {
            Some(pct) => target.min(self.budget / 100 * pct),
            None => target,
        }
    }

    /// The free space the streamed textures' heaps are held at while the
    /// use is near the target (`crate::mips` `Store::trim`): what the
    /// textures of the next frames take with no heap made. A sixteenth of
    /// the budget, between [`RESERVE_LEAST`] and [`RESERVE_MOST`].
    pub(crate) fn reserve(&self) -> u64 {
        (self.budget / 16).clamp(RESERVE_LEAST, RESERVE_MOST)
    }

    /// Signed space left in the DXGI local budget, rounded down to whole MiB.
    /// The diagnostic omits the delta if DXGI reports a zero budget.
    fn system_budget_left_mib(&self) -> Option<i128> {
        (self.system != 0).then(|| (i128::from(self.system) - i128::from(self.used)) >> 20)
    }

    fn can_grow(&self, grown_since_sample: u64, block: u64) -> bool {
        self.target().saturating_sub(self.used).saturating_sub(grown_since_sample)
            >= block.saturating_mul(2)
    }
}

/// The least margin between the budget and the target. (A sixteenth of the
/// budget, at least 256 MB, held a 6 GB card at 4.7-4.8 GB of a budget of
/// 5226 MB that never moved, with streamed textures thinned for want of
/// room.)
const MARGIN_LEAST: u64 = 160 << 20;
/// The bounds of [`Figures::reserve`].
const RESERVE_LEAST: u64 = 256 << 20;
const RESERVE_MOST: u64 = 1 << 30;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pooled_texture_growth_leaves_room_for_a_required_block() {
        const BLOCK: u64 = 64 << 20;
        let mut memory = Figures { budget: 8 << 30, system: 8 << 30, used: 0 };
        memory.used = memory.target() - 2 * BLOCK;
        assert!(memory.can_grow(0, BLOCK));
        assert!(!memory.can_grow(BLOCK, BLOCK));
        memory.used = memory.target() + 1;
        assert!(!memory.can_grow(0, BLOCK));
    }

    #[test]
    fn system_budget_left_accounts_for_use_above_the_target_and_the_system_budget() {
        const GIB: u64 = 1 << 30;
        let mut memory = Figures { budget: 6 * GIB, system: 8 * GIB, used: 7 * GIB };
        assert!(memory.used > memory.target());
        assert_eq!(memory.system_budget_left_mib(), Some(1024));
        memory.used = memory.system;
        assert_eq!(memory.system_budget_left_mib(), Some(0));
        memory.used += 1;
        assert_eq!(memory.system_budget_left_mib(), Some(-1));
        memory.system = 0;
        assert_eq!(memory.system_budget_left_mib(), None);
    }

    const PRESSED: Sample = Sample { refused: 1000, pool_milli: 1000, card_over: false, card_far: false, past_budget: false, protect_near: false };
    const CALM: Sample = Sample { refused: 0, pool_milli: 700, card_over: false, card_far: false, past_budget: false, protect_near: false };

    fn run(p: &mut Pressure, s: Sample, frames: u32) -> Vec<u32> {
        (0..frames).filter_map(|_| p.step(s, false)).collect()
    }

    #[test]
    fn a_full_pool_with_headroom_can_recover_after_a_peak() {
        let mut p = Pressure::default();
        assert_eq!(run(&mut p, PRESSED, RAISE_FRAMES * 2), [1, 2]);
        let full = Sample { pool_milli: 1000, ..CALM };
        assert!(run(&mut p, full, LOWER_FRAMES + 1).is_empty());
        for _ in 1..LOWER_FRAMES {
            assert_eq!(p.step(full, true), None);
        }
        assert_eq!(p.step(full, true), Some(1));

        let mut p = Pressure::default();
        assert_eq!(run(&mut p, PRESSED, RAISE_FRAMES * 2), [1, 2]);
        let over = Sample { card_over: true, ..full };
        for _ in 0..LOWER_FRAMES * 2 {
            assert_eq!(p.step(over, true), None);
        }
        assert_eq!(p.level, 2);
    }

    #[test]
    fn far_bands_are_thinned_first_and_the_nearest_last() {
        for level in 0..=MOST_PRESSURE {
            for band in 0..3 {
                assert!(adaptive_drop(level, band) >= adaptive_drop(level, band + 1), "level {level} band {band}");
            }
            if level < MOST_PRESSURE {
                for band in 0..=3 {
                    assert!(adaptive_drop(level, band) <= adaptive_drop(level + 1, band));
                }
            }
        }
        assert_eq!((0..=3).map(|b| adaptive_drop(0, b)).collect::<Vec<_>>(), [0, 0, 0, 0]);
        assert_eq!((0..=3).map(|b| adaptive_drop(1, b)).collect::<Vec<_>>(), [1, 1, 0, 0]);
        assert_eq!((0..=3).map(|b| adaptive_drop(MOST_PRESSURE, b)).collect::<Vec<_>>(), [2, 2, 2, 2]);
    }

    #[test]
    fn a_card_with_room_is_never_thinned() {
        let mut p = Pressure::default();
        assert!(run(&mut p, CALM, 10_000).is_empty());
        assert!(run(&mut p, Sample { refused: 0, pool_milli: 950, card_over: false, card_far: false, past_budget: false, protect_near: false }, 10_000).is_empty());
        assert_eq!(p.level, 0);
    }

    #[test]
    fn refusals_raise_fast_and_calm_lowers_slowly() {
        let mut p = Pressure::default();
        assert_eq!(run(&mut p, PRESSED, RAISE_FRAMES * MOST_PRESSURE), [1, 2, 3, 4]);
        // Held at the most.
        assert!(run(&mut p, PRESSED, 1000).is_empty());
        // A full pool that takes what it asks for holds the level.
        assert!(run(&mut p, Sample { refused: 0, pool_milli: 990, card_over: false, card_far: false, past_budget: false, protect_near: false }, 10_000).is_empty());
        assert_eq!(run(&mut p, CALM, LOWER_FRAMES - 1), Vec::<u32>::new());
        assert_eq!(run(&mut p, CALM, 1), [3]);
        // The card past its target presses as refusals do.
        let mut q = Pressure::default();
        assert_eq!(run(&mut q, Sample { refused: 0, pool_milli: 500, card_over: true, card_far: false, past_budget: false, protect_near: false }, RAISE_FRAMES), [1]);
    }

    #[test]
    fn a_small_cards_target_leaves_a_thirty_second_of_its_budget() {
        let f = |budget: u64| Figures { budget, system: budget, used: 0 };
        // A 6 GB laptop's budget: 5226 MB, the target 163 MB under it.
        assert_eq!(f(5226 << 20).target() >> 20, 5226 - 5226 / 32 - 1);
        // A small budget keeps the least margin.
        assert_eq!(f(4096 << 20).target(), (4096 - 160) << 20);
        // A large one a thirty-second.
        assert_eq!(f(16 << 30).target(), (16 << 30) - (512 << 20));
    }

    #[test]
    fn the_card_past_its_target_thins_far_bands_only_and_holds() {
        const OVER: Sample = Sample { refused: 0, pool_milli: 500, card_over: true, card_far: false, past_budget: false, protect_near: false };
        let mut p = Pressure::default();
        // Raised to the card's most and held there, however long.
        assert_eq!(run(&mut p, OVER, 100_000), (1..=CARD_OVER_MOST).collect::<Vec<_>>());
        // Refusals raise past it; the card past its target alone then
        // lowers back to its most, not below.
        let hot = Sample { refused: 5, pool_milli: 1000, card_over: true, card_far: false, past_budget: false, protect_near: false };
        assert_eq!(run(&mut p, hot, RAISE_FRAMES * 2), [3, 4]);
        let levels = run(&mut p, OVER, 1_000_000);
        assert_eq!(levels.last(), Some(&CARD_OVER_MOST));
        assert!(levels.iter().all(|&l| l >= CARD_OVER_MOST));
    }

    #[test]
    fn the_near_band_protected_stays_off_the_refusals_while_the_card_has_room() {
        let mut p = Pressure::default();
        let retries = Sample { refused: 1000, pool_milli: 1000, card_over: false, card_far: false, past_budget: false, protect_near: true };
        // Refusals thin the far and middle bands (levels 1 and 2), then hold there.
        assert_eq!(run(&mut p, retries, 10_000), [1, 2]);
        assert_eq!(adaptive_drop(p.level, 3), 0);
        // Without the protection (the card lost its room) they go on to the top.
        let open = Sample { protect_near: false, ..retries };
        assert_eq!(run(&mut p, open, 1 + 2 * RAISE_FRAMES), [3, 4]);
        // The protection back, the calm comes through the refusals above level 2.
        assert_eq!(run(&mut p, retries, 2 * LOWER_FRAMES + 2), [3, 2]);
    }

    #[test]
    fn only_automatic_limits_with_a_full_card_reserve_protect_near_detail() {
        let budget = 7256 << 20;
        let mut f = Figures { budget, system: budget, used: 5087 << 20 };
        assert!(protect_near(true, 0, Some(f)));
        assert!(!protect_near(false, 0, Some(f)));
        assert!(!protect_near(true, 1, Some(f)));
        assert!(!protect_near(true, 0, None));
        f.used = f.target() - f.reserve();
        assert!(protect_near(true, 0, Some(f)));
        f.used += 1;
        assert!(!protect_near(true, 0, Some(f)));
        f.used = u64::MAX;
        assert!(!protect_near(true, 0, Some(f)));
    }

    #[test]
    fn the_card_far_past_its_target_raises_one_level_more_and_holds() {
        const FAR: Sample = Sample { refused: 0, pool_milli: 500, card_over: true, card_far: true, past_budget: false, protect_near: false };
        let mut p = Pressure::default();
        assert_eq!(run(&mut p, FAR, 100_000), (1..=CARD_FAR_MOST).collect::<Vec<_>>());
        // Back to merely over its target: it settles at the over-target most, not at 0.
        const OVER: Sample = Sample { refused: 0, pool_milli: 500, card_over: true, card_far: false, past_budget: false, protect_near: false };
        let levels = run(&mut p, OVER, 1_000_000);
        assert_eq!(levels.last(), Some(&CARD_OVER_MOST));
        assert!(levels.iter().all(|&l| l >= CARD_OVER_MOST));
    }

    #[test]
    fn a_lowering_undone_soon_after_asks_for_a_longer_calm() {
        let mut p = Pressure::default();
        run(&mut p, PRESSED, RAISE_FRAMES * 2);
        assert_eq!(p.level, 2);
        assert_eq!(run(&mut p, CALM, LOWER_FRAMES), [1]);
        // Pressed again at once: a bounce.
        assert_eq!(run(&mut p, PRESSED, RAISE_FRAMES), [2]);
        assert_eq!(p.bounces, 1);
        assert!(run(&mut p, CALM, LOWER_FRAMES * 2 - 1).is_empty());
        assert_eq!(run(&mut p, CALM, 1), [1]);
        // Bounces are bounded.
        for _ in 0..10 {
            run(&mut p, PRESSED, RAISE_FRAMES);
            run(&mut p, CALM, LOWER_FRAMES << MOST_BOUNCES);
        }
        assert!(p.bounces <= MOST_BOUNCES);
    }
}

/// How long figures are held when no frame begins (a load).
const HELD: Duration = Duration::from_millis(50);

/// The last look at the system: the frame and the time of it, what it
/// gave, and the bytes of the streamed textures' heaps then.
struct Look {
    frame: u64,
    at: Option<Instant>,
    figures: Option<Figures>,
    heaps: u64,
}

static LOOK: Mutex<Look> = Mutex::new(Look { frame: 0, at: None, figures: None, heaps: 0 });

/// The figures of this frame and the streamed textures' heaps' bytes at the
/// look that gave them; the system is asked at the first call of a frame
/// (and after [`HELD`] where none begins). `None`: the system reports none.
fn look() -> (Option<Figures>, u64) {
    let frame = crate::frame::current();
    let mut l = LOOK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if l.at.is_some_and(|at| l.frame == frame && at.elapsed() < HELD) {
        return (l.figures, l.heaps);
    }
    let asked = ASKED.load(Relaxed);
    // What the card really holds of ours, where the system counts more (`LARP_CARD_RESIDENT`,
    // read on a thread of its own): the budget goes by the lower of the two.
    crate::cardheld::start();
    let held = crate::cardheld::room();
    let previous = l.figures;
    l.figures = crate::host::host().and_then(|h| {
        let [system, used, ..] = h.video_memory()?;
        // Some Radeon drivers briefly report a zero budget during a transition.
        // Keep the previous valid budget until DXGI can supply another one.
        let system = if system == 0 && h.is_amd() {
            previous.filter(|sample| sample.system != 0)?.system
        } else {
            system
        };
        Some(Figures {
            budget: crate::cardheld::budget_with_room(if asked == 0 { system } else { system.min(asked) }, held),
            system,
            used,
        })
    });
    l.heaps = crate::texheap::bytes().map_or(0, |[heaps, _]| heaps);
    PLACED_SINCE.store(0, Relaxed);
    (l.frame, l.at) = (frame, Some(Instant::now()));
    add(LOOKS, 1);
    if l.figures.is_some_and(|f| f.used > f.target()) {
        add(LOOKS_OVER, 1);
    }
    (l.figures, l.heaps)
}

/// The card's memory as the layer goes by it this frame; `None`: the
/// system reports no figures.
pub(crate) fn figures() -> Option<Figures> {
    look().0
}

/// Last available sample for logging. Calling look here could refresh the
/// budget and reset the allocation counters just to produce a report.
pub(crate) fn last_figures() -> Option<Figures> {
    LOOK.try_lock().ok()?.figures
}

/// The texture detail the player asked for (`larp_game` `settings.rs`
/// `Target::TextureDetail`): how many levels below the title's choice every
/// streamed texture is asked for, 0 to 2. The title's own band choice is
/// replaced whole by one that takes this many bands off its answer
/// (`apps/larp` `hooks.rs` `stream_band`); the title then drops the
/// levels through its own jobs and sets its own views. Textures loaded
/// whole with their resource have no bands and keep every level.
static TEXTURE_DROP: AtomicU64 = AtomicU64::new(0);

/// Whether the title's band choice is the layer's (`stream_band` placed).
static TEXTURE_DROP_PLACED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The player's texture detail: `levels` below the title's choice.
pub fn ask_texture_drop(levels: u32) {
    let levels = levels.min(MOST_TEXTURE_DROP);
    if TEXTURE_DROP.swap(u64::from(levels), Relaxed) != u64::from(levels) {
        tracing::info!("card memory: streamed textures {levels} levels below the title's choice");
    }
}

/// The most levels [`ask_texture_drop`] takes: the bands are four, and the
/// coarsest stays.
const MOST_TEXTURE_DROP: u32 = 2;

/// The levels below the title's choice; read at every band the title
/// chooses.
pub fn texture_drop() -> u32 {
    TEXTURE_DROP.load(Relaxed) as u32
}

/// The levels below the title's choice for a texture the title put in
/// `band` (0 the coarsest, 3 the finest and nearest): the player's texture
/// detail, or the streaming pressure's where that asks for more
/// ([`Pressure`]). Called at every band the title chooses; the pressure is
/// stepped by the frame ([`pressure_tick`]), not here: the title chooses
/// bands only when it looks at a texture again, which may be seldom.
pub fn band_drop(band: u32) -> u32 {
    BAND_CALLS.fetch_add(1, Relaxed);
    texture_drop().max(adaptive_drop(PRESSURE_LEVEL.load(Relaxed) as u32, band))
}

/// Bands chosen since the start, for the pressure's periodic line.
static BAND_CALLS: AtomicU64 = AtomicU64::new(0);

/// The levels the streaming pressure `level` takes off a texture in `band`:
/// the farthest bands first, the nearest last, so what is in front of the
/// camera keeps its detail longest.
///
/// | level | bands 0-1 (far) | band 2 | band 3 (near) |
/// |-------|-----------------|--------|---------------|
/// | 0     | 0               | 0      | 0             |
/// | 1     | 1               | 0      | 0             |
/// | 2     | 1               | 1      | 0             |
/// | 3     | 2               | 1      | 1             |
/// | 4     | 2               | 2      | 2             |
pub(crate) fn adaptive_drop(level: u32, band: u32) -> u32 {
    let far = band <= 1;
    match level {
        0 => 0,
        1 => u32::from(far),
        2 => u32::from(band <= 2),
        3 => 1 + u32::from(far),
        _ => MOST_TEXTURE_DROP,
    }
}

/// The streaming pressure: how far the streamed textures are thinned below
/// the title's choice, by distance ([`adaptive_drop`]), so the title's
/// streamed pool and the card hold what is near and needed now.
///
/// The title's streaming is sized for a console's memory. On a small card
/// its pool fills, and the title then retries the loads refused at the
/// pool's budget without end: tens of millions of refusals a minute, each
/// under its pager's lock, the CPU spent on them and the refused models
/// (roads, faces) and their lighting left out (#3080). Thinning far textures
/// gives that room back to what is near, which the title then streams by its
/// own jobs; its own priorities and prefetch by motion stay its own.
///
/// Stepped once a frame: up one level after [`RAISE_FRAMES`] frames in a row
/// with refusals at the pool's budget or the card's use past its target;
/// down one after a calm of [`LOWER_FRAMES`] frames. With measured card
/// headroom, a full pool can count as calm if its requests are being served. The calm
/// asked for doubling each time a lowering is undone soon after
/// ([`BOUNCE_FRAMES`]), up to [`MOST_BOUNCES`] doublings. A card with room
/// stays at level 0: nothing changes there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pressure {
    pub(crate) level: u32,
    /// Frames in a row under pressure, and calm.
    hot: u32,
    calm: u32,
    /// Lowerings undone soon after, which lengthen the calm asked for.
    bounces: u32,
    /// Frames since the last lowering (saturating).
    since_lower: u32,
}

/// One frame's figures for [`Pressure::step`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sample {
    /// Hand-outs refused at the pool's budget or for room since the last step.
    pub(crate) refused: u64,
    /// The pool's use in thousandths of its budget.
    pub(crate) pool_milli: u64,
    /// The card's use is past the layer's target.
    pub(crate) card_over: bool,
    /// The card's use is far past the target ([`CARD_FAR_BYTES`]): its textures are paged over the bus.
    pub(crate) card_far: bool,
    /// The card's use is past the system's budget itself, and `LARP_PRESSURE_PAST_BUDGET=1`
    /// ([`past_budget_on`]): every band may be thinned.
    pub(crate) past_budget: bool,
    /// `LARP_PRESSURE_PROTECT_NEAR=1` ([`protect_near`]): the pool's budget is the automatic one, no
    /// hand-out was refused for room and the card holds its reserve under the target: refusals at
    /// the budget then thin only the far and middle bands, and the nearest bands' level is not held up.
    pub(crate) protect_near: bool,
}

/// Whether the near band is protected while the card has room (allan v44, Legend 0.3.0), as
/// `LARP_PRESSURE_PROTECT_NEAR=1`. Off by default in LX (the pressure is as before); to test A/B.
fn protect_near_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_PRESSURE_PROTECT_NEAR").is_ok_and(|v| v.trim() == "1"))
}

/// The near band is protected: the budget is the automatic one (the title retries the loads it
/// refuses by itself, which thinning the near bands does not help), no hand-out was refused for
/// room, and the card's use and its reserve are within the target.
fn protect_near(automatic: bool, room_refusals: u64, card: Option<Figures>) -> bool {
    automatic
        && room_refusals == 0
        && card.is_some_and(|f| f.used.saturating_add(f.reserve()) <= f.target())
}

pub(crate) const MOST_PRESSURE: u32 = 4;
/// The most the card past its target raises the pressure to (far and middle
/// bands thinned, the nearest whole).
const CARD_OVER_MOST: u32 = 2;
/// The most a card far past its target raises the pressure to: an 8 GB card some 0.5 GB or more
/// over its budget pages textures over the bus and drops to single-digit frame rates, which a
/// blurred nearest band costs less than.
const CARD_FAR_MOST: u32 = 3;
/// How far past the target the card is "far" past it.
pub(crate) const CARD_FAR_BYTES: u64 = 512 << 20;
const RAISE_FRAMES: u32 = 8;
const LOWER_FRAMES: u32 = 450;
const BOUNCE_FRAMES: u32 = 300;
const MOST_BOUNCES: u32 = 3;

/// [`CARD_OVER_MOST`], or `LARP_CARD_OVER_MOST=<2..4>` (off unless set; after aura 69daa8b, which
/// raises cards under 7 GB to 3).
fn card_over_most() -> u32 {
    static MOST: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MOST.get_or_init(|| {
        let most = parse_over_most(std::env::var("LARP_CARD_OVER_MOST").ok().as_deref());
        if most != CARD_OVER_MOST {
            tracing::info!(most, "streaming pressure: the card past its target raises to this level (LARP_CARD_OVER_MOST)");
        }
        most
    })
}

fn parse_over_most(value: Option<&str>) -> u32 {
    value.and_then(|v| v.trim().parse().ok()).filter(|n| (CARD_OVER_MOST..=MOST_PRESSURE).contains(n)).unwrap_or(CARD_OVER_MOST)
}

/// [`BOUNCE_FRAMES`], or twice it with `LARP_PRESSURE_BOUNCE_WIDE=1` (allan v53).
fn bounce_frames() -> u32 {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let wide = crate::perf_flags::env_bool_opt_in(&ON, "LARP_PRESSURE_BOUNCE_WIDE", "slower pressure oscillations also held longer");
    if wide { BOUNCE_FRAMES * 2 } else { BOUNCE_FRAMES }
}

impl Default for Pressure {
    fn default() -> Self {
        Self::NEW
    }
}

impl Pressure {
    /// At level 0, with no lowering behind it.
    const NEW: Pressure = Pressure { level: 0, hot: 0, calm: 0, bounces: 0, since_lower: u32::MAX };

    /// Steps by one frame's figures; the new level if it changed.
    pub(crate) fn step(&mut self, s: Sample, full_pool_calm: bool) -> Option<u32> {
        self.since_lower = self.since_lower.saturating_add(1);
        // The card past its target raises only to CARD_OVER_MOST and holds
        // there: much of its use is no streamed texture's (the runtime's,
        // the title's targets and geometry), and thinning the near ones for
        // it would leave them blurred for good. Refusals raise to the top.
        // Past the budget itself (opt-in), every band.
        let cap = if s.past_budget {
            MOST_PRESSURE
        } else if s.card_far {
            CARD_FAR_MOST.max(card_over_most())
        } else {
            card_over_most()
        };
        let card_pressed = s.card_over && self.level < cap;
        // Past the middle bands, refusals at an automatic budget do not raise it while the card
        // has room (`Sample::protect_near`).
        let can_thin = self.level < card_over_most() || !s.protect_near;
        let pressed = (s.refused > 0 && can_thin) || card_pressed;
        if pressed {
            self.calm = 0;
            self.hot += 1;
            if self.hot >= RAISE_FRAMES && self.level < MOST_PRESSURE {
                self.hot = 0;
                if self.since_lower <= bounce_frames() {
                    self.bounces = (self.bounces + 1).min(MOST_BOUNCES);
                }
                self.level += 1;
                return Some(self.level);
            }
            return None;
        }
        self.hot = 0;
        // With the near band protected, the refusals that did not press hold the level too, but
        // not above the middle bands, where the calm counts through them.
        let recovering_near = s.protect_near && self.level > card_over_most();
        let pool_holds = s.pool_milli >= 900 && (!full_pool_calm || s.card_over);
        if !recovering_near && (s.refused > 0 || pool_holds || (s.card_over && self.level <= cap)) {
            self.calm = 0;
            return None;
        }
        self.calm += 1;
        if self.level > 0 && self.calm >= LOWER_FRAMES << self.bounces {
            self.calm = 0;
            self.level -= 1;
            self.since_lower = 0;
            if self.level == 0 {
                self.bounces = self.bounces.saturating_sub(1);
            }
            return Some(self.level);
        }
        None
    }
}

/// [`Pressure::level`], read at every band.
static PRESSURE_LEVEL: AtomicU64 = AtomicU64::new(0);
/// The frame the pressure was last stepped in.
static PRESSURE_FRAME: AtomicU64 = AtomicU64::new(u64::MAX);
/// The pressure and the refusal count at its last step.
static PRESSURE: Mutex<(Pressure, u64)> = Mutex::new((Pressure::NEW, 0));

/// Whether the streaming pressure may thin far textures: `LARP_STREAM_PRESSURE=0` keeps it at
/// level 0 (the title's own choice of detail); the elastic budget and the summary line go on.
fn pressure_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = !std::env::var("LARP_STREAM_PRESSURE").is_ok_and(|v| v.trim() == "0");
        tracing::info!(on, "streaming pressure: far streamed textures may be thinned (LARP_STREAM_PRESSURE)");
        on
    })
}

/// Clancy 1.9.9 allows a full, healthy cache to lower streaming pressure.
/// The LX additionally requires measured room for its VRAM reserve.
fn full_pool_calm_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = !std::env::var("LARP_STREAM_FULL_POOL_CALM").is_ok_and(|v| v.trim() == "0");
        tracing::info!(on, "streaming pressure: a full pool with headroom can recover (LARP_STREAM_FULL_POOL_CALM)");
        on
    })
}

/// Whether the card past the system's budget itself raises the pressure to every level:
/// opt-in in LX (`LARP_PRESSURE_PAST_BUDGET=1`); upstream does it wherever the pressure is on.
/// Past the budget the system moves the process's memory out to the machine's RAM and frames
/// stall; the nearest textures are thinned too then.
fn past_budget_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_PRESSURE_PAST_BUDGET").is_ok_and(|v| v.trim() == "1"))
}

/// Steps the pressure once for the title's frame `frame`; called as the
/// frame begins (`crate::frame`). A second call for the same frame does
/// nothing.
pub(crate) fn pressure_tick(frame: u64) {
    let last = PRESSURE_FRAME.load(Relaxed);
    if last == frame || PRESSURE_FRAME.compare_exchange(last, frame, Relaxed, Relaxed).is_err() {
        return;
    }
    let Some((refused_total, used, budget)) = crate::pager::pressure_sample() else { return };
    let Ok(mut g) = PRESSURE.try_lock() else { return };
    let (p, seen) = &mut *g;
    let refused = refused_total.saturating_sub(*seen);
    *seen = refused_total;
    let f = figures();
    let over_target = f.map_or(0, |f| f.used.saturating_sub(f.target()));
    let card_over = over_target != 0;
    let card_far = over_target > CARD_FAR_BYTES;
    let past_budget = past_budget_on() && f.is_some_and(|f| f.used > f.budget);
    let total_for_room = crate::pager::refused_for_room();
    let for_room = total_for_room.saturating_sub(SEEN_FOR_ROOM.swap(total_for_room, Relaxed));
    let protect = protect_near_on() && protect_near(crate::pager::budget_automatic(), for_room, f);
    // The elastic budget (`LARP_ELASTIC_BUDGET=1`) follows the pool's use down, so against
    // the budget alone the pool reads as full for good and the level never comes back
    // down; and a refusal the budget rises for is no shortage. With it off the roof is
    // the budget.
    let total_for_budget = crate::pager::refused_for_budget();
    let for_budget = total_for_budget.saturating_sub(SEEN_FOR_BUDGET.swap(total_for_budget, Relaxed));
    let (grows, roof) = f
        .and_then(|f| crate::pager::elastic_room(used, budget, f.used, texture_heap_room(), f.target()))
        .unwrap_or((false, budget));
    let short = if grows { refused.saturating_sub(for_budget) } else { refused };
    let pool_milli = if roof == 0 { 0 } else { (u128::from(used) * 1000 / u128::from(roof)) as u64 };
    if frame.is_multiple_of(SUMMARY_FRAMES) {
        summary(p.level, used, budget, refused);
    }
    if frame % 600 == 0 {
        tracing::debug!(
            level = p.level,
            pool_mb = used >> 20,
            budget_mb = budget >> 20,
            refused,
            card_over,
            bands = BAND_CALLS.load(Relaxed),
            "streaming pressure"
        );
    }
    let full_pool_calm = full_pool_calm_on() && refused == 0
        && f.is_some_and(|card| card.used.saturating_add(card.reserve()) <= card.target());
    let sample = Sample { refused: short, pool_milli, card_over, card_far, past_budget, protect_near: protect };
    if let Some(level) = pressure_on().then(|| p.step(sample, full_pool_calm)).flatten() {
        PRESSURE_LEVEL.store(u64::from(level), Relaxed);
        tracing::info!(
            level,
            pool_mb = used >> 20,
            budget_mb = budget >> 20,
            refused,
            card_over,
            "streaming pressure: far streamed textures thinned to level {level} of {MOST_PRESSURE} (0: as the title \
             chooses); the nearest keep their detail longest"
        );
    }
    drop(g);
    // The pool's budget follows a new scene's demand while the card has room
    // (`crate::pager` "The elastic budget"), outside the pressure's lock.
    if let Some(f) = figures() {
        crate::pager::elastic_tick(f.used, texture_heap_room(), f.target());
    }
}

/// [`crate::pager::refused_for_room`] at the last [`pressure_tick`].
static SEEN_FOR_ROOM: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// [`crate::pager::refused_for_budget`] at the last [`pressure_tick`].
static SEEN_FOR_BUDGET: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Free space in the texture heaps the pool's next textures are placed in,
/// less one heap (the allocator keeps one empty): room under the card's
/// target for the elastic budget (`crate::pager`).
fn texture_heap_room() -> u64 {
    crate::texheap::bytes().map_or(0, |[heaps, taken]| {
        heaps.saturating_sub(taken).saturating_sub(crate::texheap::block())
    })
}

/// Frames between two [`summary`] lines (about half a minute at 30).
const SUMMARY_FRAMES: u64 = 900;

/// The card's memory in one line, in every build: the use against the
/// budget and target, the streamed textures' heaps and what they hold, the
/// compaction (`crate::mips` `compact`), the pool and the pressure. The
/// figures a run on a small card is judged by.
fn summary(level: u32, pool: u64, pool_budget: u64, refused: u64) {
    let mb = |b: u64| b >> 20;
    let Some(f) = figures() else { return };
    let (heaps, taken) = crate::texheap::blocks()
        .zip(crate::texheap::bytes())
        .map_or((0, 0), |([_, pooled, all], [_, taken])| (pooled, taken.saturating_sub(all.saturating_sub(pooled))));
    let [moved, moved_bytes, dropped, no_room] = crate::mips::compacted();
    let a = crate::hostmem::now();
    let pools = a
        .largest(crate::hostmem::Place::Card)
        .iter()
        .map(|(pool, bytes)| format!("{pool:?} {}", mb(*bytes)))
        .collect::<Vec<_>>()
        .join(", ");
    let free = mb(a.free[crate::hostmem::Place::Card as usize]);
    // What waits for live lists before it goes (`crate::host::retire_as`, the hold of heaps):
    // objects and bytes now, the most bytes ever, bytes that waited since the start.
    let [held, held_bytes, held_peak, _, held_total] = crate::host::held_for_lists();
    tracing::info!(
        pools = %pools,
        free_in_layer_heaps_mb = free,
        card_mb = mb(f.used),
        budget_mb = mb(f.budget),
        target_mb = mb(f.target()),
        heaps_mb = mb(heaps),
        taken_mb = mb(taken),
        kept_mb = mb(crate::mips::kept_bytes()),
        moved,
        moved_mb = mb(moved_bytes),
        dropped,
        no_room,
        pool_mb = mb(pool),
        pool_budget_mb = mb(pool_budget),
        refused,
        level,
        // (Each host pipeline's code lies in the card's memory in no pool:
        // what the driver holds grows with them.)
        pipelines = { let [made, loaded, ..] = crate::pipeline::host_counts(); made + loaded },
        held_for_lists = held,
        held_for_lists_mb = mb(held_bytes),
        held_for_lists_peak_mb = mb(held_peak),
        held_for_lists_total_mb = mb(held_total),
        on_card_mb = crate::cardheld::seen().map(|[on, _]| mb(on)),
        off_card_mb = crate::cardheld::seen().map(|[_, off]| mb(off)),
        card_room_mb = crate::cardheld::room().map(mb),
        "card memory summary"
    );
}

/// The streaming pressure's level now, for the menu and the panel.
pub fn pressure_level() -> u32 {
    PRESSURE_LEVEL.load(Relaxed) as u32
}

// ---------------------------------------------------------------------------
// The minute's streaming figures, at INFO in every build (Clancy 1.9.2): the session
// watch's minute line (`crate::sessionwatch`) ends with them, so a player's log shows
// whether textures wait for the pool's budget, for the pressure or for storage.

/// DirectStorage requests done since the start, and of them failed ([`storage_request_done`]).
static STORAGE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// The totals at the last minute's line: refusals, storage done, failed.
static MINUTE_SEEN: Mutex<[u64; 3]> = Mutex::new([0; 3]);

/// A DirectStorage request ended, `ok` or not (`larp_hle` dstorage, on its worker).
pub fn storage_request_done(ok: bool) {
    STORAGE[0].fetch_add(1, Relaxed);
    if !ok {
        STORAGE[1].fetch_add(1, Relaxed);
    }
}

/// The minute's streaming figures since the last call, on one line for the session watch's
/// minute line: the pool's use and budget, the hand-outs refused in the minute, the pressure's
/// level (or off), and the DirectStorage requests done (and failed, where any).
pub(crate) fn stream_minute() -> String {
    let sample = crate::pager::pressure_sample();
    let now = [
        sample.map_or(0, |s| s.0),
        STORAGE[0].load(Relaxed),
        STORAGE[1].load(Relaxed),
    ];
    let mut seen = MINUTE_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let d: Vec<u64> = now.iter().zip(seen.iter()).map(|(n, s)| n.saturating_sub(*s)).collect();
    *seen = now;
    drop(seen);
    let mb = |b: u64| b >> 20;
    let pool = sample.map_or_else(|| "pool not open".to_owned(), |(_, used, budget)| format!("pool {} of {} MB", mb(used), mb(budget)));
    let level = if pressure_on() { format!("{} of {MOST_PRESSURE}", pressure_level()) } else { "off".to_owned() };
    let failed = if d[2] > 0 { format!(" ({} failed)", d[2]) } else { String::new() };
    format!(
        "streaming: {pool}, {} refused this minute, pressure level {level}, DirectStorage {} requests done{failed}",
        d[0], d[1]
    )
}

/// The title's band choice is the layer's: [`ask_texture_drop`] reaches it.
pub fn texture_drop_placed() {
    TEXTURE_DROP_PLACED.store(true, Relaxed);
}

/// The texture detail's line for the menu: empty when it takes effect.
pub fn texture_drop_status() -> String {
    if TEXTURE_DROP_PLACED.load(Relaxed) {
        String::new()
    } else {
        larp_core::i18n::text("status.texture_drop_inactive").to_owned()
    }
}

/// Whether the streamed textures' heaps may grow by `bytes`: the use, with
/// what those heaps grew by since the frame's look, stays at or under the
/// target with one more block available for a required texture. A required
/// texture can still grow the pool after the non-growing allocation retries.
pub(crate) fn may_grow(bytes: u64) -> bool {
    let (Some(f), at_look) = look() else { return false };
    let mut grown = crate::texheap::bytes().map_or(0, |[heaps, _]| heaps.saturating_sub(at_look));
    // `LARP_GROW_COUNTS_PLACED=1` (vodka 19c68e6): the copies admitted to the card since the look
    // ([`may_place`]) are counted too.
    static PLACED_TOO: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if crate::perf_flags::env_bool_opt_in(&PLACED_TOO, "LARP_GROW_COUNTS_PLACED", "admitted copies count against texture heap growth") {
        grown = grown.saturating_add(PLACED_SINCE.load(Relaxed));
    }
    f.can_grow(grown, bytes)
}

/// Whether a copy of title memory of `bytes` may be made in the card's
/// memory instead of the PC's (`crate::shadow`): with it the use stays
/// under four fifths of the budget. Copies are made as the world loads,
/// before its textures and targets are on the card: the fifth is theirs.
/// With no figures, it may. What was allowed since the frame's look is
/// counted with the use: a load makes many copies between two looks.
pub(crate) fn may_place(bytes: u64) -> bool {
    let Some(f) = figures() else { return true };
    // `LARP_PLACE_AT_RESET=1` (off unless set, jaxe v2026.12.15.3 from larp 1.3.2-rc.4): for
    // [`RESET_GRACE`] after a frame reset other than the first (the upscaler or its quality changed
    // mid-game) the line is the target, by the use at the reset: the title makes its render-size set
    // again while the old one is still released, so the use is past the budget for seconds and every
    // copy went to PC memory for the rest of the run.
    if let Some(at_reset) = after_reset() {
        let room = f.target().saturating_sub(f.used.min(at_reset));
        let may = PLACED_SINCE_RESET
            .fetch_update(Relaxed, Relaxed, |placed| placed.checked_add(bytes).filter(|&total| total <= room))
            .is_ok();
        if may {
            PLACED_SINCE.fetch_add(bytes, Relaxed);
        }
        return may;
    }
    let capacity = (f.budget / 10 * 8).saturating_sub(f.used);
    PLACED_SINCE
        .fetch_update(Relaxed, Relaxed, |placed| placed.checked_add(bytes).filter(|&total| total <= capacity))
        .is_ok()
}

/// How long after a frame reset [`may_place`] goes by the use at the reset (`LARP_PLACE_AT_RESET`).
const RESET_GRACE: std::time::Duration = std::time::Duration::from_secs(20);
static RESETS: AtomicU64 = AtomicU64::new(0);
static GRACE: std::sync::Mutex<Option<(Instant, u64)>> = std::sync::Mutex::new(None);
static GRACE_SET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static PLACED_SINCE_RESET: AtomicU64 = AtomicU64::new(0);

/// The title's frame reset (`crate::dlss::resetting`): with `LARP_PLACE_AT_RESET=1`, after the first,
/// copies are placed by the use before it for [`RESET_GRACE`] ([`may_place`]).
pub(crate) fn frame_reset() {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::env::var("LARP_PLACE_AT_RESET").is_ok_and(|v| {
            let v = v.trim();
            v == "1" || v.eq_ignore_ascii_case("on") || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes")
        })
    });
    if !*ON {
        return;
    }
    let n = RESETS.fetch_add(1, Relaxed) + 1;
    if n < 2 {
        return;
    }
    let Some(f) = figures() else { return };
    PLACED_SINCE_RESET.store(0, Relaxed);
    *GRACE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some((Instant::now(), f.used));
    GRACE_SET.store(true, Relaxed);
    tracing::info!(
        "card memory: frame reset {n} at a use of {} MB of a target of {} MB: for {} s copies of title memory are \
         placed on the card up to the target (LARP_PLACE_AT_RESET)",
        f.used >> 20,
        f.target() >> 20,
        RESET_GRACE.as_secs()
    );
}

/// The use at the last frame reset, while within [`RESET_GRACE`] of it.
fn after_reset() -> Option<u64> {
    if !GRACE_SET.load(Relaxed) {
        return None;
    }
    let g = GRACE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let within = g.and_then(|(at, used)| (at.elapsed() < RESET_GRACE).then_some(used));
    if within.is_none() {
        GRACE_SET.store(false, Relaxed);
    }
    within
}

/// `LARP_VRAM_TARGET_PCT` (50 to 95), read once.
fn target_pct() -> Option<u64> {
    static PCT: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *PCT.get_or_init(|| {
        let pct = std::env::var("LARP_VRAM_TARGET_PCT").ok()?.trim().parse::<u64>().ok()?.clamp(50, 95);
        tracing::info!(pct, "card memory: target {pct}% of the budget at most (LARP_VRAM_TARGET_PCT)");
        Some(pct)
    })
}

/// Whether the host copies of the title's alias pool share memory as the
/// title's resources share pages (`crate::poolheap`): on a card whose
/// budget is under [`SHARE_UNDER`]. Sharing saves memory and nothing else,
/// so a card with room keeps a host copy of its own for each resource.
/// `LARP_ALIAS_SHARE=1` or `0` (also `true`/`on`/`yes` or `false`/`off`/`no`)
/// says it for the run, whatever the card.
pub(crate) fn share_pool() -> bool {
    static ASKED: std::sync::LazyLock<Option<bool>> =
        std::sync::LazyLock::new(|| parse_alias_share_override(std::env::var_os("LARP_ALIAS_SHARE").as_deref()));
    // By the first figures there are, and then for the run: the budget
    // moves while the title runs, and a pool laid out is not taken apart.
    static BY_BUDGET: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    ASKED.unwrap_or_else(|| match BY_BUDGET.get() {
        Some(&share) => share,
        None => figures().is_some_and(|f| *BY_BUDGET.get_or_init(|| f.budget < SHARE_UNDER)),
    })
}

/// Whether the small host copies are packed into heaps they share
/// (`crate::copyheaps`): on an AMD card whose budget is under
/// [`SHARE_UNDER`], on Windows ([`packs_on`]), where a committed buffer of
/// 64 KiB takes 256 KiB. Packing saves memory and nothing else, so other
/// cards make each copy committed. `LARP_PACK_COPIES=1` or `0` says it for
/// the run, whatever the card.
pub(crate) fn pack_copies() -> bool {
    static ASKED: std::sync::LazyLock<Option<bool>> =
        std::sync::LazyLock::new(|| match std::env::var("LARP_PACK_COPIES").as_deref() {
            Ok("1") => Some(true),
            Ok("0") => Some(false),
            _ => None,
        });
    // By the first figures there are, and then for the run, as
    // [`share_pool`].
    static BY_CARD: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    ASKED.unwrap_or_else(|| match BY_CARD.get() {
        Some(&pack) => pack,
        None => figures().is_some_and(|f| {
            *BY_CARD.get_or_init(|| {
                packs_on(crate::host::host().is_some_and(|h| h.is_amd()), crate::host::on_wine(), f.budget)
            })
        }),
    })
}

/// [`pack_copies`]' rule by the card: an AMD card's, with a budget under
/// [`SHARE_UNDER`], on Windows' own driver. Under Wine the calls go to
/// vkd3d-proton, whose small committed buffers were not measured, so there
/// each copy stays committed (`LARP_PACK_COPIES=1` still packs them).
fn packs_on(amd: bool, wine: bool, budget: u64) -> bool {
    amd && !wine && budget < SHARE_UNDER
}

/// A switch `name` that is on by default where the card's budget is under [`SHARE_UNDER`]
/// (e.g. 8 GB GPUs, as [`tight_budget`]) and off on a larger one; `0` or `1` says it for every
/// card. Settled once the card is known (off, and asked again, before).
pub(crate) fn small_card_switch(name: &'static str, cell: &std::sync::OnceLock<bool>) -> bool {
    if let Some(&on) = cell.get() {
        return on;
    }
    let on = match std::env::var(name).ok().as_deref().map(str::trim) {
        Some("0") => false,
        Some("1") => true,
        _ => match figures() {
            Some(f) => f.budget < SHARE_UNDER,
            None => return false,
        },
    };
    *cell.get_or_init(|| {
        tracing::info!(on, "{name}");
        on
    })
}

/// Whether the card's budget is under [`SHARE_UNDER`] (e.g. 8 GB GPUs),
/// independent of `LARP_ALIAS_SHARE`: the alias pool's heaps are then not
/// held at high residency priority (`larpcity/larp#4650`, as `skuza-oss/vodka`).
pub(crate) fn tight_budget() -> bool {
    static TIGHT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    match TIGHT.get() {
        Some(&tight) => tight,
        None => figures().is_some_and(|f| *TIGHT.get_or_init(|| f.budget < SHARE_UNDER)),
    }
}

/// Parses `LARP_ALIAS_SHARE` using the shared switch words (case-insensitive,
/// surrounding whitespace ignored). Blank or unrecognised values return `None`
/// so the automatic `< 10 GiB` budget rule applies.
fn parse_alias_share_override(value: Option<&std::ffi::OsStr>) -> Option<bool> {
    match larp_core::switch::word_in("LARP_ALIAS_SHARE", value, &["1", "true", "on", "yes", "0", "false", "off", "no"]) {
        Some("1" | "true" | "on" | "yes") => Some(true),
        Some("0" | "false" | "off" | "no") => Some(false),
        _ => None,
    }
}

/// The budget under which the alias pool's host copies share memory
/// ([`share_pool`]): as a Series S, with a host copy each, the layer held
/// 9.4 to 9.7 GB on the card. (The system's budget is under the card's
/// size: a card of 10 GB has about 9.)
const SHARE_UNDER: u64 = 10 << 30;

/// Whether the adapter or an explicit card budget caps memory below 10 GiB.
/// An unknown size stays unknown until the host can report it.
pub(crate) fn small_card(host: &crate::host::Host) -> Option<bool> {
    let memory = adapter_memory_with_requested_budget(host.adapter_memory());
    (memory != 0).then_some(memory < SHARE_UNDER)
}

/// Use the launch budget as a cap even on a larger adapter. A zero size is
/// unknown, so a known launch budget alone can still size the heaps.
pub(crate) fn adapter_memory_with_requested_budget(memory: u64) -> u64 {
    let requested = ASKED.load(Relaxed);
    if requested != 0 && (memory == 0 || requested < memory) { requested } else { memory }
}

/// The bytes [`may_place`] allowed since the last look at the system.
static PLACED_SINCE: AtomicU64 = AtomicU64::new(0);

// What was given up and what went past the target, since the last line.
const LOOKS: usize = 0;
const LOOKS_OVER: usize = 1;
/// Kept textures dropped for the target, and their bytes.
pub(crate) const KEPT_DROPPED: usize = 2;
pub(crate) const KEPT_DROPPED_BYTES: usize = 3;
/// Textures placed in a heap made past the target (no room in the heaps
/// there were), and textures larger than a heap, given one of their own.
pub(crate) const PAST_TARGET: usize = 4;
pub(crate) const OWN_HEAP: usize = 5;
/// Streamed textures placed; those of them placed on 4 KiB, and the bytes
/// that took less than the default alignment would have
/// (`crate::texheap`).
pub(crate) const PLACED: usize = 6;
pub(crate) const PLACED_SMALL: usize = 7;
pub(crate) const PLACED_SMALL_SAVED: usize = 8;
const COUNTS: usize = 9;

static COUNT: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

/// Counts `n` of `what` (one of the constants above).
pub(crate) fn add(what: usize, n: u64) {
    COUNT[what].fetch_add(n, Relaxed);
}

/// The budget's part of the account's line (`crate::hostmem` `line`), with
/// `kept` bytes of kept textures and the account `a`; the counts are since
/// the last call.
pub(crate) fn line(a: &crate::hostmem::Account, kept: u64) -> String {
    let c: [u64; COUNTS] = std::array::from_fn(|i| COUNT[i].swap(0, Relaxed));
    let mb = |b: u64| b >> 20;
    let Some(f) = figures() else {
        return "; the card's budget: the system reports no figures, so nothing is bounded".to_owned();
    };
    let mut by = [0u64; CLASSES.len()];
    for (pool, bytes) in a.largest(crate::hostmem::Place::Card) {
        by[class(pool) as usize] += bytes;
    }
    // The kept textures are the streamed pool's cache; the heaps' free
    // space is nobody's.
    let kept = kept.min(by[Class::TitleDemand as usize]);
    by[Class::TitleDemand as usize] -= kept;
    by[Class::Cache as usize] += kept + a.free[crate::hostmem::Place::Card as usize];
    let named: u64 = by.iter().sum();
    by[Class::Required as usize] += f.used.saturating_sub(named);
    let classes = CLASSES.iter().map(|&(class, name)| format!("{name} {}", mb(by[class as usize]))).collect::<Vec<_>>().join(", ");
    let heaps = crate::texheap::blocks().map_or(String::new(), |[blocks, pooled, all]| {
        let taken = crate::texheap::bytes().map_or(0, |[_, taken]| taken.saturating_sub(all.saturating_sub(pooled)));
        let [moved, moved_bytes, kept, refused] = crate::mips::compacted();
        format!(
            "; the streamed textures' heaps: {blocks} ({} MB total, up to {} MB each), {} MB of them taken, {} MB in \
             heaps of one texture; compacted since the start: {moved} textures moved ({} MB), {kept} kept ones dropped \
             from sparse heaps, {refused} moves with no room",
            mb(pooled),
            mb(crate::texheap::block()),
            mb(taken),
            mb(all.saturating_sub(pooled)),
            mb(moved_bytes)
        )
    });
    let target = f.target();
    let system_budget = match f.system_budget_left_mib() {
        Some(left) => format!("DXGI local budget {} MiB, {left} MiB remaining", mb(f.system)),
        None => "DXGI local budget reported as zero".to_owned(),
    };
    format!(
        "; the card's budget: target {} MiB of a budget of {} MiB{}, the use {} it by {} MiB; {system_budget}; \
         by class: {classes} (what no pool names is with the required){heaps}; since the last line: \
         {} of {} looks over the target, {} kept textures dropped for \
         it ({} MB), {} textures placed in a heap made past it, {} given a heap of their own; of {} streamed textures \
         placed {} on 4 KiB, {} MB less than at 64 KiB",
        mb(target),
        mb(f.budget),
        if f.budget < f.system { " (--card-budget)" } else { "" },
        if f.used > target { "over" } else { "under" },
        mb(f.used.abs_diff(target)),
        c[LOOKS_OVER],
        c[LOOKS],
        c[KEPT_DROPPED],
        mb(c[KEPT_DROPPED_BYTES]),
        c[PAST_TARGET],
        c[OWN_HEAP],
        c[PLACED],
        c[PLACED_SMALL],
        mb(c[PLACED_SMALL_SAVED]),
    )
}

#[cfg(test)]
mod packed_copy_policy_tests {
    use super::packs_on;

    #[test]
    fn copies_are_packed_only_on_an_amd_card_short_of_memory() {
        let gb = |n: u64| n << 30;
        // An 8 GB AMD card (a budget of about 6.5 to 7.4 GB): packed.
        assert!(packs_on(true, false, gb(6) + (512 << 20)));
        assert!(packs_on(true, false, gb(10) - 1));
        // A larger AMD card, and any other vendor's: as before.
        assert!(!packs_on(true, false, gb(10)));
        assert!(!packs_on(true, false, gb(15)));
        assert!(!packs_on(false, false, gb(6)));
        assert!(!packs_on(false, false, gb(23)));
    }

    #[test]
    fn copies_are_not_packed_by_default_under_wine() {
        let gb = |n: u64| n << 30;
        // The same 8 GB AMD card under vkd3d-proton: not measured there, so
        // as before.
        assert!(!packs_on(true, true, gb(6) + (512 << 20)));
        assert!(!packs_on(true, true, gb(10) - 1));
        assert!(!packs_on(false, true, gb(6)));
    }

}
