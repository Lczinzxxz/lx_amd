//! Garment-capture self-test probes (findings/BR-probe-build.md), the PURE part: config and item-list parsing, the
//! log line format, the hat journal, read-only memory walks over a `Mem` reader, the E1 gate verdict and the E1 hat
//! machine (driven through `cac_core::Game`, the try-on stack's game trait). No Windows types and no game access here:
//! the DLL side (`probe_live.rs`) supplies the reader, the `Game` (`live::LiveGame`, wired) and the files. Host-tested
//! by `dll/probe-pure` (`#[path]` include).
//!
//! Switches (villain-wear-render.txt beside the DLL, all default OFF; `frame_hook = on` is required for either):
//! - `probe_e0 = on`: read-only rounds on the frame hook thread (player ped, entity id, metaped type, worn list, inventory
//!   pointer, body-fit lookup 0x65FB0 for a fixed item list). No game memory written, no equip.
//! - `probe_hat = on`: E1, one hat on the player through BuildItemKey, RequestAsset, IsResident, DirectEquipItem mode 1,
//!   verified in the worn list, held, then restored (RemoveMetaPedItem) and verified; `probe_hat_hold = forever` keeps it
//!   on (E-SAVE).
//!
//! Evidence for every address: findings/A-wardrobe.md s1-s3, findings/BL-game-render.md s1/s7, D-models-vehicles.md
//! line 21 (metaped type), and the disassembly re-read for this build (BR s4).

use cac_core::{Game, GameError, Piece};

mod addr;
mod cats;
mod compose;
mod cover;
mod dress;
mod log_format;
mod modest;
mod outfit;
mod ped_pool;
mod picks;
mod probe_config;
mod readers;
mod takeover_core;
mod takeover_dress;
mod takeover_step;
mod worn_labels;

pub use addr::*;
pub use cats::*;
pub use compose::*;
pub use cover::*;
pub use dress::*;
pub use log_format::*;
pub use modest::*;
pub use outfit::*;
pub use ped_pool::*;
pub use picks::*;
pub use probe_config::*;
pub use readers::*;
pub use worn_labels::*;

#[cfg(test)]
mod edited_body_code_tests;
#[cfg(test)]
mod parlor_diag_tests;
#[cfg(test)]
mod revert_rebase_tests;
#[cfg(test)]
mod single_tests;
#[cfg(test)]
mod refresh_tests;
#[cfg(test)]
mod worn_category_tests;
#[cfg(test)]
mod worn_label_tests;

// ------------------------------------------------------------------------------------------------ wardrobe takeover

/// The home wardrobe's preview copy stood 1.14 m from the player (Run B, 2026-12-10); the pause page copy is elsewhere.
pub const TAKEOVER_RADIUS_M: f32 = 3.0;
/// Jason: Redwood cap (proven in E-SAVE), Adorn Bomber Jacket, Ankle Cushion Logger Boots, Browline Shades.
/// Lucia: 'L' Baseball Cap (proven in E1), Andy's Biker Jacket, Ankle Cushion Logger Boots, Butterfly Shades.
/// The game's own lookup skips the ones that do not fit the stand-in's body.
pub const DEFAULT_TAKEOVER_ITEMS: &[u32] = &[0x06df1abc, 0x0c6bc76f, 0xb4c7e277, 0x614a7a58, 0x6e2a9db7, 0x315c9c28, 0xaf3b792a, 0xaa4393dc];
/// The default list's halves per body: the game's fit lookup accepts the other body's items (a Lucia cap drawn
/// off Jason's head, 2026-12-10), so the default cycle uses only the loaded body's four.
pub const DEFAULT_TAKEOVER_ITEMS_JASON: &[u32] = &[0x06df1abc, 0x0c6bc76f, 0xb4c7e277, 0x614a7a58];
pub const DEFAULT_TAKEOVER_ITEMS_LUCIA: &[u32] = &[0x6e2a9db7, 0x315c9c28, 0xaf3b792a, 0xaa4393dc];
/// The wardrobe re-dresses its copy when the selection moves: ours goes back on, at most once a second.
pub const TAKEOVER_REEQUIP_MS: u64 = 1_000;
/// More re-dresses than this for one item: the wardrobe keeps winning, the next item is tried.
pub const TAKEOVER_MAX_REEQUIP: u32 = 30;
/// The same for whole-outfit dressing, where each re-dress rebuilds and re-applies the copy's whole outfit (~0.5 s, the
/// whole look redrawn). Live logs 12-10/11 (villain-wear-probe.log, 6453 previews): 1262 previews lacked their item at
/// the first readback, re-dressing brought it back in 19 (1.5 %); 2915 re-dresses in all, some items re-dressed every
/// second for 20 s while hovered. Two tries, then the item is skipped (findings/DB-audit.md).
pub const TAKEOVER_MAX_REEQUIP_COLL: u32 = 2;

/// While the menu is open and the copy is dressed by whole outfits, the takeover also steps between scene ticks
/// (500 ms) at this interval: a pick is posted, and an applied look seen, up to 400 ms sooner. Live 12-10/11: the
/// takeover saw a look the script had applied 342 ms later (p50, 1240 applies) only because it stepped every 500 ms
/// (findings/DB-audit.md). Only whole-outfit mode: the piece-by-piece path counts some waits in ticks.
pub const TAKEOVER_FAST_MS: u64 = 33;
/// Piece-by-piece mode: how often a base piece the game keeps pushing off is put back within one preview.
pub const RESTORE_TRIES_PER_PREVIEW: u8 = 1;

/// Whether the takeover steps now between scene ticks (`TAKEOVER_FAST_MS`). `last`: when it last stepped.
pub fn takeover_fast_due(menu_open: bool, collection: bool, now: u64, last: u64) -> bool {
    menu_open && collection && now.saturating_sub(last) >= TAKEOVER_FAST_MS
}

/// A same-model ped near the player, as the scene watcher last saw it.
#[derive(Clone, Copy, Debug)]
pub struct Cand {
    pub ped: usize,
    pub dist_m: Option<f32>,
    /// Height difference to the player (m).
    pub dz_m: Option<f32>,
    pub draw: bool,
    /// When it first appeared it wore exactly the player's worn list (the wardrobe makes a copy of the player).
    pub born_copy: bool,
}

/// Same floor: the wardrobe copy stood at the player's height (Run B: 6.9 and 6.9); the pause page copy 4.4 m higher.
pub const TAKEOVER_MAX_DZ_M: f32 = 0.5;

/// The wardrobe's preview copy, or why there is none. `cands` = every same-model, non-player ped within the watcher's
/// 30 m. All must hold: exactly one such ped, drawn, within `TAKEOVER_RADIUS_M`, on the player's floor, and it appeared
/// wearing the player's exact worn list. Anything uncertain is a refusal: nothing is equipped.
/// When true (`card_capture_salon = on`), `stand_in_verdict` accepts a shop/salon-spawned twin ped (`born_copy = false`)
/// so card capture can dress and photograph the twin sitting in the nail salon chair under the game's salon camera.
pub static SALON_CAPTURE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn stand_in_verdict(cands: &[Cand]) -> Result<usize, &'static str> {
    let c = match cands {
        [] => return Err("no_copy"),
        [c] => c,
        _ => return Err("several_copies"),
    };
    if !c.draw {
        return Err("not_drawn");
    }
    match c.dist_m {
        Some(d) if d <= TAKEOVER_RADIUS_M => {}
        Some(_) => return Err("too_far"),
        None => return Err("position_unknown"),
    }
    match c.dz_m {
        Some(z) if z.abs() <= TAKEOVER_MAX_DZ_M => {}
        Some(_) => return Err("other_floor"),
        None => return Err("position_unknown"),
    }
    if !c.born_copy && !SALON_CAPTURE.load(std::sync::atomic::Ordering::Relaxed) {
        return Err("not_born_as_player_copy");
    }
    Ok(c.ped)
}

/// The two worn lists hold the same items (order ignored); an unreadable one never matches.
pub fn same_worn(a: &Option<Vec<u32>>, b: &Option<Vec<u32>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => {
            let (mut a, mut b) = (a.clone(), b.clone());
            a.sort_unstable();
            b.sort_unstable();
            !a.is_empty() && a == b
        }
        _ => false,
    }
}

/// The stand-in as read just before a step.
#[derive(Clone, Debug)]
pub struct StandIn {
    pub ped: usize,
    pub ent: u32,
    pub mtype: u8,
    pub worn: Option<Vec<u32>>,
    /// The outfit the stand-in is dressed to as its base when first targeted, instead of what it wears then: the
    /// preview copy starts in its model's default clothes and is dressed to the player's worn list.
    pub base: Option<Vec<u32>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TPhase {
    Idle,
    Requesting { item: u32, since: u64 },
    Showing { item: u32, since: u64, equipped: u64, reequips: u32 },
    Stopped(&'static str),
}

/// Dresses the wardrobe's stand-in with one item at a time. The caller points the game adapter at `StandIn::ped` before
/// each step; the machine refuses a stand-in that is the player.
pub struct Takeover {
    /// A hovered worn chip's piece, left off the shown base (`TakeoverCmd::PreviewOff`).
    preview_off: Option<u32>,
    items: Vec<u32>,
    idx: usize,
    cycle_ms: u64,
    resident_ms: u64,
    /// The stand-in being dressed: (ped, entity id). A recreated copy at the same pool slot has a new entity id.
    target: Option<(usize, u32)>,
    pub phase: TPhase,
    /// The item this machine put on, and on which stand-in. Kept while the stand-in is briefly out of sight, so a
    /// returning copy gets it taken off before the next item (equip is additive).
    worn_by_us: Option<(u32, (usize, u32))>,
    /// Consecutive NotReady answers in this phase: a short glitch is retried, not skipped.
    not_ready: u32,
    /// The menu's pick, when there is one: shown instead of the list, kept (no cycling) until the next pick.
    pinned: Option<u32>,
    pick_seq: u32,
    /// The stand-in's own outfit when it was first targeted. Equipping one of ours makes the game drop whatever held
    /// that slot (a hairstyle, a hat); once ours comes off, anything of this list that is missing is put back, so
    /// browsing never strips the copy (owner, 2026-12-10: hair colour on a copy whose hairstyle a pick had evicted).
    baseline: Vec<u32>,
    /// Baseline items the game refused (or would not keep) to put back: not retried for this copy.
    restore_failed: Vec<u32>,
    /// How often each baseline item was put back (an item two baseline items fight over is given up after 2).
    restore_tries: Vec<(u32, u8)>,
    /// What the stand-in wore when first targeted: its base instead when it refuses most of the asked base (run 06:
    /// the preview copy refused all 33 of the player's pieces, then every try-on taken off left its slot bare).
    own_worn: Vec<u32>,
    /// Refusals per base piece while it is put back: DirectEquipItem returns 0 while a piece is not ready or the game's
    /// equip queue is full (Kerosene looks.cpp), so a refused piece is asked again, a few per tick (run 07: all 39 of
    /// the player's pieces asked in one tick and each given up at its first refusal).
    restore_refused: Vec<(u32, u8)>,
    /// Takeover ticks a base piece has waited to be resident (asked for, not loaded yet).
    restore_loading: Vec<(u32, u8)>,
    /// Ticks left to dress a new copy as the player before any preview (0: dressed, or given up waiting).
    dressing: u16,
    /// The copy's own pieces that are not the player's, already asked off once (never asked twice).
    shed: Vec<u32>,
    /// Every item this machine put on this copy: only these are ever taken off again (never the copy's own).
    ours: Vec<u32>,
    /// Earlier and later baselines for Undo / Redo (kept outfits, newest last), each with its `base_vars` and `displaced`.
    undo: Vec<UndoEntry>,
    redo: Vec<UndoEntry>,
    /// Variants of base pieces that came with a kept outfit of the Outfits category (item, variant): they win over the
    /// player's own when the base is dressed or worn. Empty for the player's own outfit.
    base_vars: Vec<(u32, u32)>,
    /// A Keep / Combine that arrived before its item landed: (item, combine).
    pending_keep: Option<(u32, bool)>,
    /// What each kept piece pushed out of the base (item, the pieces it replaced, their variants): taking the item off
    /// puts them back (owner 12-13: "remove it and put back on the item it replaced"). Newest last, at most 64.
    displaced: Vec<DisplacedEntry>,
    /// The look key `displaced` belongs to (last non-zero `set_look_key`).
    displaced_key: u64,
    /// The outfit the copy had when it was first taken (the player's): what Reset goes back to.
    start: Vec<u32>,
    /// A rebase of the same character (a look picked in the model menu, owner 12-13: Reset did nothing after it): the
    /// start it had, kept for the stand-in taken again, so Reset still goes back to the outfit worn at menu open.
    rebase_start: Option<(u64, Vec<u32>)>,
    /// Whole-outfit dressing (findings/CL-collection-dressing.md): this stand-in is dressed by one outfit collection per
    /// look (base, or base with the preview in its slot), applied by the copy's script; false = piece by piece.
    coll: bool,
    /// The look posted to the script thread and not answered yet (one at a time).
    coll_job: Option<CollJob>,
    /// The last look the script thread applied to this stand-in (sorted, no repeats).
    coll_applied: Option<(Vec<u32>, Vec<(u32, u32)>)>,
    coll_seq: u32,
    /// Failed applies of the base look on this stand-in (COLL_BASE_FAILS: piece by piece from then on).
    coll_base_fails: u8,
    /// The base look went on: previews may follow.
    coll_dressed: bool,
    /// The script thread said whole-outfit dressing cannot work in this session (sticky).
    coll_off: Option<String>,
    /// Whole-outfit dressing fell back only because the copy's script went quiet (live r18e 07:19: 33 s without a tick
    /// after Reset): it comes back as soon as the script runs again (`takeover_coll_resumed`).
    coll_stalled: bool,
    /// After an apply: compare the stand-in's worn list with the look once (verification line, `takeover_coll_worn`):
    /// (when, the preview it showed with its preview number, the look).
    coll_check: Option<(u64, Option<(u32, u32)>, Vec<u32>)>,
    /// The dressed (item, variant) pairs the copy wears after the last applied look (`DressLink::dress_pairs`); None =
    /// not known (the next change goes whole-outfit). Single equips diff against it (`single_plan`).
    coll_pairs: Option<Vec<(u32, u32)>>,
    /// Single equips given up on this stand-in (a refused equip, run 10: copies refused every DirectEquipItem past ~56
    /// pieces): every change goes whole-outfit until another stand-in is taken.
    single_off: Option<String>,
    /// The next posted look goes whole-outfit, for this reason (Reset).
    whole_next: Option<&'static str>,
    /// Pieces a single change left on: those the game swaps itself (`SinglePlan::swap`) and, when it put something on,
    /// those it replaces in other slots (`SinglePlan::remove`). Removed at the readback when still worn, unless the pick
    /// was not drawn.
    single_swap: Vec<u32>,
    /// Pieces the last kind change (Random, None, Default) put on: they take their game slots from older base pieces
    /// at the next post (`slot_losers`), and the losers leave the base.
    newest_on: Vec<u32>,
    /// The pieces of the latest kind change, kept for the draw check of its look (`newest_on` is taken by the post).
    checked_new: Vec<u32>,
    /// Hairstyles read back worn on this copy, each with whether it was dressed again after going missing: these draw on
    /// this body, so one missing later lost its place or is late, and is never learned as undrawn (dexter 12-23).
    hair_seen: Vec<(u32, bool)>,
    /// Extra readbacks spent waiting for a hairstyle of the current look (`HAIR_WAITS`).
    hair_waits: u8,
    /// The preview item one readback (taken `COLL_CHECK_MS` after the apply) lacked: a miss counts only when the next
    /// readback lacks it too (run 12: the worn list lacked good items while the look was still being applied).
    miss_pending: Option<(u32, u32)>,
    /// The catalog's category of an item (catalog-kerosene.tsv / catalog-menyoo.tsv, tattoo areas applied); set by the
    /// DLL (`set_catalog`). None in the tests that use the game's numeric slots only.
    catalog: Option<CategoryFn>,
    /// Categories the dress link answered (the game's slot as "slot:<hex>"), for Keep, which has no dress link.
    slot_seen: Vec<(u32, String)>,
    /// Bumped per new preview (a pick or cycle item asked from Idle); a re-equip of the same preview keeps it.
    preview_no: u32,
    /// The preview (item, `preview_no`) whose one colour re-apply was done (cac_core::fur::colour_reapply_due).
    colour_redone: Option<(u32, u32)>,
    /// A whole outfit just put on with pieces the copy did not wear before: (due ms, preview item or None for the base
    /// look, preview number). Once it has stood still this long it is dressed whole once more, so the title also
    /// applies its colour (findings/DK-black-materials.md: whole outfits go on jet black now and then, on the base map
    /// without the colour composite, and a second apply with everything loaded draws them right). Never after a change
    /// dressed piece by piece: its pieces go on only once the whole look's outfit request has loaded (`SingleWork::ahead`),
    /// and never when the whole outfit put nothing new on (owner 12-20: the flash of the bare body on every re-dress).
    recolour: Option<(u64, Option<u32>, u32)>,
    /// The pieces the whole outfit in `recolour` put on that are fur or black-prone (`cac_core::fur::BLACK_PRONE`): the
    /// only ones its settle re-apply re-equips (`Post::Renew`), each alone.
    renew: Vec<u32>,
    /// A Refresh (colours or a new colourway, eye or fur child) waiting for `step`: once Refreshes have settled for
    /// `REFRESH_SETTLE_MS` (`refresh_due`: due ms, preview item or None for the base look, preview number), the shown
    /// look is dressed again as `Post::Refresh`.
    refresh_wanted: bool,
    refresh_due: Option<(u64, Option<u32>, u32)>,
    /// Last `grillz_logic::tint_revision()` applied to the ped, plus timestamp to throttle live wheel drags.
    last_grillz_rev: u64,
    last_grillz_reapply_ms: u64,
    /// Applied previews whose item was missing from the worn list afterwards: (item, preview number of the last miss,
    /// misses in separate previews).
    misses: Vec<(u64, u32, u8)>,
    /// Items missing after `DROPPED_AFTER` separate previews (item, body): said once.
    dropped_all: Vec<u64>,
    /// Fur picks the game did not show on a body (never dropped, only marked: `take_unshown`).
    unshown_new: Vec<(u32, u8)>,
    /// The per-character look book (owner 12-11, the Jason / Lucia edit swap: "edit both of them at once"): the key the
    /// caller says the next stand-in edits (`set_look_key`; 0 = none), the key the current target was taken under, and
    /// each key's base look, Reset start, Undo / Redo history and kept-outfit variants.
    look_key: u64,
    target_key: u64,
    /// Character identity of the active preview session (`(look_key, 0, 0)` for a keyed lead, `(0, ped, ent)`
    /// otherwise). Switching to another character drops any waiting pick/keep from the previous one, while recreating
    /// the same character's stand-in (or switching to its parlor copy) keeps it.
    session_of: Option<(u64, usize, u32)>,
    book: Vec<(u64, LookState)>,
    /// The wear style of the current pick (findings/CS-wear-styles.md): (item, variant) from the menu's style row; None
    /// = the item's own (a kept style, the player's, else the default).
    pick_style: Option<(u32, u32)>,
    /// Hair items that have the hidden hat variant (`villain-wear-styles.tsv`; `set_hat_hair`). None = no table.
    hat_hair: Option<HatHairFn>,
    /// Game-accurate headwear hair variant resolver (`hathairalt`, `helmethairalt`, `maskhairalt`, `hairhidden`).
    headwear_hair: Option<HeadwearHairFn>,
    /// The card capture's next item whose look was last handed to the dress link to load ahead (`TAKEOVER_PREFETCH`).
    prefetched: Option<u32>,
    /// Whether the last posted look was a parlor look (`parlor_on`): a change re-shows the current pick once.
    parlor_shown: bool,
    /// Whether the last posted look was stripped for an active external add-on tab (`addon_tab_on`): leaving redraws clothes.
    addon_tab_shown: bool,
    mask_hide_tab_shown: bool,
    capture_updo_shown: bool,
    capture_shirtless_shown: bool,
    /// A `TakeoverCmd::Rebase` is waiting for pswap to dress the player: the step clock at the first step since (None
    /// until then). The copy is left alone while it is set.
    rebase_wait: Option<Option<u64>>,
    /// `pswap::wears::dress_pending`, injectable for tests.
    pending_fn: fn() -> bool,
    /// `pswap::INSTALLED`, injectable for tests.
    installed_fn: fn() -> bool,
    /// The parlor copy (owner 12-11, option A: Mandy shows Lucia's tattoos), as the DLL found it (`set_parlor`).
    parlor: Option<ParlorStand>,
    /// The current target is the parlor copy: its looks are Mandy's clean look plus Lucia's tattoos and the preview,
    /// while Keep, Undo, Redo, Reset and Wear stay on Lucia's look book (`baseline` is Lucia's throughout).
    parlor_target: bool,
    /// Why the parlor copy cannot be dressed (no look book page, no whole-outfit dressing): the DLL goes back to the
    /// clean Lucia copy and reports it. Cleared for a new parlor copy.
    parlor_refused: Option<String>,
    /// A tattoo's place word (`set_place`).
    place: Option<PlaceFn>,
}

/// The parlor copy as the takeover sees it (`Takeover::set_parlor`): which stand-in it is, its clean own look
/// (`parlor_logic::own_base`: Mandy without her tattoos, clothes, hair and underwear, in her bikini look's swimwear,
/// else the parlor's up-do and underwear), her own tattoos (checked against the worn list after every apply), the
/// variants of the bikini pieces and which of them cover the chest (`top`), the hips (`bottom`) or both (`one`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParlorStand {
    pub ped: usize,
    pub ent: u32,
    pub base: Vec<u32>,
    pub own_tattoos: Vec<u32>,
    pub vars: Vec<(u32, u32)>,
    pub top: Vec<u32>,
    pub bottom: Vec<u32>,
    pub one: Vec<u32>,
}

/// A tattoo's place word (core tattoo_places source, e.g. "tattoochestlt"), for the bikini piece over it.
pub type PlaceFn = Box<dyn Fn(u32) -> Option<&'static str> + Send>;

/// The card capture's next item (0 = none): while the current pick shows, its look is built and loaded ahead on the
/// copy's script (`DressLink::prefetch`), so the next card's dressing skips the build and the load. Modmee thumbs.inc
/// "prefetch: each copy already has its next piece asked of the game while the current one is photographed" (KLVS,
/// Z-ROX, GPL-3.0-or-later). Written by the UI thread (card_capture), read by the takeover.
pub static TAKEOVER_PREFETCH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Whether a hair item has the hidden hat variant (`Takeover::set_hat_hair`).
pub type HatHairFn = Box<dyn Fn(u32) -> bool + Send>;

/// Resolves a hair item's game-accurate headwear variant for a given `HeadwearKind` (`Takeover::set_headwear_hair`).
pub type HeadwearHairFn = Box<dyn Fn(u32, cac_core::styles::HeadwearKind) -> Option<u32> + Send>;

/// One displaced-pieces entry: (kept item, pieces it replaced, their variants).
pub type DisplacedEntry = (u32, Vec<u32>, Vec<(u32, u32)>);

/// One Undo/Redo history snapshot: `(baseline, base_vars, displaced)`.
pub type UndoEntry = (Vec<u32>, Vec<(u32, u32)>, Vec<DisplacedEntry>);

/// One character's look in the look book (`Takeover::set_look_key`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LookState {
    pub baseline: Vec<u32>,
    pub start: Vec<u32>,
    pub undo: Vec<UndoEntry>,
    pub redo: Vec<UndoEntry>,
    pub base_vars: Vec<(u32, u32)>,
    pub displaced: Vec<DisplacedEntry>,
}

/// A catalog category lookup (`Takeover::set_catalog`).
pub type CategoryFn = Box<dyn Fn(u32) -> Option<String> + Send>;

/// Separate previews an item must be missing from the worn list after its apply before it is called dropped.
pub const DROPPED_AFTER: u8 = 2;

/// One posted look.
#[derive(Clone, Debug, PartialEq)]
struct CollJob {
    seq: u32,
    /// The preview it shows; None = the base look.
    item: Option<u32>,
    look: Vec<u32>,
    /// The variants posted with it (styles, hat hair, outfits' own).
    vars: Vec<(u32, u32)>,
    since: u64,
    /// Some: dressed here on the frame thread piece by piece (`single_plan`), never posted to the copy's script.
    single: Option<SingleWork>,
    /// The settle re-apply itself (`Takeover::recolour`, `Post::Renew`): it schedules no other.
    redress: bool,
}

/// How `Takeover::coll_post` is asked to dress a look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Post {
    /// A change: piece by piece when it can be (`Takeover::dress_mode`).
    Change,
    /// The preview again (the game dropped it): piece by piece re-equips it even though the look is unchanged.
    Again,
    /// One whole outfit, for this reason.
    Whole(&'static str),
    /// The shown look again after a Refresh (a colour, a colourway, eye or fur child): only the pieces whose dressed
    /// pair changed, piece by piece; nothing at all when none did (owner 12-12 and 12-20: never the whole outfit for
    /// one piece's colour).
    Refresh,
    /// A whole outfit settled: only its new fur or black-prone pieces (`Takeover::renew`) are put on again, each alone.
    Renew,
}

/// A change dressed piece by piece: what goes on and comes off, and the copy's dressed pairs once it is done.
#[derive(Clone, Debug, PartialEq)]
struct SingleWork {
    /// The stand-in it dresses.
    ped: usize,
    plan: SinglePlan,
    /// The whole look's dressed pairs (variants, twins, colourways): what the copy wears after this change.
    pairs: Vec<(u32, u32)>,
    /// The added pieces' assets were asked for.
    requested: bool,
    /// The added pieces' own outfit request (`DressLink::load_pieces`, its token; 0: none), so they go on with their
    /// colour layers loaded; `layers`: it loaded, timed out or cannot (the equips may go on).
    ahead: u32,
    layers: bool,
}

/// `preview_dress_single` (config, default on): a change after the first whole-outfit dress puts on / takes off only
/// the pieces that differ (owner 12-12).
pub static SINGLE_DRESS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// More pieces than this to put on, or to take off, in one change: one whole outfit is faster and safer.
pub const SINGLE_MAX_ADD: usize = 8;
pub const SINGLE_MAX_REMOVE: usize = 12;
/// The added pieces' assets not loaded in this long: the change goes whole-outfit instead.
pub const SINGLE_LOAD_MS: u64 = 4_000;

/// What one change does to the copy, piece by piece (`single_plan`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SinglePlan {
    /// (item, variant) to equip, in look order: new items, items whose variant changed, a forced re-equip.
    pub add: Vec<(u32, u32)>,
    /// Items worn before that the new look lacks and no added piece takes the slot of: removed.
    pub remove: Vec<u32>,
    /// Items worn before that the new look lacks, in the slot of an added piece: the game swaps them itself (checked
    /// at the readback, removed then when still worn: a hair colour adds a component, findings/B-appearance #14).
    pub swap: Vec<u32>,
}

/// The piece-by-piece difference between the dressed pairs `prev` (what the copy wears) and `next` (the new look's
/// dressed pairs). `force`: items of `next` equipped again even when unchanged (a preview the game dropped). `slot_of`:
/// an item's game slot (def +0x54), None when unknown (then a lacking item is removed). Err(reason) when the change is
/// too large for single equips (whole outfit instead). Pure.
pub fn single_plan(prev: &[(u32, u32)], next: &[(u32, u32)], force: &[u32], slot_of: &mut dyn FnMut(u32) -> Option<u32>) -> Result<SinglePlan, &'static str> {
    let mut plan = SinglePlan::default();
    for &(i, v) in next {
        if (!prev.contains(&(i, v)) || force.contains(&i)) && !plan.add.iter().any(|a| a.0 == i) {
            plan.add.push((i, v));
        }
    }
    if plan.add.len() > SINGLE_MAX_ADD {
        return Err("large_change_add");
    }
    let add_slots: Vec<u32> = plan.add.iter().filter_map(|a| slot_of(a.0)).collect();
    for &(i, _) in prev {
        if next.iter().any(|n| n.0 == i) || plan.remove.contains(&i) || plan.swap.contains(&i) {
            continue;
        }
        match slot_of(i) {
            Some(sl) if add_slots.contains(&sl) => plan.swap.push(i),
            _ => plan.remove.push(i),
        }
    }
    if plan.remove.len() > SINGLE_MAX_REMOVE {
        return Err("large_change_remove");
    }
    Ok(plan)
}

/// The piece for a dressed pair: the default variant as 0 (BuildItemKey's own default, the per-piece path's piece).
fn pair_piece((item, var): (u32, u32)) -> Piece {
    Piece { item, pack: if var == DEFAULT_PACK { 0 } else { var } }
}
