//! Wear on the player (owner, 12-10 run 11: "After saving look and exiting, look reverts", "Is there an apply
//! button"). Everything else in the menu dresses the preview copy only; this is the one path that changes the PLAYER,
//! and only after an explicit Wear press confirmed in the menu ("Wear this look? Your character's outfit changes.").
//!
//! On the game's script thread (VISE tick), one job at a time:
//! 1. guards: the game's pause byte (2 = load / menu transition), loading screen, screen faded or fading, a character
//!    switch in progress, the player dead, a model change in flight. Any of them refuses (or stops a job midway);
//! 2. the base look: the takeover's base as published (`publish_base`), else the preview copy's worn list (the menu
//!    takes the preview off when the confirm opens, so the copy wears its base; UNVERIFIED that it has by then);
//! 3. (a) persistent: the played character's inventory wardrobe (Kerosene wardrobe.cpp `load`): unequip the catalog
//!    pieces the look does not have, equip the owned pieces it has, one per tick (Kerosene `applyList`, WAIT(0) between),
//!    with _INVENTORY_EQUIP_ITEM_WITH_GUID and reason 0 (Kerosene's default). The body item is never touched (Kerosene
//!    issue #13). Then the wardrobe is read again and every flag that did not change is logged;
//! 4. (b) the live look: the equip native only flips the worn flag (Kerosene `finishLook`), so the look is also put on
//!    the player ped now by one outfit collection (the preview copy's method, coll_dress.rs; Modmee). Pieces the
//!    inventory refused, or does not own, are worn only this way: logged as NOT persistent.
//!
//! Every step is one `player_wear_*` probe line. Nothing here runs without a request from the menu.
//!
//! Who is dressed follows the menu's target (owner 12-11, `target.rs`): the played lead as above; the OTHER lead
//! (Jason / Lucia edit swap: "It should apply instantly, so if they join you they are wearing their new outfit"):
//! the same steps on the other lead's own ped and inventory (findings/CQ D8: resolved with no fallback to the played
//! ped, its inventory id must be >= 0 and differ from the played character's; the live look is asked from their parked
//! ped, re-checked every tick, and a look that does not load is "saved, shown when they next appear", not a failure);
//! a person (Nearest / Create NPC): the look is on them already (dressed directly); nothing more is written.
//!
//! THIRD-PARTY: Kerosene (MIT, Copyright 2026 ACDevkit and the Kerosene contributors): inventory natives, tree walk,
//! body rule. Modmee (KLVS and Z-ROX, GPL-3.0-or-later): outfit collection apply, routine addresses. VISE (MIT): native
//! hashes. See NOTICE.md.
//!
//! UNVERIFIED in game (none of this has run): every native's argument shape through VISE (pointer cells as Kerosene's
//! vh::invoke passes them); that the equip reason 0 makes the change stick across a save; that the collection apply
//! on the player keeps the pieces the collection does not list (head, skin) or replaces them; that no cutscene check
//! is needed beyond the fade / loading / cutscene checks (ANIMSCENE::_IS_CUTSCENE_PLAYING 0x5729033625EDA6F2, as
//! mask_vignette.rs and Modmee 0.31.4 dressgate.inc use it; its meaning for this build is INFERRED, findings/DM).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Mutex, OnceLock};

use crate::kept_look_logic as kl;
use crate::player_wear_logic::{self as wl, Owned, Plan, Rec, Wardrobe};
use crate::preview_copy::{base, player, rd, site_ok, Site, H};
use crate::probe_logic as pl;
use crate::vise_link::invoke;

mod nat {
    // Kerosene wardrobe.cpp
    pub const GET_INVENTORY_ID: u64 = 0x5C09_919C_EC2D_CB5D; // (Ped) -> int
    pub const GUID_FROM_ITEM: u64 = 0xE7A3_7576_7792_02C1; // (inv, parent*, item, slot, out*) -> BOOL
    pub const GET_ITEM: u64 = 0x3B54_6F76_68FF_1710; // (inv, guid*, out*, BOOL) -> BOOL
    pub const GET_CHILD: u64 = 0xD4C7_C4BB_3265_B7A0; // (inv, guid*, index, out*) -> BOOL
    pub const EQUIP: u64 = 0x7AD8_9F2F_8CBC_EE1D; // (inv, guid*, BOOL on, Hash reason) -> int
    pub const ADD_ITEM_BY_GUID: u64 = 0x89A2_6B65_5BE4_EE2C; // (inv, handle*) -> request id; handle -> AddItemReq
    pub const GET_PERSCHAR_INDEX_FROM_PED_INDEX: u64 = 0xC2AF_EF69_CD5E_1C47; // (Ped) -> PersChar
    pub const PERSCHAR_CHARACTER_HASH: u64 = 0xE14D_40F7_F7B2_B95D; // (PersChar) -> Hash
    pub const GET_STORY_OUTFIT: u64 = 0x8213_FCAC_2369_AA2B; // (Hash character) -> Hash (read only)
    // guards (Kerosene sdk natives.h; the first three as body_shape.rs uses them)
    pub const GET_IS_LOADING_SCREEN_ACTIVE: u64 = 0x6F9A_64F3_8E2B_40A7;
    pub const IS_SCREEN_FADED_OUT: u64 = 0x20D0_07B8_0AB8_D37F;
    pub const IS_SCREEN_FADING_OUT: u64 = 0x1847_72FF_FD0C_6410;
    pub const IS_PLAYER_SWITCH_IN_PROGRESS: u64 = 0xAD68_86E2_12DF_34E0;
    pub const IS_CUTSCENE_PLAYING: u64 = 0x5729_0336_25ED_A6F2; // () -> bool (ANIMSCENE, as mask_vignette.rs)
    pub const IS_SAVE_IN_PROGRESS: u64 = 0xF5B0_5E48_C919_637E; // () -> bool
    pub const IS_AUTOSAVE_QUEUED: u64 = 0x0F62_045B_14D3_B3B1; // () -> bool
    pub const IS_ENTITY_DEAD: u64 = 0x18AF_B445_82A4_E077;
    // outfit collections (as coll_dress.rs; VISE)
    pub const REQUEST_OUTFIT_COLLECTION: u64 = 0xF3C8_7E2F_9F2F_F6B1;
    pub const INSERT_OUTFIT_COLLECTION_ITEM: u64 = 0x7022_29C7_0178_11F7;
    pub const RELEASE_OUTFIT_COLLECTION: u64 = 0x8D7F_C247_5110_7432;
    pub const COPY_PED_OUTFIT_TO_COLLECTION: u64 = 0xB50C_7619_AE6B_8700;
    pub const COPY_APPEARANCE_OF_PED_TO_OUTFIT_COLLECTION: u64 = 0xC4A6_6B60_B1AB_2291; // (Ped, u32) -> bool
    pub const GET_APPEARANCE_OF_OUTFIT_COLLECTION: u64 = 0xAFA0_9F8B_EEEE_7FB7;
    pub const HAS_OUTFIT_REQUEST_LOADED: u64 = 0xFCB8_DFE9_6657_55DB;
    pub const APPLY_INVENTORY_ITEM_TO_PED: u64 = 0x33E8_0177_B03D_A5B6;
    pub const FORCE_APPLY_OUTFIT_FROM_COLL: u64 = 0x445E_49C5_5E96_BD9E;
    pub const FORCE_APPLY_OUTFIT_AND_OV_FROM_COLL: u64 = 0xE8D8_0305_04D1_80D3;
}

/// Game routines and data as coll_dress.rs / body_shape.rs use them (game_scarlett_master.exe 1.0.2.1; Modmee).
const S_OUTFIT_REQUEST: Site = Site { rva: 0x0279_93D0, bytes: [0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x81, 0xec, 0x98, 0x00, 0x00, 0x00, 0x89, 0xce, 0x48, 0x8d] };
const S_OUTFIT_LOOKUP: Site = Site { rva: 0x0277_2490, bytes: [0x0f, 0xb7, 0xc1, 0x3b, 0x05, 0x3b, 0x10, 0x13, 0x05, 0x73, 0x21, 0xc1, 0xe0, 0x07, 0x48, 0x8d] };
const S_LOCK_ENTER: Site = Site { rva: 0x0000_4B40, bytes: [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28, 0x8b, 0x69, 0x1c, 0x48] };
const S_LOCK_LEAVE: Site = Site { rva: 0x04D9_DAB0, bytes: [0x48, 0x8b, 0x01, 0xff, 0x49, 0x10, 0x75, 0x2a, 0x49, 0xb8, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff] };
const RVA_OUTFIT_LOCK: usize = 0x0789_5AB8;
const RVA_PAUSE_BYTE: usize = 0x0744_6278;
const OUTFIT_ITEM_COUNT: usize = 76;
const OUTFIT_ITEMS: usize = 80;
const OWNER_SCRIPT: i32 = 6;
/// The live look that does not load in this long is given up (as coll_dress).
const LIVE_LOAD_MS: u64 = 15_000;
/// The read-back after the live look went on waits at most this long for every piece to show in the worn list: the
/// title puts newly loaded pieces on over the next frames (run 12-20: the Cat set's five new pieces read as not on 2 ms
/// after the apply and were on 150 ms later, so the dress gate and the appearance kept a look without the suit).
const LIVE_SETTLE_MS: u64 = 2_000;
/// Equip calls per script tick (Kerosene waits a frame after each).
const EQUIP_PER_TICK: usize = 1;
/// Unlock calls per script tick (Bandaid 0.0.3 handoff: two, then one tick before the wardrobe is read again).
const UNLOCK_PER_TICK: usize = 2;
/// The vtable the add-item native checks: +0x10 must be this tag (1.0.2.1 0x143EAE9C0).
static ADD_ITEM_VTABLE: [u64; 3] = [0, 0, 0xD21B_3990_DF02_7728];
/// Kerosene's bounds on the inventory walk.
const MAX_UP: usize = 8;
const MAX_ROOT_KIDS: u32 = 64;
const MAX_CHAR_KIDS: u32 = 256;
const MAX_WARDROBE_KIDS: u32 = 8192;
/// _INVENTORY_EQUIP_ITEM_WITH_GUID reason (Kerosene's default argument). UNVERIFIED which reason the game's own wardrobe uses.
const EQUIP_REASON: u64 = 0;

/// The menu's confirmed Wear (UI thread sets, script thread takes).
static REQUEST: AtomicBool = AtomicBool::new(false);
/// The player's model when the pending request was made: a request never dresses another character.
static ASKED_FOR: AtomicU64 = AtomicU64::new(0);

fn raise_request() {
    if let Ok(mut w) = WHOLE.lock() {
        if STRICT.load(Acquire) {
            *w = Whole::Asked;
        } else if REQUEST.load(Acquire) && *w == Whole::Asked {
            *w = Whole::Over; // another look was asked for before it started
        }
    }
    ASKED_FOR.store(crate::coll_dress::PLAYER_MODEL.load(Relaxed), Relaxed);
    REQUEST.store(true, Release);
}

/// The takeover's base look, when it publishes it (frame thread).
static BASE: Mutex<Option<Vec<u32>>> = Mutex::new(None);
/// The variants a kept outfit (Outfits category) gives the base's pieces (frame thread): they win over the player's.
static BASE_VARS: Mutex<Vec<(u32, u32)>> = Mutex::new(Vec::new());
/// Bumped whenever `BASE` or `BASE_VARS` changes so the 125 Hz UI loop skips redundant clones/locks.
static BASE_REV: AtomicU64 = AtomicU64::new(1);
/// The player's outfit when the menu opened (the first base published this session): Reset after a Wear puts it back
/// (owner 12-10 run 12: "reset should also reset my look back to what it was before opening Villain Wear"). One per
/// edited character (the look book key, `set_look_key`): Jason's and Lucia's starts are kept apart.
static START: Mutex<Vec<(u64, Vec<u32>)>> = Mutex::new(Vec::new());
/// Cached `villain-wear-original-*.txt` looks so `first_look()` inside the dress hook never does disk I/O.
static FIRST_LOOKS: Mutex<Vec<(u64, Vec<(u32, u32)>)>> = Mutex::new(Vec::new());
static HOOK_CACHE_PRIMED: AtomicBool = AtomicBool::new(false);
/// The takeover's look book key for the base being published (frame thread).
static KEY: AtomicU64 = AtomicU64::new(0);
/// The stand-in (CPed*) the published base belongs to (0: not said).
static BASE_FOR: AtomicUsize = AtomicUsize::new(0);
static RESTORE: AtomicBool = AtomicBool::new(false);
static FULL_RESET: AtomicBool = AtomicBool::new(false);
/// The model the menu-less eye dress was last started for (0: none since the last load); see `live_eye_tick`.
static LIVE_EYE_DONE: AtomicU64 = AtomicU64::new(0);
/// The model the startup persisted-hairstyle dress was last started for (0: none since the last load).
static LIVE_HAIR_DONE: AtomicU64 = AtomicU64::new(0);
/// The picked hairstyle as seen on the live player (`HairWatch`).
static HAIR_WATCH: Mutex<Option<wl::HairWatch>> = Mutex::new(None);
/// Next look (ms) at the live player's hairstyle.
static LIVE_HAIR_WATCH_NEXT_MS: AtomicU64 = AtomicU64::new(0);
/// Persisted `(hair_item, hair_var)` queued by `live_hair_tick` for the next `live_worn` dress.
static LIVE_HAIR_SWAP: Mutex<Option<(u32, u32)>> = Mutex::new(None);
/// Since when a load waits for the pack of the picked hairstyle (ms; 0: it does not).
static LIVE_HAIR_PACK_SINCE: AtomicU64 = AtomicU64::new(0);
/// Cached `villain-wear-hairstyle.txt` entries: `(lead_model, hair_item, hair_var)`.
static SAVED_HAIRSTYLES: Mutex<Option<Vec<(u64, u32, u32)>>> = Mutex::new(None);
/// The job being started is the menu-less eye/hair/live-only dress: the live player's own worn list is its base look.
static LIVE_EYE_START: AtomicBool = AtomicBool::new(false);
/// `villain-wear-worn.txt`: the look each character was left in (`kept_look_logic`).
static KEPT: Mutex<Option<Vec<kl::Kept>>> = Mutex::new(None);
static KEPT_WATCH: Mutex<Option<kl::Watch>> = Mutex::new(None);
/// The character whose kept look was put back since the last load (0: none).
static KEPT_DONE: AtomicU64 = AtomicU64::new(0);
/// Looks at the player since the load, waiting for the packs of the kept pieces.
static KEPT_TRIES: AtomicU32 = AtomicU32::new(0);
const KEPT_WAIT_LOOKS: u32 = 10;
/// Dresses at most per load, for one a guard stops midway.
static KEPT_DRESSES: AtomicU32 = AtomicU32::new(0);
const KEPT_DRESSES_MAX: u32 = 3;
/// No kept look was put back since the last load, per lead (0 Lucia, 1 Jason).
static KEPT_FRESH: [AtomicBool; 2] = [AtomicBool::new(true), AtomicBool::new(true)];
static KEPT_NEXT_MS: AtomicU64 = AtomicU64::new(0);
/// The look and variants `put_kept_on` asked for, for the next `live_worn` dress.
static KEPT_DRESS: Mutex<Option<(Vec<u32>, Vec<(u32, u32)>)>> = Mutex::new(None);
/// The look the loaded save put on the player (the player's ped, its pieces), read once per load on the first tick the
/// player is there and before any dress of Villain Wear's: what the Looks tab's Full reset loads (owner 12-20: a chaos
/// save's looks followed a player into their story save). Due from the start (the session's first load) and at each load;
/// re-armed when the player becomes another ped (e.g. lead switch / respawn) so Full reset stays available.
static SAVE_LOOK: Mutex<Option<(H, Vec<cac_core::Piece>)>> = Mutex::new(None);
static SAVE_LOOK_REV: AtomicU64 = AtomicU64::new(1);
static SAVE_LOOK_DUE: AtomicBool = AtomicBool::new(true);
/// True when `SAVE_LOOK` replaced a cross-lead / mixed-body save with the lead's clean stock `fresh_outfit`.
static SAVE_HAD_MIXED_BODY: AtomicBool = AtomicBool::new(false);
/// Reads of `SAVE_LOOK` so far: a new value is a new load (the menu's Reset goes back to that save's look).
static SAVE_LOOK_READS: AtomicU32 = AtomicU32::new(0);
/// The Villain Wear catalog (the adult wardrobe), sorted: only these pieces are ever equipped or taken off.
static CATALOG: OnceLock<Vec<u32>> = OnceLock::new();
/// Results for the menu's status line: (text, good).
static NOTES: Mutex<Vec<(String, bool)>> = Mutex::new(Vec::new());
static JOB: Mutex<Option<Job>> = Mutex::new(None);
/// The pending request is all or nothing: a saved outfit put on the player (startup outfit, Put on now) that the title
/// refuses any piece of is not worn at all (owner 12-17: 13 refused pieces left Lucia in underwear). Set with every
/// request and taken with it, so it never outlives the request it was asked for.
static STRICT: AtomicBool = AtomicBool::new(false);

/// What became of the last saved outfit asked for whole (`request_whole`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Whole {
    /// Asked for or being put on.
    Asked,
    /// The player wears it.
    On,
    /// Not worn, and asking again changes nothing: the title refuses a piece, or another look was asked for since.
    Over,
    /// A guard, another dress or another character came first, or it did not load: it can be asked for again.
    Dropped,
}

static WHOLE: Mutex<Whole> = Mutex::new(Whole::Over);

pub(crate) fn whole() -> Whole {
    *WHOLE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Settles the outfit asked for whole; the first answer counts.
fn settle_whole(strict: bool, as_: Whole) {
    let mut w = WHOLE.lock().unwrap_or_else(|e| e.into_inner());
    if strict && *w == Whole::Asked {
        *w = as_;
    }
}

/// Script thread: a dress asked for now would start (the player is there, no guard is up, the menu is closed, no other
/// dress is under way).
pub(crate) fn ready() -> bool {
    !busy() && !crate::preview_copy::WANT.load(Relaxed) && !SAVE_LOOK_DUE.load(Acquire) && player().is_some_and(|me| blocked(me).is_none())
}

/// `request()` for a whole saved outfit: none of it is worn when the title refuses a piece.
pub fn request_whole() {
    request_as(true);
}

fn emit(ev: &str, kv: &[(&str, String)]) {
    crate::probe_live::emit_ext(ev, kv);
}

/// A line for the menu's status (undress.rs).
pub(crate) fn note(s: &str, good: bool) {
    tell(s, good);
}

/// Take Off Everything / Stay Undressed (undress.rs, Kerosene's method): the look the live player is dressed in next,
/// the worn list minus the clothes that must be off. Taken by the Wear job that starts.
static UNDRESS: Mutex<Option<Vec<u32>>> = Mutex::new(None);

/// Script thread: Wear `look` on the played lead as a take-off (source "undress"): no menu, no saved-look side
/// effects, no underwear added, and a look without any piece is allowed.
pub(crate) fn request_undress(look: Vec<u32>) {
    if let Ok(mut u) = UNDRESS.lock() {
        *u = Some(look);
    }
    RESTORE.store(false, Release);
    STRICT.store(false, Release);
    raise_request();
    emit("player_wear_requested", &[("source", "undress".into())]);
}

fn tell(s: &str, good: bool) {
    if let Ok(mut n) = NOTES.lock() {
        if n.len() < 8 {
            n.push((s.to_string(), good));
        }
    }
}

/// UI thread: confirmed Full reset Wear. Dresses the save/fresh look without re-arming `dress_gate`, `villain-wear-worn.txt`
/// or `villain-wear-hairstyle.txt`.
pub fn request_full_reset() {
    RESTORE.store(false, Release);
    FULL_RESET.store(true, Release);
    STRICT.store(false, Release);
    save_sliders();
    raise_request();
    emit("player_wear_full_reset_requested", &[]);
}

/// UI thread: when a lead's loaded save held another character's body (`SAVE_HAD_MIXED_BODY`), stages their clean
/// stock outfit from `SAVE_LOOK` and triggers a Full reset (so Character tab Switch back / Restore original can also
/// heal a cross-lead contaminated save directly). Returns true if a repair was started.
pub fn request_mixed_body_repair() -> bool {
    if !SAVE_HAD_MIXED_BODY.load(Acquire) {
        return false;
    }
    let Some(pieces) = save_look().filter(|p| !p.is_empty()) else {
        return false;
    };
    let items: Vec<u32> = pieces.iter().map(|p| p.item).collect();
    let vars: Vec<(u32, u32)> = pieces.iter().map(|p| (p.item, p.pack)).collect();
    publish_base_and_vars(&items, &vars);
    request_full_reset();
    true
}

pub fn base_rev() -> u64 {
    BASE_REV.load(Acquire)
}

pub fn save_look_rev() -> u64 {
    SAVE_LOOK_REV.load(Acquire)
}

/// UI thread, a confirmed Wear: the body, face, walk, eye and panel choices of the character in the menu are
/// saved. True: the eye colour changed.
pub fn save_sliders() -> bool {
    crate::body_shape::wear_save();
    crate::walk_style::wear_save();
    crate::face_sculpt::wear_save();
    let eye_changed = crate::eye_colour::wear_save();
    crate::addon_host::panels_wear_save();
    eye_changed
}

/// UI thread: a confirmed Wear with no outfit change (eyes, face, body or bounce only): those are saved and the player
/// is not dressed again — except under `Lead` eye scope when an eye colour changed or `EYE_ON` is active while the
/// player is not yet wearing an eye child (`0xfffb00c0+`), which swaps the private eye child onto the player via a dress.
pub fn request_saves_only() {
    let eye_changed = save_sliders();
    let global = crate::eye_colour::is_global_scope();
    let eye_on = crate::add_items::EYE_ON.load(Relaxed);
    let has_child = if !global && !eye_changed && eye_on { player_wears_eye_child() } else { false };
    // a player with no eye item at all (a save dropped the runtime-only eye child): dressed again, so the lead's own
    // eye goes on with the look (coll_dress::covered; owner 12-17: default eyes + Wear left empty sockets)
    let no_eye = player_has_no_eye();
    if no_eye || saves_only_needs_eye_wear(eye_changed, global, eye_on, has_child) {
        RESTORE.store(false, Release);
        STRICT.store(false, Release);
        raise_request();
        emit("player_wear_requested", &[("why", "eye_colour".into())]);
    } else {
        emit("player_wear_saves_only", &[]);
    }
}

fn saves_only_needs_eye_wear(eye_changed: bool, global_scope: bool, eye_on: bool, player_has_eye_child: bool) -> bool {
    !global_scope && (eye_changed || (eye_on && !player_has_eye_child))
}

/// Whether the player's worn look holds no eye item (unreadable: false, nothing is done).
fn player_has_no_eye() -> bool {
    let b = base();
    if b == 0 {
        return false;
    }
    let pr = pl::read_player(&crate::live::ProcMem, b);
    let Some(meta) = pr.meta else {
        return false;
    };
    pl::read_worn(&crate::live::ProcMem, meta).ok().is_some_and(|(w, _)| w.len() >= 15 && !w.iter().any(|p| crate::pswap::wears::item_is_eye(b, p.item)))
}

fn player_wears_eye_child() -> bool {
    let b = base();
    if b == 0 {
        return false;
    }
    let pr = pl::read_player(&crate::live::ProcMem, b);
    let Some(meta) = pr.meta else {
        return false;
    };
    pl::read_worn(&crate::live::ProcMem, meta)
        .ok()
        .is_some_and(|(w, _)| w.iter().any(|p| crate::add_items_logic::is_eye_child(p.item)))
}

pub fn request() {
    request_as(false);
}

fn request_as(strict: bool) {
    RESTORE.store(false, Release);
    FULL_RESET.store(false, Release);
    STRICT.store(strict, Release);
    save_sliders();
    raise_request();
    emit("player_wear_requested", &[]);
}

/// A Wear is asked for and its job has not picked it up yet. The menu closes once the job runs: the job never needs the
/// menu, and its read-back can wait up to `LIVE_SETTLE_MS` (run 12-20: the menu stayed open after Wear and took a
/// second F5).
pub(crate) fn asked() -> bool {
    REQUEST.load(Relaxed)
}

/// UI thread: what to show in the status line since the last call.
/// A Wear is asked for or in flight (the appearance watcher leaves the player alone meanwhile).
pub(crate) fn busy() -> bool {
    REQUEST.load(Relaxed) || JOB.try_lock().map_or(true, |j| j.is_some())
}

/// Whose wardrobe a player ped without a character hash uses (true: Jason's): the lead whose model it has, else the lead
/// who plays as that person. None: neither is known.
fn lead_of_ped(model: Option<u64>, played: Option<bool>) -> Option<bool> {
    model.and_then(crate::target_logic::male_of_model).or(played)
}

/// The lead the running Wear dresses: 0 Lucia, 1 Jason.
static WEAR_LEAD: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A Wear is asked for, or in flight on lead `index`. The title dresses the other lead meanwhile too, and they keep the
/// character picked for them (Hakuna 12-24: a look worn by Lucia turned Jason back into himself).
pub(crate) fn busy_on(index: usize) -> bool {
    REQUEST.load(Relaxed) || (busy() && WEAR_LEAD.load(Relaxed) == index)
}

pub fn take_notes() -> Vec<(String, bool)> {
    NOTES.lock().map(|mut n| std::mem::take(&mut *n)).unwrap_or_default()
}

/// UI thread, once: the catalog ids (adult wardrobe).
pub fn set_catalog(ids: impl Iterator<Item = u32>) {
    let mut v: Vec<u32> = ids.collect();
    v.sort_unstable();
    v.dedup();
    let _ = CATALOG.set(v);
}

/// Frame thread: the takeover's base look (what Undo / Redo / Reset / Keep leave the copy in). Optional: without it
/// the copy's worn list is used. UNWIRED: needs one call in probe_live's takeover (see findings/CM-wear-on-player.md).
#[allow(dead_code)]
/// The base look last published (the menu marks those cards as worn); `None` before the first.
pub fn published_base() -> Option<Vec<u32>> {
    BASE.try_lock().ok().and_then(|b| b.clone())
}

#[cfg(feature = "testkit")]
/// The base outfit variants last published (`BASE_VARS`).
pub fn published_vars() -> Vec<(u32, u32)> {
    BASE_VARS.try_lock().ok().map(|v| v.clone()).unwrap_or_default()
}

/// The base look last published combined with its variants (`DEFAULT_PACK` when no variant is set).
pub fn published_pairs() -> Option<Vec<cac_core::Piece>> {
    let base = BASE.try_lock().ok()?.clone()?;
    let vars = BASE_VARS.try_lock().ok().map(|v| v.clone()).unwrap_or_default();
    Some(
        base.into_iter()
            .map(|item| {
                let pack = vars
                    .iter()
                    .find(|(i, _)| *i == item)
                    .map(|(_, v)| *v)
                    .filter(|v| *v != 0)
                    .unwrap_or(cac_core::DEFAULT_PACK);
                cac_core::Piece { item, pack }
            })
            .collect(),
    )
}

/// UI thread: atomically publishes both base items and variants before `request()` (race-free quick-outfit apply).
pub fn publish_base_and_vars(items: &[u32], vars: &[(u32, u32)]) {
    let mut b = BASE.lock().unwrap_or_else(|e| e.into_inner());
    let mut v = BASE_VARS.lock().unwrap_or_else(|e| e.into_inner());
    *b = Some(items.to_vec());
    *v = vars.to_vec();
    BASE_FOR.store(crate::preview_copy::COPY_PED.load(Acquire), Release);
    BASE_REV.fetch_add(1, Release);
}

/// Frame thread: the edited character's look book key and stand-in, before `publish_base`.
pub fn set_look_key(key: u64, stand_in: usize) {
    KEY.store(key, Relaxed);
    BASE_FOR.store(stand_in, Relaxed);
}

/// The base last published for this stand-in, with its variants (a person's kept look, preview_copy).
pub fn published_base_for(stand_in: usize) -> Option<(Vec<u32>, Vec<(u32, u32)>)> {
    if stand_in == 0 || BASE_FOR.load(Relaxed) != stand_in {
        return None;
    }
    let b = published_base()?;
    let v = BASE_VARS.try_lock().ok().map(|v| v.clone()).unwrap_or_default();
    (BASE_FOR.load(Relaxed) == stand_in).then_some((b, v))
}

pub fn publish_base(look: &[u32]) {
    let key = KEY.load(Relaxed);
    if let Ok(mut s) = START.try_lock() {
        if look.len() >= 4 && !s.iter().any(|(k, _)| *k == key) && s.len() < 8 {
            let slots = crate::probe_logic::COPY_SLOTS.try_lock().map(|g| g.clone()).unwrap_or_default();
            if slots.is_empty() || crate::fitness::has_valid_anatomy(&slots) {
                // Modmee orig.inc: the first validated look of a character is kept beside the DLL and wins over what
                // is worn now (which may already hold this mod's pieces); only the first one is ever written here.
                // GUESS: Modmee's `orig_dirty` (a look the mod already changed is not 'before') is not ported: the anatomy
                // check is the only gate, so a first run over an already changed outfit keeps that outfit.
                let kept = (key != 0 && !slots.is_empty()).then(|| original_load_or_keep(key, &slots)).flatten();
                s.push((key, kept.unwrap_or_else(|| look.to_vec())));
            }
        }
    }
    if let Ok(mut b) = BASE.try_lock() {
        if b.as_deref() != Some(look) {
            *b = Some(look.to_vec());
            BASE_REV.fetch_add(1, Release);
        }
    }
}

fn cache_first_look(key: u64, pairs: Vec<(u32, u32)>) {
    if key == 0 {
        return;
    }
    if let Ok(mut c) = FIRST_LOOKS.lock() {
        match c.iter_mut().find(|e| e.0 == key) {
            Some(e) => e.1 = pairs,
            None => {
                if c.len() >= 16 {
                    c.remove(0);
                }
                c.push((key, pairs));
            }
        }
    }
}

/// Script thread (once per session): preloads `KEPT` and lead `first_look` files so `chosen_head`, `chosen_face` and
/// `first_look` never block or touch disk inside the `APPLY_OUTFIT` hook.
fn prime_hook_caches() {
    if HOOK_CACHE_PRIMED.swap(true, AcqRel) {
        return;
    }
    let _ = with_kept(|_| ());
    for key in [cac_core::LUCIA_KEY, cac_core::JASON_KEY] {
        let pairs = crate::beside(&wl::original_file(key))
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| wl::parse_original(&t))
            .unwrap_or_default()
            .into_iter()
            .map(|(item, _)| (item, pl::DEFAULT_PACK))
            .collect();
        cache_first_look(key, pairs);
    }
}

/// The kept original look of this character (items), or the given one written as the original (None: the file could
/// not be read or written; the session's own copy is used).
fn original_load_or_keep(key: u64, slots: &[(u32, u32)]) -> Option<Vec<u32>> {
    let path = crate::beside(&wl::original_file(key))?;
    if let Some(kept) = std::fs::read_to_string(&path).ok().and_then(|t| wl::parse_original(&t)) {
        cache_first_look(key, kept.iter().map(|&(item, _)| (item, pl::DEFAULT_PACK)).collect());
        emit("player_wear_original_loaded", &[("pieces", kept.len().to_string())]);
        return Some(kept.into_iter().map(|p| p.0).collect());
    }
    original_write(&path, slots);
    cache_first_look(key, slots.iter().map(|&(item, _)| (item, pl::DEFAULT_PACK)).collect());
    None
}

fn original_write(path: &std::path::Path, slots: &[(u32, u32)]) {
    let tmp = path.with_extension("txt.new");
    let ok = std::fs::write(&tmp, wl::encode_original(slots)).and_then(|()| std::fs::rename(&tmp, path)).is_ok();
    emit("player_wear_original_kept", &[("pieces", slots.len().to_string()), ("written", ok.to_string())]);
}

/// Frame thread: the base's outfit variants (`Takeover::base_vars`).
pub fn publish_vars(vars: &[(u32, u32)]) {
    if let Ok(mut b) = BASE_VARS.try_lock() {
        if b.as_slice() != vars {
            *b = vars.to_vec();
            BASE_REV.fetch_add(1, Release);
        }
    }
}

/// The menu closed: a published base belongs to that session only.
pub fn forget_base() {
    if let Ok(mut b) = BASE.lock() {
        *b = None;
    }
    if let Ok(mut v) = BASE_VARS.lock() {
        v.clear();
    }
    // START stays (Modmee orig.inc: the original look is never dropped when the editor closes): the file beside the
    // DLL keeps it across sessions too
    BASE_FOR.store(0, Relaxed);
    KEY.store(0, Relaxed);
    LIVE_EYE_DONE.store(0, Relaxed);
    BASE_REV.fetch_add(1, Release);
}

/// The live player's worn items (sorted), read without the menu.
pub(crate) fn live_worn_items() -> Option<Vec<u32>> {
    let b = base();
    if b == 0 {
        return None;
    }
    let pr = pl::read_player(&crate::live::ProcMem, b);
    let w = pl::read_worn(&crate::live::ProcMem, pr.meta?).ok()?.0;
    let items = pl::items_of(&w);
    (!items.is_empty()).then_some(items)
}

/// Script thread, every tick (owner 12-17: the title loaded Lucia with stock brown eyes until the menu opened). Under
/// Lead eye scope the colour shows only on a ped wearing the private eye child, which only a dress puts on. Once the
/// live player is ready, dress them in what they wear now plus the eye child, once per load or model change; nothing
/// when the book has no colour for the model (`EYE_ON` off) or the child is already worn.
fn live_eye_tick() {
    let model = crate::coll_dress::PLAYER_MODEL.load(Relaxed);
    let eye_on = crate::add_items::EYE_ON.load(Relaxed);
    if model == 0 || !eye_on || LIVE_EYE_DONE.load(Relaxed) == model || REQUEST.load(Relaxed) || crate::preview_copy::COPY_PED.load(Acquire) != 0 {
        return;
    }
    let Some(me) = player() else { return };
    let mut s = wl::LiveEye {
        global_scope: crate::eye_colour::is_global_scope(),
        tex_enabled: true,
        eye_on,
        menu_open: crate::preview_copy::WANT.load(Relaxed),
        job_busy: busy(),
        model,
        done_for: LIVE_EYE_DONE.load(Relaxed),
        wants_pending: crate::add_items::eye_wants_pending(),
        blocked: false,
        wears_child: false,
    };
    // cheap checks first: the guards and the worn read only run when the rest says it is due
    if !wl::live_eye_dress_due(&wl::LiveEye { blocked: false, wears_child: false, ..s }) {
        return;
    }
    s.blocked = blocked(me).is_some();
    if s.blocked {
        return;
    }
    s.wears_child = player_wears_eye_child();
    if s.wears_child {
        LIVE_EYE_DONE.store(model, Relaxed);
        return;
    }
    if !wl::live_eye_dress_due(&s) {
        return;
    }
    LIVE_EYE_DONE.store(model, Relaxed);
    LIVE_EYE_START.store(true, Release);
    RESTORE.store(false, Release);
    STRICT.store(false, Release);
    raise_request();
    emit("player_wear_requested", &[("why", "eye_colour_at_load".into()), ("model", pl::hex64(model))]);
}

/// The lead's fresh outfit, for a save that holds somebody else's body on a lead who plays as nobody: Reset and Full
/// reset went back to that body, so nothing in the menu led out of it.
fn fresh_for_mixed(pairs: &[cac_core::Piece]) -> Option<Vec<cac_core::Piece>> {
    // read from the ped itself: after a change of lead `PLAYER_MODEL` can still name the one before
    let model = pl::read_player(&crate::live::ProcMem, base()).model_key?;
    if !is_story_lead_model(model) || hair_key(model) != model || crate::data_files::external_swap() {
        return None;
    }
    let who = if model == cac_core::JASON_KEY { wl::CHAR_JASON } else { wl::CHAR_LUCIA };
    let items: Vec<u32> = pairs.iter().map(|p| plain_item(p.item)).collect();
    // without the catalog nobody knows which eyes a player can choose
    let others_eyes = |i: u32| CATALOG.get().is_some() && crate::probe_logic::known_slot(i) == Some(crate::add_items_logic::EYE_CATEGORY) && !crate::add_items_logic::is_eye_child(i) && !in_catalog(i);
    crate::story_body_logic::anothers_body(who, &items, &others_eyes)
        .then(|| crate::story_body_logic::fresh_outfit(who).into_iter().map(|(item, pack)| cac_core::Piece { item, pack }).collect())
}

/// Script thread, every tick, before the load-time dresses below: reads the save's own look once per load.
fn save_look_tick() {
    if crate::script_host::save_loading(base()) {
        SAVE_LOOK_DUE.store(true, Release);
        return;
    }
    let Some(me) = player() else { return };
    // no wait for control (as the load-time dresses below have): a Wear they ask for starts on a later tick, after this read
    if !SAVE_LOOK_DUE.load(Acquire) {
        if let Ok(mut l) = SAVE_LOOK.try_lock() {
            if l.as_ref().is_some_and(|(h, _)| *h != me) {
                *l = None;
                SAVE_LOOK_REV.fetch_add(1, Release);
                // Re-arm capture for the new ped (lead switch / respawn) so Full reset stays available.
                SAVE_LOOK_DUE.store(true, Release);
                emit("save_look_dropped", &[("why", "other_ped".into())]);
            }
        }
        return;
    }
    // as a restore point reads it: the clothes and the appearance pieces
    let Some(pairs) = crate::restore_points::live_pieces() else { return };
    SAVE_LOOK_DUE.store(false, Release);
    let fresh = fresh_for_mixed(&pairs);
    SAVE_HAD_MIXED_BODY.store(fresh.is_some(), Release);
    emit("save_look_read", &[("pieces", pairs.len().to_string()), ("anothers_body", fresh.is_some().to_string())]);
    let pairs = fresh.unwrap_or(pairs);
    if let Ok(mut l) = SAVE_LOOK.lock() {
        *l = Some((me, pairs));
    }
    SAVE_LOOK_READS.fetch_add(1, Release);
    SAVE_LOOK_REV.fetch_add(1, Release);
}

/// How many times a load's look was read (`save_look`): changes once per load.
pub fn save_look_reads() -> u32 {
    SAVE_LOOK_READS.load(Acquire)
}

/// Whether `item` is a primary hairstyle (catalog `"Hairstyles"` or metaped category `0x864B_03AE`, excluding beards).
fn is_hairstyle_item(item: u32) -> bool {
    crate::catalog().and_then(|c| c.get(item)).is_some_and(|it| it.category == "Hairstyles")
        || item_cat(item) == Some(0x864B_03AE)
}

fn is_story_lead_model(model: u64) -> bool {
    model == cac_core::LUCIA_KEY || model == cac_core::JASON_KEY
}

/// Which lead (0 Lucia, 1 Jason) a lead model is.
fn lead_index(model: u64) -> usize {
    usize::from(model == cac_core::JASON_KEY)
}

/// Whose hair a lead's pick is: the character they play as (Protagonist Swap), or their own model.
fn hair_key(model: u64) -> u64 {
    use crate::pswap::settings as ps;
    match ps::character(lead_index(model)).key {
        0 => model,
        _ if ps::restore() => model,
        key => key,
    }
}

/// The lead is to play as the character of `key` but still has their own head (the character's looks are not in, or were
/// not found): that character's hair and make-up do not belong on it.
fn not_yet_worn(model: u64, key: u64) -> bool {
    key != model && !crate::pswap::wears::lead_wears_other(lead_index(model))
}

/// The hairstyle picked for whoever the lead of `model` plays as, for the dress hook: None too while the list is busy.
pub(crate) fn picked_hairstyle(model: u64) -> Option<(u32, u32)> {
    let key = hair_key(model);
    SAVED_HAIRSTYLES.try_lock().ok()?.as_ref()?.iter().find(|e| e.0 == key).map(|e| (e.1, e.2))
}

/// A character or whole outfit was chosen in the menu for lead `index`: it comes with its own hair.
pub(crate) fn forget_swapped_hair(index: usize) {
    let model = if index == 1 { cac_core::JASON_KEY } else { cac_core::LUCIA_KEY };
    crate::pswap::wears::forget_title_hair(index);
    crate::pswap::wears::look_picked(Some(index));
    if hair_key(model) != model {
        save_kept(hair_key(model), None, "new_character");
        save_hairstyle_for(model, None);
    }
}

/// The pick a barber's or mirror's choice took the place of (`BarberPick`).
static TITLE_PICK_BEFORE: Mutex<wl::BarberPick> = Mutex::new(wl::BarberPick::new());

/// The hair chosen at a barber or mirror stands as the pick.
pub(crate) fn keep_title_pick() {
    TITLE_PICK_BEFORE.lock().unwrap_or_else(|e| e.into_inner()).keep();
}

/// Keeps a hairstyle chosen at a barber or mirror for the character the lead plays as (`TitleHair`) as their pick.
fn title_hair_tick(model: u64, key: u64) {
    let lead = lead_index(model);
    let chosen = crate::pswap::wears::title_hairstyle(lead, is_hairstyle_item);
    let Ok(mut before) = TITLE_PICK_BEFORE.lock() else { return };
    let Some(pick) = before.step((lead, key), saved_hairstyle_for(model), chosen) else { return };
    save_hairstyle_for(model, pick);
    if let (Some(c), Ok(mut w)) = (chosen, HAIR_WATCH.lock()) {
        w.get_or_insert_with(Default::default).picked(key, c.0, None, None);
    }
}

fn saved_hairstyle_for(model: u64) -> Option<(u32, u32)> {
    if !is_story_lead_model(model) {
        return None;
    }
    let model = hair_key(model);
    let mut g = SAVED_HAIRSTYLES.lock().ok()?;
    let list = g.get_or_insert_with(|| {
        crate::read_beside(wl::HAIRSTYLE_FILE, 16 * 1024)
            .and_then(Result::ok)
            .map(|t| wl::parse_hairstyles(&t))
            .unwrap_or_default()
    });
    list.iter().find(|&&(m, _, _)| m == model).map(|&(_, i, v)| (i, v))
}

fn save_hairstyle_for(model: u64, pick: Option<(u32, u32)>) {
    if !is_story_lead_model(model) || (pick.is_some() && crate::data_files::external_swap()) {
        return;
    }
    let model = hair_key(model);
    let Ok(mut g) = SAVED_HAIRSTYLES.lock() else { return };
    let list = g.get_or_insert_with(|| {
        crate::read_beside(wl::HAIRSTYLE_FILE, 16 * 1024)
            .and_then(Result::ok)
            .map(|t| wl::parse_hairstyles(&t))
            .unwrap_or_default()
    });
    if wl::set_hairstyle_entry(list, model, pick) {
        let text = wl::encode_hairstyles(list);
        let _ = crate::write_beside_atomic(wl::HAIRSTYLE_FILE, &text);
        emit(
            "player_wear_hairstyle_saved",
            &[
                ("model", pl::hex64(model)),
                ("item", pick.map_or("cleared".into(), |(i, _)| pl::hex32(i))),
            ],
        );
    }
}

/// The slot words of `item` as the live player wears it (its variant is one of them).
fn live_slot_words(item: u32) -> Option<[u32; 8]> {
    let meta = pl::read_player(&crate::live::ProcMem, base()).meta?;
    pl::read_worn(&crate::live::ProcMem, meta).ok()?.0.iter().find(|w| w.item == item).map(|w| w.words)
}

/// The clothes of a worn list that a title dress changes and a barber does not, headwear with them.
fn clothes_of(worn: &[u32]) -> Vec<u32> {
    let clothes = |i: &u32| crate::catalog().and_then(|c| c.get(*i)).is_some_and(|it| pl::covers_body(&it.category) || it.category == "Shoes" || pl::is_headwear_cat(&it.category));
    worn.iter().copied().filter(clothes).collect()
}

/// Asks for the picked hairstyle over what the live player wears now, in its variant for the headwear worn with it.
fn put_hair_on(model: u64, worn: &[u32], (hair, var): (u32, u32), why: &str) {
    let look = wl::replace_hairstyle(worn, hair, is_hairstyle_item);
    let (_, tucked, _) = cac_core::styles::headwear_hair(&look, &mut |i| crate::catalog_category(i), &crate::headwear_hair_var);
    let var = tucked.iter().find(|(i, _)| *i == hair).map_or(var, |p| p.1);
    if let Ok(mut slot) = LIVE_HAIR_SWAP.lock() {
        *slot = Some((hair, var));
    }
    LIVE_EYE_START.store(true, Release);
    RESTORE.store(false, Release);
    STRICT.store(false, Release);
    raise_request();
    crate::log(&format!("hair: {why}: puts {hair:#010x} back on {model:#018x}"));
    emit("player_wear_requested", &[("why", why.into()), ("model", pl::hex64(model)), ("item", pl::hex32(hair)), ("var", pl::hex32(var))]);
}

/// Script thread, every tick: keeps the hairstyle picked in the menu on the lead. Once after a start or a save load
/// (hair is not stored under `WARDROBE_ITEM`, so the title comes back with its own), and again whenever the title
/// dresses them with its own hair. A haircut in the title replaces the pick (`HairWatch`).
fn live_hair_tick() {
    let model = crate::coll_dress::PLAYER_MODEL.load(Relaxed);
    // on the character's own model: a barber's choice is kept as the pick, the dress hook puts it on (`body_worn`)
    if let Some(lead) = crate::pswap::wears::lead_built_from(model).filter(|_| !busy() && !crate::model_swap::playing_other()) {
        return title_hair_tick(lead, hair_key(lead));
    }
    if !is_story_lead_model(model)
        || REQUEST.load(Relaxed)
        || busy()
        || crate::preview_copy::WANT.load(Relaxed)
        || crate::preview_copy::COPY_PED.load(Acquire) != 0
        || crate::model_swap::playing_other()
    {
        return;
    }
    let key = hair_key(model);
    if not_yet_worn(model, key) {
        return;
    }
    if key != model {
        title_hair_tick(model, key);
    }
    let Some(pick) = saved_hairstyle_for(model) else {
        LIVE_HAIR_DONE.store(key, Relaxed);
        return;
    };
    let watching = LIVE_HAIR_DONE.load(Relaxed) == key;
    if watching {
        let now = crate::preview_copy::now_ms();
        if now < LIVE_HAIR_WATCH_NEXT_MS.load(Relaxed) {
            return;
        }
        LIVE_HAIR_WATCH_NEXT_MS.store(now + 500, Relaxed);
    }
    let Some(me) = player() else { return };
    if blocked(me).is_some() {
        return;
    }
    let Some(worn) = live_worn_items() else { return };
    // another character's hair is unknown to the title until their pack is in, and it is needed again after a mask
    crate::pack_hold::note_needed([pick.0]);
    if !watching && !worn.contains(&pick.0) && crate::pack_hold::any_loading(&[pick.0]) {
        let now = crate::preview_copy::now_ms();
        let since = LIVE_HAIR_PACK_SINCE.compare_exchange(0, now, Relaxed, Relaxed).err().unwrap_or(now);
        if now.saturating_sub(since) < crate::pack_hold_logic::WAIT_MS {
            return;
        }
        crate::log(&format!("hair: the pack of {:#010x} did not load in time", pick.0));
    }
    LIVE_HAIR_PACK_SINCE.store(0, Relaxed);
    let hair = worn.iter().copied().find(|&i| is_hairstyle_item(i));
    let Ok(mut watch) = HAIR_WATCH.lock() else { return };
    let watch = watch.get_or_insert_with(Default::default);
    if !watching {
        LIVE_HAIR_DONE.store(key, Relaxed);
        if worn.contains(&pick.0) {
            watch.picked(key, pick.0, None, None);
        } else {
            watch.at_load(key, hair, clothes_of(&worn));
            put_hair_on(model, &worn, pick, "hairstyle_at_load");
        }
        return;
    }
    let lock_wear = crate::dress_gate::sync_keep_wear_look();
    let headwear = |i: u32| crate::catalog_category(i).is_some_and(|c| pl::is_headwear_cat(&c));
    let (over, ..) = cac_core::styles::headwear_hair(&worn, &mut |i| crate::catalog_category(i), &crate::headwear_hair_var);
    let covered = over != cac_core::styles::HeadwearKind::None;
    match watch.see(pick.0, hair, covered, clothes_of(&worn), &headwear) {
        wl::HairSeen::Same if hair == Some(pick.0) => {
            let Some(words) = live_slot_words(pick.0) else { return };
            let read = || capture_appearance(me).ok()?.into_iter().find(|p| p.0 == pick.0).map(|p| p.1);
            if let Some(var) = watch.restyled(words, read) {
                if !lock_wear {
                    save_hairstyle_for(model, Some((pick.0, var)));
                    let _ = crate::dress_gate::update_item_var(lead_index(model), pick.0, var);
                    title_dyed_hair(model == cac_core::JASON_KEY); // a hairstyle's variant is its colour
                } else {
                    put_hair_on(model, &worn, pick, "hairstyle_keep_wear_look");
                }
            }
            if watch.left_tucked(covered) {
                put_hair_on(model, &worn, pick, "hairstyle_after_headwear");
            }
        }
        wl::HairSeen::Same => {}
        wl::HairSeen::TitleDressed => put_hair_on(model, &worn, pick, "hairstyle_after_title_dress"),
        wl::HairSeen::Haircut if lock_wear => {
            put_hair_on(model, &worn, pick, "hairstyle_keep_wear_look");
        }
        wl::HairSeen::Haircut => {
            // the save keeps a lead's own haircut; a character's is kept here. Also release the old Wear hairstyle
            // from dress_gate so further salon haircuts (including back to stock) are never overridden.
            let cut = hair.filter(|_| key != model).map(|h| {
                let var = capture_appearance(me).ok().and_then(|p| p.into_iter().find(|p| p.0 == h)).map_or(0, |p| p.1);
                (h, if var == 0 || cac_core::styles::is_headwear_hair_var(var) { pl::DEFAULT_PACK } else { var })
            });
            save_hairstyle_for(model, cut);
            let _ = crate::dress_gate::release(lead_index(model), &[pick.0]);
            if let Some(cut) = cut {
                watch.picked(key, cut.0, None, None);
            }
            emit("player_wear_hairstyle_cleared_ingame", &[("model", pl::hex64(model)), ("new_item", pl::hex32(hair.unwrap_or(0)))]);
        }
    }
}

/// Full reset, worn: the pieces the last Wear could only put on live are not put back at the next load.
pub fn forget_live_only() {
    let model = crate::coll_dress::PLAYER_MODEL.load(Relaxed);
    save_kept(hair_key(model), None, "full_reset");
    save_hairstyle_for(model, None);
}

/// A save-load began (script_host): the save's look is read again once it ends.
pub fn on_save_load() {
    SAVE_LOOK_DUE.store(true, Release);
    SAVE_HAD_MIXED_BODY.store(false, Release);
    LIVE_HAIR_DONE.store(0, Relaxed);
    LIVE_HAIR_PACK_SINCE.store(0, Relaxed);
    KEPT_FRESH[0].store(true, Release);
    KEPT_FRESH[1].store(true, Release);
    KEPT_DONE.store(0, Relaxed);
    KEPT_TRIES.store(0, Relaxed);
    KEPT_DRESSES.store(0, Relaxed);
}

/// The look the loaded save gave the played character (Full reset). Waits for the lock (held only for a swap): a
/// missed read would read as no look and drop a Full reset not worn yet.
pub fn save_look() -> Option<Vec<cac_core::Piece>> {
    SAVE_LOOK.lock().ok()?.as_ref().map(|(_, p)| p.clone())
}

/// A worn or kept piece as the catalog knows it: Villain Wear's own copies stand for the piece they were made from.
fn plain_item(item: u32) -> u32 {
    crate::add_items_logic::parent_of_added_child(item).unwrap_or(item)
}

/// The pieces the kept look is about: everything a player can choose but the hairstyle (`HairWatch`), never the body.
fn is_kept_piece(item: u32) -> bool {
    kept_in_slot(item, crate::probe_logic::known_slot(item))
}

/// As `is_kept_piece`, for a piece read from a worn list with its slot: another character's eyelashes are in no catalog,
/// only their slot tells what they are.
fn kept_in_slot(item: u32, slot: Option<u32>) -> bool {
    if slot.is_some_and(crate::probe_logic::is_lash_slot) && !crate::probe_logic::BASE_LASH_KITS.contains(&item) {
        return true;
    }
    in_catalog(item)
        && !wl::is_body(item)
        && !cac_core::outfits::LUCIA_BODY.contains(&item)
        && !crate::appearance_logic::JASON_BODY.contains(&item)
        && !is_hairstyle_item(item)
}

/// The kept pieces of a dress besides clothes (make-up, tattoos, beards), for `kl::Watch::dressed`.
fn put_on(pairs: &[(u32, u32)]) -> Vec<u32> {
    pairs.iter().map(|p| plain_item(p.0)).filter(|&i| is_kept_piece(i) && !is_clothing_item(i)).collect()
}

fn is_clothing_item(item: u32) -> bool {
    crate::catalog().and_then(|c| c.get(item)).is_some_and(|it| crate::undress_logic::is_clothing(&it.category))
}

/// Male facial hair on Lucia as herself (never a valid auto-absorbed piece; prevents cross-lead beard contamination).
fn wrong_gender_facial_hair(item: u32, key: u64) -> bool {
    key == cac_core::LUCIA_KEY
        && crate::catalog()
            .and_then(|c| c.get(item))
            .is_some_and(|it| it.category == "Facial Hair" && it.gender == cac_core::Gender::Male)
}

fn with_kept<R>(f: impl FnOnce(&mut Vec<kl::Kept>) -> R) -> R {
    let mut g = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(|| crate::read_beside(kl::FILE, 256 * 1024).and_then(Result::ok).map(|t| kl::parse(&t)).unwrap_or_default()))
}

/// Non-blocking snapshot of `KEPT` for callers on the `APPLY_OUTFIT` hook thread (never blocks, never reads disk).
fn with_kept_nonblocking<R>(f: impl FnOnce(&[kl::Kept]) -> R) -> Option<R> {
    let g = KEPT.try_lock().ok()?;
    g.as_deref().map(f)
}

/// The brows, lashes and brow colour the player chose for the character of `key`, in the menu or at a barber.
/// Non-blocking: safe to call inside `APPLY_OUTFIT`.
pub(crate) fn chosen_face(key: u64) -> Vec<(u32, u32)> {
    let mut pieces = with_kept_nonblocking(|l| l.iter().find(|k| k.key == key).map(|k| k.pieces.clone())).flatten().unwrap_or_default();
    pieces.retain(|&(i, _)| {
        !crate::story_body_logic::lucias_brows_or_lashes(i)
            && !wrong_gender_facial_hair(i, key)
            && crate::catalog_category(i).is_none_or(|c| matches!(c.as_str(), "Brows" | "Eyebrows" | "Lashes" | "Facial Hair & Brow Color"))
    });
    pieces
}

/// The character of `key` as the title had them when the menu first opened on them; empty when not cached yet.
/// Non-blocking: safe to call inside `APPLY_OUTFIT` (no disk I/O).
pub(crate) fn first_look(key: u64) -> Vec<(u32, u32)> {
    FIRST_LOOKS
        .try_lock()
        .ok()
        .and_then(|c| c.iter().find(|e| e.0 == key).map(|e| e.1.clone()))
        .unwrap_or_default()
}

fn save_kept(key: u64, look: Option<kl::Kept>, why: &str) {
    let n = look.as_ref().map_or(0, |l| l.pieces.len());
    let text = with_kept(|l| kl::set(l, key, look).then(|| kl::encode(l)));
    if let Some(text) = text {
        let ok = crate::write_beside_atomic(kl::FILE, &text);
        emit("player_wear_kept", &[("why", why.into()), ("character", pl::hex64(key)), ("pieces", n.to_string()), ("written", ok.to_string())]);
    }
}

fn story_outfit(male: bool) -> u32 {
    invoke(nat::GET_STORY_OUTFIT, &[u64::from(if male { wl::CHAR_JASON } else { wl::CHAR_LUCIA })]).map_or(0, |r| r[0] as u32)
}

/// The story outfit the kept look of the lead of `model` was worn over; 0: none.
pub(crate) fn kept_story(model: u64) -> u32 {
    let key = hair_key(model);
    with_kept(|l| l.iter().find(|k| k.key == key).map_or(0, |k| k.story))
}

/// A Wear ended with `pairs` on the lead of `model`: that is the look to come back to.
fn keep_worn(model: u64, pairs: &[(u32, u32)]) {
    if !is_story_lead_model(model) || pairs.is_empty() || crate::data_files::external_swap() {
        return;
    }
    let key = hair_key(model);
    let mut pieces: Vec<(u32, u32)> = Vec::new();
    for &(item, var) in pairs {
        let item = plain_item(item);
        if is_kept_piece(item) && !wrong_gender_facial_hair(item, key) && !pieces.iter().any(|p| p.0 == item) {
            pieces.push((item, var));
        }
    }
    save_kept(key, Some(kl::Kept { key, story: story_outfit(model == cac_core::JASON_KEY), pieces }), "wear");
}

/// Script thread, every tick: puts the kept look back once after a start, a save load or a change of lead, then takes
/// over what the title changes on the player (shops, tattoo parlors, salons, wardrobes).
fn kept_look_tick() {
    let model = crate::coll_dress::PLAYER_MODEL.load(Relaxed);
    if !is_story_lead_model(model)
        || SAVE_LOOK_DUE.load(Acquire)
        || REQUEST.load(Relaxed)
        || busy()
        || crate::preview_copy::WANT.load(Relaxed)
        || crate::preview_copy::COPY_PED.load(Acquire) != 0
        || crate::model_swap::playing_other()
    {
        return;
    }
    let key = hair_key(model);
    if not_yet_worn(model, key) {
        return;
    }
    // the hairstyle goes first: it asks for a dress of its own
    if LIVE_HAIR_DONE.load(Relaxed) != key {
        return;
    }
    let now = crate::preview_copy::now_ms();
    if now < KEPT_NEXT_MS.load(Relaxed) {
        return;
    }
    KEPT_NEXT_MS.store(now + 500, Relaxed);
    let Some(me) = player() else { return };
    if blocked(me).is_some() {
        return;
    }
    let Some(mut look) = with_kept(|l| l.iter().find(|k| k.key == key).cloned()) else {
        KEPT_DONE.store(key, Relaxed);
        return;
    };
    let b = base();
    let Some(slots) = pl::read_player(&crate::live::ProcMem, b).meta.and_then(|m| pl::read_worn(&crate::live::ProcMem, m).ok()).map(|w| w.0).filter(|w| !w.is_empty()) else { return };
    let worn: Vec<u32> = slots.iter().map(|s| s.item).collect();
    let male = model == cac_core::JASON_KEY;
    // never a choice of the player's (`story_body_logic::right_face`) and self-heal wrong-gender beards on Lucia
    let prev_len = look.pieces.len();
    look.pieces.retain(|p| !crate::story_body_logic::lucias_brows_or_lashes(p.0) && !wrong_gender_facial_hair(p.0, key));
    if look.pieces.len() != prev_len {
        save_kept(key, Some(look.clone()), "gender_hygiene");
    }
    let lock_wear = crate::dress_gate::sync_keep_wear_look();
    let story = if lock_wear {
        false
    } else {
        match story_outfit(male) {
            0 => false,
            s => s != look.story,
        }
    };
    let Ok(mut watch) = KEPT_WATCH.lock() else { return };
    let watch = watch.get_or_insert_with(Default::default);
    if KEPT_DONE.load(Relaxed) != key && watch.key != key {
        KEPT_TRIES.store(0, Relaxed);
        KEPT_DRESSES.store(0, Relaxed);
    }
    if KEPT_DONE.load(Relaxed) != key {
        let looks = KEPT_TRIES.fetch_add(1, Relaxed);
        if looks == 0 {
            // right after a load the title alone dressed them; on a change of lead they still wear what we put on
            let fresh = KEPT_FRESH[usize::from(male)].swap(false, AcqRel);
            let ours = |i: &u32| !fresh && look.pieces.iter().any(|p| p.0 == *i);
            watch.begin(key, worn.iter().map(|&i| plain_item(i)).filter(|i| !ours(i)).collect());
        }
        // a startup outfit is put on at each load by itself
        let lead = if male { cac_core::Gender::Male } else { cac_core::Gender::Female };
        if crate::saved_looks::quick_outfit_count(lead) > 0 || KEPT_DRESSES.load(Relaxed) >= KEPT_DRESSES_MAX {
            KEPT_DONE.store(key, Relaxed);
            return;
        }
        let ids: Vec<u32> = look.pieces.iter().map(|p| p.0).collect();
        crate::pack_hold::note_needed(ids.iter().copied());
        if crate::pack_hold::any_loading(&ids) && looks < KEPT_WAIT_LOOKS {
            return;
        }
        KEPT_DRESSES.fetch_add(1, Relaxed);
        if !put_kept_on(&worn, &look.pieces, story, "kept_look_at_load") {
            KEPT_DONE.store(key, Relaxed);
        }
        return;
    }
    // Never absorb pieces from a cross-lead contaminated live ped into `villain-wear-worn.txt`.
    let who = if male { wl::CHAR_JASON } else { wl::CHAR_LUCIA };
    if key == model && crate::story_body_logic::anothers_body(who, &worn, &|_| false) {
        return;
    }
    if lock_wear {
        // "Keep Wear look" is active: never let store/trunk/wardrobe/salon/mission changes overwrite the kept Wear
        // look; put the Wear look back if anything drifted (bounded by `KEPT_DRESSES_MAX`).
        let (want, _) = kept_over(&worn, &look.pieces, false);
        let has: Vec<u32> = worn.iter().map(|&i| plain_item(i)).collect();
        let aligned = want.iter().all(|&i| has.contains(&plain_item(i))) && has.iter().all(|i| want.iter().any(|&l| plain_item(l) == *i));
        if aligned {
            KEPT_DRESSES.store(0, Relaxed);
        } else if KEPT_DRESSES.load(Relaxed) < KEPT_DRESSES_MAX && put_kept_on(&worn, &look.pieces, false, "keep_wear_look") {
            KEPT_DRESSES.fetch_add(1, Relaxed);
        }
        return;
    }
    let seen: Vec<kl::Seen> = slots
        .iter()
        .map(|s| kl::Seen { item: plain_item(s.item), slot: s.cat, clothing: false, addon: false, words: s.words })
        .filter(|s| kept_in_slot(s.item, Some(s.slot)) && !wrong_gender_facial_hair(s.item, key))
        .map(|s| kl::Seen { clothing: is_clothing_item(s.item), addon: !is_vanilla_safe(s.item), ..s })
        .collect();
    let mut vars: Option<Vec<(u32, u32)>> = None;
    let had: Vec<u32> = look.pieces.iter().map(|p| p.0).collect();
    let change = watch.see(&mut look.pieces, seen, story, &mut |item| {
        let vars = vars.get_or_insert_with(|| {
            let mut v = capture(me).unwrap_or_default();
            v.extend(capture_appearance(me).unwrap_or_default());
            v
        });
        vars.iter().find(|p| plain_item(p.0) == item && p.1 != 0).map_or(pl::DEFAULT_PACK, |p| p.1)
    });
    let pieces = look.pieces.clone();
    if change.changed {
        // a hair colour chosen at a salon is not covered by the menu's
        let dyed = |i: &u32| crate::catalog().and_then(|c| c.get(*i)).is_some_and(|it| it.category == "Hair Color");
        if pieces.iter().any(|p| !had.contains(&p.0) && dyed(&p.0)) {
            title_dyed_hair(male);
        }
        save_kept(key, Some(look), "changed_in_game");
    }
    if change.put_back {
        put_kept_on(&worn, &pieces, story, "kept_look_after_title_dress");
    }
}

/// The title gave the lead another hair colour: the menu's own colour over it goes.
fn title_dyed_hair(male: bool) {
    if cac_body_pure::haircol::title_coloured(usize::from(male)) {
        emit("player_wear_hair_colour_ingame", &[("lead", if male { "Jason" } else { "Lucia" }.into())]);
    }
}

/// `kl::dress` with the title's own tables: what to wear, and the kept pieces of it with their variants.
fn kept_over(worn: &[u32], kept: &[(u32, u32)], story: bool) -> (Vec<u32>, Vec<(u32, u32)>) {
    let cats: Vec<String> = kept
        .iter()
        .filter(|&&(i, _)| !crate::probe_logic::is_non_brow_gel(plain_item(i)))
        .filter_map(|&(i, _)| match crate::catalog_category(i) {
            // only eyelashes are kept without a catalog row; right after a start their slot is not known yet
            None if !in_catalog(i) => Some("Lashes".to_string()),
            c => c,
        })
        .collect();
    // a brow or lash kit brings its own: with the lead's own one beside it the title refuses one of them
    let tracked = |i: u32| is_kept_piece(plain_item(i)) || crate::probe_logic::own_face_replaced(i, &cats);
    kl::dress(worn, kept, story, &tracked, &|i| is_clothing_item(plain_item(i)))
}

/// What the player chose for the lead of `model` besides clothes, for the peds of that lead they do not play: the kept
/// look, and the hairstyle. None: nothing was chosen, the lists are busy, or the lead is to play as another character
/// (asked for a ped with the lead's own head, which that character's choices do not belong on).
pub(crate) fn chosen_head(model: u64) -> Option<(Vec<(u32, u32)>, Option<(u32, u32)>)> {
    let key = hair_key(model);
    if key != model {
        return None;
    }
    let mut kept = with_kept_nonblocking(|l| l.iter().find(|k| k.key == key).map(|k| k.pieces.clone())).flatten().unwrap_or_default();
    kept.retain(|p| !crate::story_body_logic::lucias_brows_or_lashes(p.0) && !wrong_gender_facial_hair(p.0, key));
    let hair = picked_hairstyle(model);
    (!kept.is_empty() || hair.is_some()).then_some((kept, hair))
}

/// `pieces` (an outfit of the title's) with `chosen_head` on it: its clothes stay.
pub(crate) fn with_chosen_head(pieces: &[(u32, u32)], kept: &[(u32, u32)], hair: Option<(u32, u32)>) -> Vec<(u32, u32)> {
    let worn: Vec<u32> = pieces.iter().map(|p| p.0).collect();
    let (look, vars) = if kept.is_empty() { (worn, Vec::new()) } else { kept_over(&worn, kept, true) };
    kl::pieces_of(pieces, &look, &vars, hair, &is_hairstyle_item)
}

/// Asks for one dress of the kept look over the worn body, head and hair; false when it is on already.
fn put_kept_on(worn: &[u32], kept: &[(u32, u32)], story: bool, why: &str) -> bool {
    let (look, vars) = kept_over(worn, kept, story);
    let has: Vec<u32> = worn.iter().map(|&i| plain_item(i)).collect();
    if look.iter().all(|&i| has.contains(&plain_item(i))) && has.iter().all(|i| look.iter().any(|&l| plain_item(l) == *i)) {
        return false;
    }
    if let Ok(mut d) = KEPT_DRESS.lock() {
        *d = Some((look, vars));
    }
    LIVE_EYE_START.store(true, Release);
    RESTORE.store(false, Release);
    STRICT.store(false, Release);
    raise_request();
    emit("player_wear_requested", &[("why", why.into()), ("pieces", kept.len().to_string()), ("story", story.to_string())]);
    true
}

pub(crate) fn in_catalog(id: u32) -> bool {
    CATALOG.get().is_some_and(|c| c.binary_search(&id).is_ok())
}

// ------------------------------------------------------------------------------------------ job

/// Who a job dresses.
#[derive(Clone, Copy, PartialEq)]
enum Who {
    Player,
    /// The other lead (its own ped and inventory).
    Partner,
}

enum Step {
    /// Adding not-owned stock pieces to the wardrobe first (`unlock`); `settled` once the last call had a tick.
    Unlock { next: usize, settled: bool },
    Equip { next: usize },
    Live,
    LiveWait { coll: u32, key: (u64, u64), since: u64 },
    /// After the title took the look (`since`): read the worn list back and compare it with the request (Modmee
    /// dressgate.inc observe), again each tick until every piece is on or `LIVE_SETTLE_MS` passed; only what is on is
    /// published to dress_gate / appearance.
    LiveVerify { since: u64 },
}

struct Job {
    /// The player (the guards); `who` is the ped dressed (the player, or the other lead's ped).
    me: H,
    /// The player's model at the start: whose look and hair this is, also when the job ends.
    model: u64,
    who: H,
    whom: Who,
    /// "Jason" / "Lucia" for the other lead's lines, "" for the player.
    name: &'static str,
    look: Vec<u32>,
    inv: i32,
    male: bool,
    before: Vec<Owned>,
    plan: Option<Plan>,
    /// (index into `before`, on): unequips first, then equips.
    calls: Vec<(usize, bool)>,
    /// Pieces whose equip call returned 0 or was refused by VISE.
    call_failed: Vec<u32>,
    /// Look pieces that are NOT persistent (not owned, refused, or no wardrobe): live look only.
    live_only: Vec<u32>,
    /// The start outfit goes back (Reset after a Wear): no kept outfit's variants apply.
    restore: bool,
    /// Full reset from Looks tab: never re-arms `dress_gate`, `kept_look`, or persisted hairstyle.
    full_reset: bool,
    /// Take Off Everything / Stay Undressed (`source == "undress"`): clears `dress_gate`, never re-publishes it.
    undress: bool,
    /// The look is the live worn list (the load-time dresses): they do not change what the next load puts back.
    from_live: bool,
    /// Snapshot of `BASE_VARS` taken at `start()` so closing the menu mid-job cannot wipe kept-outfit variants.
    base_vars: Vec<(u32, u32)>,
    /// Earliest timestamp when `live_begin` started waiting for `add_items::eye_wants_pending()` (bounded 2 s).
    eye_wait_since: Option<u64>,
    step: Step,
    /// The live look's (item, variant) pairs as inserted (the appearance swap keeps what was worn over its look).
    pairs: Vec<(u32, u32)>,
    /// All or nothing (`request_whole`): a refused piece means none of the look is worn and the wardrobe goes back.
    strict: bool,
    /// Putting the wardrobe back after a refused all-or-nothing look: how many pieces the title refused.
    undo_refused: Option<usize>,
    /// The look as planned (before `covered` adds underwear): planned again after the unlock.
    plan_look: Vec<u32>,
    /// Hairstyle worn by the live player right before this Wear started (so changing only clothes never locks hair).
    before_hair: Option<u32>,
    /// What the player wore when this Wear started.
    before_worn: Vec<u32>,
    /// `(item, variant)` pairs the player wore right before a genuine user Wear started (baseline for `dress_gate`).
    before_worn_pairs: Vec<(u32, u32)>,
    /// This dress puts the kept look back (`put_kept_on`).
    kept: bool,
    /// Stock pieces not owned yet that go into the wardrobe before the equips (`wl::unlockable`).
    unlock: Vec<u32>,
    /// Where they go: the wardrobe's GUID and how the save files its clothes.
    spot: Option<Spot>,
}

/// The played character's wardrobe record and the slot rule its clothes show.
#[derive(Clone, Copy)]
struct Spot {
    guid: [u64; 2],
    rule: wl::SlotRule,
}

/// `ScriptAddItemByGuid` as 1.0.2.1 unpacks it (0x143EA46A0 reads from +0x08): +0x08 add tag (non-zero, not on the
/// refused list), +0x24 item, +0x28 count, +0x2C parent GUID, +0x3C slot, +0x48 optional pointer (0: none).
/// Bandaid 0.0.3 handoff iteration 5; offsets checked against our own disassembly 12-18.
#[repr(C, align(16))]
struct AddItemReq([u8; 0x60]);

fn add_item_req(item: u32, parent: [u64; 2], slot: u32) -> AddItemReq {
    let mut r = AddItemReq([0; 0x60]);
    r.0[0..8].copy_from_slice(&(ADD_ITEM_VTABLE.as_ptr() as u64).to_le_bytes());
    r.0[0x08..0x0C].copy_from_slice(&1u32.to_le_bytes());
    r.0[0x24..0x28].copy_from_slice(&item.to_le_bytes());
    r.0[0x28..0x2C].copy_from_slice(&1i32.to_le_bytes());
    r.0[0x2C..0x34].copy_from_slice(&parent[0].to_le_bytes());
    r.0[0x34..0x3C].copy_from_slice(&parent[1].to_le_bytes());
    r.0[0x3C..0x40].copy_from_slice(&slot.to_le_bytes());
    r
}

/// Whether `item` is a hair/beard metaped item (barber/appearance slot, never a clothing `WARDROBE_ITEM` entry).
fn is_hair_item(item: u32) -> bool {
    item_cat(item).is_some_and(crate::appearance_logic::is_hair)
}

/// Whether `item` belongs to the clothing wardrobe catalog (excludes hair/beard barber items so changing clothes
/// never unlocks, equips, or unequips hair inside `WARDROBE_ITEM`).
fn in_wardrobe_catalog(item: u32) -> bool {
    in_catalog(item) && !is_hair_item(item)
}

/// Whether Wear may add `item` to a save: a stock game item, not one of Villain Wear's or an add-on's (a save loaded
/// without them must not hold items the game does not know).
fn is_vanilla_safe(item: u32) -> bool {
    in_wardrobe_catalog(item) && !crate::add_items_logic::is_added(item) && !crate::add_items_logic::is_garment_item(item) && !cac_core::addon::is_protected_item(item)
}

/// An item's metaped category (+0x18 of its record), None when the table does not have it.
fn item_cat(item: u32) -> Option<u32> {
    match pl::metaped_lookup(&crate::live::ProcMem, base(), crate::add_items_logic::ITEM_TYPE, item) {
        Ok(pl::Lookup::Found(r)) => crate::mem::u32(r + 0x18),
        _ => None,
    }
}

/// The category of the slot `item` goes in, for a piece no catalog lists.
pub(crate) fn slot_category(item: u32) -> Option<&'static str> {
    item_cat(item).and_then(pl::worn_slot_category)
}

/// A part of the body itself: never taken off.
pub(crate) fn is_body_piece(item: u32) -> bool {
    wl::is_body(item) || cac_core::outfits::LUCIA_BODY.contains(&item) || crate::appearance_logic::JASON_BODY.contains(&item) || crate::body_split::is_body(item)
}

/// A piece no catalog lists that is clothing by its slot: the wardrobe takes it off when the look lacks it.
fn is_unlisted_clothing(item: u32) -> bool {
    !in_catalog(item) && !is_body_piece(item) && slot_category(item).is_some_and(crate::undress_logic::is_clothing)
}

/// Why Wear cannot act now (None: it may). Same checks as body_shape.rs `blocked`, plus a character switch, a dead
/// player and a model change in flight.
pub(crate) fn blocked(me: H) -> Option<&'static str> {
    let b = base();
    if b == 0 {
        return Some("game_not_found");
    }
    match crate::mem::u8(b + RVA_PAUSE_BYTE) {
        Some(0) | Some(1) => {}
        Some(_) => return Some("loading_or_transition"),
        None => return Some("pause_unreadable"),
    }
    for (h, why) in [(nat::GET_IS_LOADING_SCREEN_ACTIVE, "loading_screen"), (nat::IS_SCREEN_FADED_OUT, "screen_faded"), (nat::IS_SCREEN_FADING_OUT, "screen_fading"), (nat::IS_PLAYER_SWITCH_IN_PROGRESS, "character_switch"), (nat::IS_CUTSCENE_PLAYING, "cutscene")] {
        match invoke(h, &[]) {
            Some(r) if r[0] & 1 == 0 => {}
            Some(_) => return Some(why),
            None => return Some("guard_native_refused"),
        }
    }
    match invoke(nat::IS_ENTITY_DEAD, &[me.0, me.1]) {
        Some(r) if r[0] & 1 == 0 => {}
        _ => return Some("player_dead_or_unknown"),
    }
    if save_signals_busy(
        crate::mem::u32(b + pl::SIG_SAVE_STATE),
        crate::mem::u32(b + pl::SIG_BUSY2),
        crate::mem::u8(b + pl::SIG_LOAD),
    ) {
        return Some("save_in_progress");
    }
    for (h, why) in [(nat::IS_SAVE_IN_PROGRESS, "save_in_progress"), (nat::IS_AUTOSAVE_QUEUED, "autosave_queued")] {
        if invoke(h, &[]).is_some_and(|r| r[0] & 1 != 0) {
            return Some(why);
        }
    }
    if crate::model_swap::BUSY.load(Relaxed) {
        return Some("model_change");
    }
    None
}

fn guid_buf(g: [u64; 2]) -> G {
    G([g[0], g[1], 0, 0])
}

#[repr(C, align(16))]
struct G([u64; 4]);

#[repr(C, align(16))]
struct RecBuf([u8; wl::REC_SIZE]);

fn get(inv: i32, g: [u64; 2]) -> Option<Rec> {
    let gb = guid_buf(g);
    let mut r = RecBuf([0; wl::REC_SIZE]);
    let ok = invoke(nat::GET_ITEM, &[inv as u32 as u64, gb.0.as_ptr() as u64, r.0.as_mut_ptr() as u64, 0])?;
    (ok[0] as u32 != 0).then(|| Rec::parse(&r.0))
}

fn child(inv: i32, g: [u64; 2], i: u32) -> Option<Rec> {
    let gb = guid_buf(g);
    let mut r = RecBuf([0; wl::REC_SIZE]);
    let ok = invoke(nat::GET_CHILD, &[inv as u32 as u64, gb.0.as_ptr() as u64, u64::from(i), r.0.as_mut_ptr() as u64])?;
    (ok[0] as u32 != 0).then(|| Rec::parse(&r.0))
}

const ANY_SLOT: u32 = 0xA121_2100;

fn guid_under(inv: i32, parent: [u64; 2], item: u32, slot: u32) -> Option<[u64; 2]> {
    let pb = guid_buf(parent);
    let mut g = G([0; 4]);
    let ok = invoke(nat::GUID_FROM_ITEM, &[inv as u32 as u64, pb.0.as_ptr() as u64, u64::from(item), u64::from(slot), g.0.as_mut_ptr() as u64])?;
    (ok[0] as u32 != 0 && (g.0[0] != 0 || g.0[1] != 0)).then_some([g.0[0], g.0[1]])
}

fn read_wardrobe_children(inv: i32, w: Rec) -> (Vec<Owned>, Spot) {
    let mut items = Vec::with_capacity(w.kids.min(MAX_WARDROBE_KIDS) as usize);
    let mut slots = Vec::with_capacity(24);
    for n in 0..w.kids.min(MAX_WARDROBE_KIDS) {
        if let Some(e) = child(inv, w.guid, n) {
            items.push(Owned { item: e.item, worn: e.worn, guid: e.guid });
            if slots.len() < 24 && !wl::is_body(e.item) {
                slots.push((e.item, e.slot));
            }
        }
    }
    let samples: Vec<(u32, Option<u32>)> = slots.iter().map(|&(item, slot)| (slot, item_cat(item))).collect();
    (items, Spot { guid: w.guid, rule: wl::infer_slot(&samples) })
}

/// [`load_wardrobe`], and where the picked wardrobe files new clothes (its GUID; the slot rule its non-body clothes show).
/// Fast path (ExtendedShops 1.1.2-gpl `game_calls.cpp:190-270`): jump directly to the character's wardrobe via
/// `GUID_FROM_ITEM(BODY_MALE/FEMALE)` -> `parent`, avoiding walking the root and the other lead's wardrobe.
fn load_wardrobe_spot(inv: i32, male: bool) -> Result<(Vec<Owned>, Spot), &'static str> {
    let body_item = if male { wl::BODY_MALE } else { wl::BODY_FEMALE };
    if let Some(body_guid) = guid_under(inv, [0, 0], body_item, ANY_SLOT) {
        if let Some(body_rec) = get(inv, body_guid).filter(|r| r.has_parent()) {
            if let Some(w) = get(inv, body_rec.parent).filter(|w| w.item == wl::WARDROBE_ITEM) {
                return Ok(read_wardrobe_children(inv, w));
            }
        }
    }
    let zero = G([0; 4]);
    let mut g = G([0; 4]);
    let ok = invoke(nat::GUID_FROM_ITEM, &[inv as u32 as u64, zero.0.as_ptr() as u64, u64::from(wl::WARDROBE_ITEM), u64::from(wl::WARDROBE_SLOT), g.0.as_mut_ptr() as u64]).ok_or("GUID_FROM_ITEM refused by VISE")?;
    if ok[0] as u32 == 0 {
        return Err("no wardrobe in this character's inventory");
    }
    let mut at = [g.0[0], g.0[1]];
    for _ in 0..MAX_UP {
        match get(inv, at) {
            Some(r) if r.has_parent() => at = r.parent,
            _ => break,
        }
    }
    let root = get(inv, at).ok_or("inventory root unreadable")?;
    let mut found = Vec::new();
    let mut spots: Vec<([u64; 2], Vec<(u32, u32)>)> = Vec::new();
    for i in 0..root.kids.min(MAX_ROOT_KIDS) {
        let Some(c) = child(inv, at, i).filter(|c| c.item == wl::CHARACTER_ITEM) else { continue };
        for j in 0..c.kids.min(MAX_CHAR_KIDS) {
            let Some(w) = child(inv, c.guid, j).filter(|w| w.item == wl::WARDROBE_ITEM) else { continue };
            let mut items = Vec::new();
            let mut slots = Vec::new();
            for n in 0..w.kids.min(MAX_WARDROBE_KIDS) {
                if let Some(e) = child(inv, w.guid, n) {
                    items.push(Owned { item: e.item, worn: e.worn, guid: e.guid });
                    if slots.len() < 24 && !wl::is_body(e.item) {
                        slots.push((e.item, e.slot));
                    }
                }
            }
            found.push(Wardrobe::from_items(items));
            spots.push((w.guid, slots));
        }
    }
    let i = wl::pick_wardrobe(&found, male).ok_or("no character wardrobe found")?;
    if found[i].male != Some(male) {
        emit("player_wear_wardrobe_guess", &[("wardrobes", found.len().to_string()), ("male", male.to_string())]);
    }
    let (guid, slots) = std::mem::take(&mut spots[i]);
    let samples: Vec<(u32, Option<u32>)> = slots.iter().map(|&(item, slot)| (slot, item_cat(item))).collect();
    Ok((std::mem::take(&mut found[i].items), Spot { guid, rule: wl::infer_slot(&samples) }))
}

/// The base look and where it came from.
fn base_look(restore: bool) -> Option<(Vec<u32>, &'static str)> {
    if let Some(l) = UNDRESS.lock().ok().and_then(|mut u| u.take()) {
        return Some((l, "undress"));
    }
    if LIVE_EYE_START.load(Acquire) {
        if let Some((look, _)) = KEPT_DRESS.lock().ok().and_then(|d| d.clone()) {
            return Some((look, "live_worn"));
        }
        let hair = LIVE_HAIR_SWAP.lock().ok().and_then(|mut h| h.take());
        return live_worn_items().map(|w| {
            let base = match hair {
                Some((hair_item, hair_var)) => {
                    // Put the hairstyle variant into LIVE_HAIR_SWAP so `start()` includes it in `base_vars`.
                    if let Ok(mut slot) = LIVE_HAIR_SWAP.lock() {
                        *slot = Some((hair_item, hair_var));
                    }
                    wl::replace_hairstyle(&w, hair_item, is_hairstyle_item)
                }
                None => w,
            };
            (base, "live_worn")
        });
    }
    if restore {
        let key = KEY.load(Relaxed);
        if let Some(s) = START.lock().ok().and_then(|s| s.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone())).filter(|s| !s.is_empty()) {
            return Some((s, "start_outfit"));
        }
    }
    if let Some(b) = BASE.lock().ok().and_then(|b| b.clone()).filter(|b| !b.is_empty()) {
        // the base must be the edited character's: accept either the lead copy or the Mandy parlor copy
        let bf = BASE_FOR.load(Relaxed);
        if bf != 0 && bf != crate::preview_copy::COPY_PED.load(Acquire) && bf != crate::preview_copy::PARLOR_PED.load(Acquire) {
            return None;
        }
        return Some((b, "takeover_base"));
    }
    let copy = crate::preview_copy::COPY_PED.load(Acquire);
    if copy == 0 {
        return None;
    }
    let r = pl::read_ped(&crate::live::ProcMem, base(), copy);
    let worn = r.meta.and_then(|m| pl::read_worn(&crate::live::ProcMem, m).ok()).map(|(w, _)| pl::items_of(&w))?;
    (!worn.is_empty()).then_some((worn, "copy_worn"))
}

/// The preview copy's worn list with each piece's slot (item, slot), for naming uncatalogued pieces; empty without a copy.
pub fn copy_worn_slots() -> Vec<(u32, u32)> {
    let copy = crate::preview_copy::COPY_PED.load(Acquire);
    if copy == 0 {
        return Vec::new();
    }
    let r = pl::read_ped(&crate::live::ProcMem, base(), copy);
    r.meta.and_then(|m| pl::read_worn(&crate::live::ProcMem, m).ok()).map(|(w, _)| w.iter().map(|w| (w.item, w.cat)).collect()).unwrap_or_default()
}

/// What `who` wears now, each piece with its slot.
fn worn_with_slots(who: H, whom: Who) -> Vec<(u32, u32)> {
    if whom == Who::Player {
        let meta = pl::read_player(&crate::live::ProcMem, base()).meta;
        return meta.and_then(|m| pl::read_worn(&crate::live::ProcMem, m).ok()).map(|(w, _)| w.iter().map(|w| (w.item, w.cat)).collect()).unwrap_or_default();
    }
    let mut pairs = capture(who).unwrap_or_default();
    pairs.extend(capture_appearance(who).unwrap_or_default());
    pairs.iter().filter_map(|p| Some((p.0, item_cat(p.0)?))).collect()
}

/// Background live-player dresses (`LIVE_EYE_START`: eye/hair/kept at load) and `undress` always
/// read the live player's own worn list, so they must never route to `Who::Partner` or bail on an
/// NPC target even if the menu just closed while the previous Partner/NPC copy is still tearing down.
fn dress_partner_target(from_live: bool, is_undress: bool, target: Option<crate::target::Kind>) -> bool {
    !from_live && !is_undress && target == Some(crate::target::Kind::Partner)
}

fn start(now: u64, restore: bool, full_reset: bool, strict: bool) -> Option<Job> {
    let Some(me) = player() else {
        emit("player_wear_refused", &[("why", "no_player".into())]);
        tell("Wear: no player character right now. Nothing changed.", false);
        return None;
    };
    if let Some(why) = blocked(me) {
        emit("player_wear_blocked", &[("why", why.into()), ("at", "start".into())]);
        tell(&format!("Wear: not now ({}). Nothing changed.", why.replace('_', " ")), false);
        return None;
    }
    let from_live = LIVE_EYE_START.load(Acquire);
    let is_undress = UNDRESS.lock().ok().is_some_and(|u| u.is_some());
    // the menu's target (target.rs): a person is dressed directly already; the other lead is dressed here
    let target = crate::target::status().kind;
    if !from_live && !is_undress && target.is_some_and(|k| k.is_npc()) {
        RESTORE.store(false, Relaxed);
        emit("target_wear_npc", &[("pieces", BASE.lock().ok().and_then(|b| b.as_ref().map(|b| b.len())).unwrap_or(0).to_string())]);
        tell("This person wears the look now and keeps it when the menu closes (people have no wardrobe to save it in).", true);
        return None;
    }
    let mut partner_lead = None;
    let (who, whom, name) = if dress_partner_target(from_live, is_undress, target) {
        match crate::target::resolve_partner(me) {
            Ok(p) => {
                partner_lead = Some(usize::from(p.male));
                (p.ped, Who::Partner, crate::target_logic::lead_name(p.male))
            }
            Err(why) => {
                emit("player_wear_refused", &[("why", "partner".into()), ("detail", pl::clean(why))]);
                tell(&format!("Wear: the other lead cannot be dressed now ({why}). Nothing changed."), false);
                return None;
            }
        }
    } else {
        (me, Who::Player, "")
    };
    let Some((mut look, source)) = base_look(restore) else {
        emit("player_wear_refused", &[("why", "no_base_look".into())]);
        tell("Wear: the look is not ready yet. Nothing changed.", false);
        return None;
    };
    // owner 12-13: the previous character's own pieces (stock tattoos, skin) do not carry over to the new character
    if whom == Who::Player && source != "start_outfit" && source != "live_worn" && source != "undress" {
        let copy_slots = copy_worn_slots();
        let off = crate::appearance::shed_now(&copy_slots);
        if !off.is_empty() {
            look.retain(|i| !off.contains(i));
            emit("player_wear_shed", &[("items", pl::item_list(&off[..off.len().min(16)])), ("n", off.len().to_string())]);
        }
        // Modmee 0.31.20 story_body.inc: preserve live fitness-slot piece (0x1e047664) across outfit rebuilds
        if let Some(shape) = crate::fitness::preserve_fitness_slot(&copy_slots, &mut look) {
            emit("player_wear_fitness_kept", &[("item", format!("{shape:08x}"))]);
        }
    }
    if strict {
        let body = |s: u32| pl::MODEL_ANATOMY_SLOTS.contains(&s) || pl::EYE_SLOTS.contains(&s);
        let whole = wl::on_worn_body(&look, &worn_with_slots(who, whom), body, item_cat);
        emit("player_wear_on_worn_body", &[("added", list(&whole[look.len()..]))]);
        look = whole;
    }
    // owner 12-13: a lead in a Protagonist Swap character's look, and the look worn is exactly one of that character's
    // own outfits: Protagonist Swap puts it on whole (its Outfit row)
    // (only the lead whose character the Outfits table holds: never the other lead's Protagonist Swap settings)
    // (the menu-less eye dress puts back what is worn: no pick, no Protagonist Swap change)
    let swap = crate::outfits_logic::swap().filter(|s| source != "live_worn" && source != "undress" && partner_lead.is_none_or(|l| l == s.lead));
    let picked = pl::unpack_pick(pl::TAKEOVER_PICK.load(Relaxed)).map(|(_, i)| i);
    if let Some((s, index)) = crate::outfits_logic::swap_pick(&crate::outfits_logic::snapshot().1, swap, &look, picked) {
        RESTORE.store(false, Relaxed);
        let same = crate::pswap::settings::look(s.lead) == usize::from(index);
        crate::pswap::settings::set_look(s.lead, usize::from(index));
        forget_swapped_hair(s.lead);
        if same {
            crate::pswap::wears::redress(s.lead); // its number unchanged: Protagonist Swap would not dress it again
        }
        settle_whole(strict, Whole::On);
        emit("player_wear_swap_look", &[("lead", s.lead.to_string()), ("character", s.name.into()), ("look", index.to_string()), ("source", source.into())]);
        tell(&format!("{} outfit {index} is on (Protagonist Swap).", s.name), true);
        return None;
    }
    // any other look over a Protagonist Swap character is a custom combination: with the game's wardrobe off,
    // Protagonist Swap would put the character's outfit back over it at the next dressing, so the wardrobe goes on
    // (Lucia: AUTO, her own body stays out; Jason: ON; the menu's ON in Protagonist Swap)
    // (a Restore puts back how the session started: it changes no Protagonist Swap setting)
    if let Some(s) = swap.filter(|_| source != "start_outfit") {
        use crate::pswap::settings::{self as ps, Wardrobe as W};
        if ps::wardrobe(s.lead) == W::Off {
            ps::set_wardrobe(s.lead, if s.lead == 0 { W::Auto } else { W::On });
            emit("player_wear_swap_custom", &[("lead", s.lead.to_string()), ("character", s.name.into())]);
            tell(&format!("Now a custom outfit over {}: the game's wardrobe is on again, so it stays on.", s.name), true);
        }
    }
    let pick = pl::unpack_pick(pl::TAKEOVER_PICK.load(Relaxed));
    emit(
        "player_wear_base",
        &[("source", source.into()), ("pieces", look.len().to_string()), ("pick_in_look", pick.is_some_and(|(_, i)| look.contains(&i)).to_string()), ("catalog", CATALOG.get().map_or(0, |c| c.len()).to_string())],
    );
    if CATALOG.get().is_none_or(|c| c.is_empty()) {
        emit("player_wear_refused", &[("why", "no_catalog".into())]);
        tell("Wear: the catalog is not loaded. Nothing changed.", false);
        return None;
    }
    let ch = invoke(nat::GET_PERSCHAR_INDEX_FROM_PED_INDEX, &[who.0, who.1])
        .filter(|r| (r[0] | r[1]) != 0)
        .and_then(|pc| invoke(nat::PERSCHAR_CHARACTER_HASH, &[pc[0], pc[1]]))
        .map_or(0, |r| r[0] as u32);
    // the other lead: by its model (checked in resolve_partner), never the played character's hash
    // owner 12-13: with Lucia playing Mandy (Protagonist Swap) the game answers hash 0; that read as male, Jason's
    // wardrobe was used and a hairstyle went on live only (dropped at the next dress): unknown hash = the edited body
    let male = if whom == Who::Partner {
        name == "Jason"
    } else if ch == 0 {
        // the ped's own model first: just after a switch between the leads the menu's body is still the other one's, and
        // Lucia's Wear went into Jason's wardrobe (Hakuna 12-22)
        let model = pl::read_player(&crate::live::ProcMem, base()).model_key;
        let played = crate::model_swap::playing_other().then(crate::model_swap::original_lead).flatten().map(|g| g == cac_core::Gender::Male);
        lead_of_ped(model, played).unwrap_or(pl::edited_body() == Some(cac_core::Gender::Male))
    } else {
        wl::male_of_character(ch)
    };
    if let Some(o) = invoke(nat::GET_STORY_OUTFIT, &[u64::from(if male { wl::CHAR_JASON } else { wl::CHAR_LUCIA })]).map(|r| r[0] as u32).filter(|o| *o != 0) {
        // read only: a mission outfit may win over the wardrobe the next time the game dresses the character (Kerosene)
        emit("player_wear_story_outfit", &[("outfit", pl::hex32(o))]);
    }
    let inv = crate::target::call(nat::GET_INVENTORY_ID, &[who.0, who.1]).map_or(-1, |r| r[0] as u32 as i32);
    if whom == Who::Partner {
        // CQ D7: stop if the other lead's inventory is the played character's (a fallback hit) or missing
        let mine = crate::target::call(nat::GET_INVENTORY_ID, &[me.0, me.1]).map_or(-1, |r| r[0] as u32 as i32);
        emit("player_wear_partner_inventory", &[("inv", inv.to_string()), ("player_inv", mine.to_string()), ("lead", name.into())]);
        if inv >= 0 && crate::target_logic::partner_inventory_ok(inv, mine).is_err() {
            emit("player_wear_refused", &[("why", "partner_inventory_is_players".into())]);
            tell(&format!("Wear: {name}'s wardrobe could not be told apart from yours. Nothing changed."), false);
            return None;
        }
    }
    if whom == Who::Player {
        match source {
            "start_outfit" => crate::undress::clear(),
            "undress" | "live_worn" => {}
            _ => crate::undress::on_wear(&look),
        }
    }
    let wardrobe = if inv == -1 { Err("this ped has no inventory (model change?)") } else { load_wardrobe_spot(inv, male) };
    let mut base_vars = if source == "start_outfit" { Vec::new() } else { BASE_VARS.lock().map(|v| v.clone()).unwrap_or_default() };
    if source == "live_worn" {
        if let Some((_, vars)) = KEPT_DRESS.lock().ok().and_then(|d| d.clone()) {
            base_vars.splice(0..0, vars);
        }
        if let Some((hair_item, hair_var)) = LIVE_HAIR_SWAP.lock().ok().and_then(|mut h| h.take()) {
            base_vars.insert(0, (hair_item, hair_var));
        } else if let Some(pick) = saved_hairstyle_for(crate::coll_dress::PLAYER_MODEL.load(Relaxed)) {
            base_vars.insert(0, pick);
        }
        // the hair follows the headwear of this look, not that of the last look worn from the menu
        base_vars = pl::look_style_vars_for(&look, None, &base_vars, &mut |i| crate::catalog_category(i), &crate::headwear_hair_var);
    }
    let before_worn = if whom == Who::Player { live_worn_items().unwrap_or_default() } else { Vec::new() };
    let before_worn_pairs = if whom == Who::Player && !restore && !full_reset && source != "live_worn" && source != "undress" {
        let mut pairs = capture(me).unwrap_or_default();
        if let Ok(app) = capture_appearance(me) {
            for (item, var) in app {
                if var != 0 && !pairs.iter().any(|(i, _)| *i == item) {
                    pairs.push((item, var));
                }
            }
        }
        for &item in &before_worn {
            if !pairs.iter().any(|(i, _)| *i == item) {
                pairs.push((item, 0));
            }
        }
        pairs
    } else {
        before_worn.iter().map(|&i| (i, 0)).collect()
    };
    let before_hair = if whom == Who::Player && !restore && source != "live_worn" && source != "undress" {
        live_worn_items().and_then(|w| w.into_iter().find(|&i| is_hairstyle_item(i)))
    } else {
        None
    };
    // never worn nude (owner 12-16): underwear for an uncovered chest or hips, as on the preview copy. Only on the live
    // look: the wardrobe plan and the worn base keep the look as chosen.
    let shown = if source == "undress" { look.clone() } else { crate::coll_dress::covered(&look) };
    let live_model = pl::read_player(&crate::live::ProcMem, base())
        .model_key
        .unwrap_or_else(|| crate::coll_dress::PLAYER_MODEL.load(Relaxed));
    WEAR_LEAD.store(usize::from(male), Relaxed);
    let mut job = Job { me, model: live_model, who, whom, name, look: shown, inv, male, before: Vec::new(), plan: None, calls: Vec::new(), call_failed: Vec::new(), live_only: Vec::new(), restore: source == "start_outfit", full_reset, undress: source == "undress", from_live: source == "live_worn", base_vars, eye_wait_since: None, step: Step::Live, pairs: Vec::new(), strict, undo_refused: None, plan_look: look.clone(), before_hair, before_worn, before_worn_pairs, kept: source == "live_worn" && KEPT_DRESS.lock().is_ok_and(|d| d.is_some()), unlock: Vec::new(), spot: None };
    match wardrobe {
        Ok((items, spot)) => match wl::plan_with(&items, &look, &in_wardrobe_catalog, &is_unlisted_clothing, source == "undress") {
            Ok(p) => {
                emit(
                    "player_wear_plan",
                    &[("inv", inv.to_string()), ("char", pl::hex32(ch)), ("owned", items.len().to_string()), ("off", p.off.len().to_string()), ("on", p.on.len().to_string()), ("already", p.already.len().to_string()), ("not_owned", p.not_owned.len().to_string()), ("not_catalog", p.not_catalog.len().to_string()), ("kept_on", p.kept_on.len().to_string())],
                );
                job.calls = p.off.iter().map(|&i| (i, false)).chain(p.on.iter().map(|&i| (i, true))).collect();
                job.live_only = p.not_owned.clone();
                if whom == Who::Player {
                    pl::note_dressed(&look, &p.off.iter().map(|&i| items[i].item).collect::<Vec<_>>());
                }
                // not-owned stock pieces go into the wardrobe first (Bandaid 0.0.3 handoff), so the game's Saved
                // Outfits and the car trunk can keep the look; not on a Reset, nor for an all-or-nothing look
                job.unlock = if source == "start_outfit" || source == "undress" || strict { Vec::new() } else { wl::unlockable(&p.not_owned, is_vanilla_safe) };
                job.spot = Some(spot);
                job.before = items;
                job.plan = Some(p);
                job.step = if job.unlock.is_empty() { Step::Equip { next: 0 } } else { Step::Unlock { next: 0, settled: false } };
            }
            Err(wl::Refuse::EmptyLook) => {
                emit("player_wear_refused", &[("why", "empty_look".into())]);
                tell("Wear: this look has no wardrobe pieces. Nothing changed.", false);
                return None;
            }
        },
        Err(why) => {
            // (b) only: the whole look goes on the live ped, not persistent
            emit("player_wear_inventory_unavailable", &[("inv", inv.to_string()), ("why", pl::clean(why)), ("char", pl::hex32(ch))]);
            if source != "undress" && look.iter().all(|i| wl::is_body(*i) || !in_catalog(*i)) {
                emit("player_wear_refused", &[("why", "empty_look".into())]);
                tell("Wear: this look has no wardrobe pieces. Nothing changed.", false);
                return None;
            }
            job.live_only = look.iter().copied().filter(|i| in_catalog(*i) && !wl::is_body(*i)).collect();
        }
    }
    emit("player_wear_started", &[("at_ms", now.to_string()), ("calls", job.calls.len().to_string()), ("male", job.male.to_string()), ("who", if whom == Who::Partner { name.to_string() } else { "player".into() })]);
    Some(job)
}

/// Script thread (VISE tick), every tick.
pub fn tick() {
    prime_hook_caches();
    save_look_tick();
    live_eye_tick();
    if !crate::data_files::external_swap() {
        live_hair_tick();
        kept_look_tick();
    }
    let now = crate::preview_copy::now_ms();
    let Ok(mut slot) = JOB.try_lock() else { return };
    if REQUEST.swap(false, AcqRel) {
        let restore = RESTORE.swap(false, AcqRel);
        let full_reset = FULL_RESET.swap(false, AcqRel);
        let strict = STRICT.swap(false, AcqRel);
        if !wl::same_character(ASKED_FOR.load(Relaxed), crate::coll_dress::PLAYER_MODEL.load(Relaxed)) {
            emit("player_wear_cancelled", &[("why", "character_changed".into())]);
            UNDRESS.lock().unwrap_or_else(|e| e.into_inner()).take();
            LIVE_HAIR_SWAP.lock().unwrap_or_else(|e| e.into_inner()).take();
            KEPT_DRESS.lock().unwrap_or_else(|e| e.into_inner()).take();
            if !LIVE_EYE_START.swap(false, AcqRel) {
                tell("Wear: you changed character first. Nothing changed.", false);
            }
            settle_whole(strict, Whole::Dropped);
        } else if slot.is_some() {
            emit("player_wear_busy", &[]);
            LIVE_EYE_START.store(false, Release);
            LIVE_HAIR_SWAP.lock().unwrap_or_else(|e| e.into_inner()).take();
            KEPT_DRESS.lock().unwrap_or_else(|e| e.into_inner()).take();
            tell("Wear: still wearing the last look.", false);
            settle_whole(strict, Whole::Dropped);
        } else {
            *slot = start(now, restore, full_reset, strict);
            if slot.is_none() {
                settle_whole(strict, Whole::Dropped);
            }
            if let Ok(mut u) = UNDRESS.lock() {
                *u = None; // a refused start leaves nothing for the next Wear
            }
            LIVE_EYE_START.store(false, Release);
            LIVE_HAIR_SWAP.lock().unwrap_or_else(|e| e.into_inner()).take();
            KEPT_DRESS.lock().unwrap_or_else(|e| e.into_inner()).take();
        }
    }
    let Some(job) = slot.as_mut() else { return };
    // the other lead's ped is asked again every tick (Kerosene metaped.cpp: a ped streamed out under a pending request
    // crashed the game): gone or another ped now, the job stops; what the wardrobe took is kept by the game
    let partner_gone = job.whom == Who::Partner && (!crate::preview_copy::exists(job.who) || crate::target::call(crate::target::nat::GET_PARTNER_PED, &[]).map(|r| (r[0], r[1])) != Some(job.who));
    if partner_gone {
        if let Some(c) = live_coll(job) {
            release(c);
        }
        emit("player_wear_aborted", &[("why", "partner_gone".into()), ("calls_done", calls_done(job).to_string())]);
        tell(&format!("Wear stopped: {} left the world. Their wardrobe keeps what was saved so far.", job.name), false);
        settle_whole(job.strict, Whole::Dropped);
        *slot = None;
        return;
    }
    if player().is_some_and(|p| p != job.me) || !wl::same_character(job.model, crate::coll_dress::PLAYER_MODEL.load(Relaxed)) {
        if let Some(c) = live_coll(job) {
            release(c);
        }
        emit("player_wear_aborted", &[("why", "character_changed".into()), ("calls_done", calls_done(job).to_string())]);
        if !job.from_live {
            tell("Wear stopped: you changed character.", false);
        }
        settle_whole(job.strict, Whole::Dropped);
        *slot = None;
        return;
    }
    if let Some(why) = blocked(job.me) {
        // a guard came up midway: stop, say what is done (the equips so far are kept by the game)
        if let Some(c) = live_coll(job) {
            release(c);
        }
        emit("player_wear_aborted", &[("why", why.into()), ("calls_done", calls_done(job).to_string())]);
        tell("Wear stopped: the game is busy (loading or a cutscene). Try again.", false);
        settle_whole(job.strict, Whole::Dropped);
        *slot = None;
        return;
    }
    if let Some(done) = step(job, now) {
        if !done {
            emit("player_wear_failed", &[]);
        }
        *slot = None;
    }
}

fn calls_done(j: &Job) -> usize {
    match j.step {
        Step::Equip { next } => next,
        _ => j.calls.len(),
    }
}

fn live_coll(j: &Job) -> Option<u32> {
    match j.step {
        Step::LiveWait { coll, .. } => Some(coll),
        _ => None,
    }
}

/// One step; Some(ok) when the job is over.
fn step(j: &mut Job, now: u64) -> Option<bool> {
    match j.step {
        Step::Unlock { next, settled } => {
            let Some(spot) = j.spot else {
                j.step = Step::Equip { next: 0 };
                return None;
            };
            if next < j.unlock.len() {
                let end = (next + UNLOCK_PER_TICK).min(j.unlock.len());
                for &item in &j.unlock[next..end] {
                    let slot = wl::slot_for(spot.rule, item_cat(item));
                    let req = add_item_req(item, spot.guid, slot);
                    let handle = G([req.0.as_ptr() as u64, 0, 0, 0]);
                    let r = invoke(nat::ADD_ITEM_BY_GUID, &[j.inv as u32 as u64, handle.0.as_ptr() as u64]);
                    emit("player_wear_unlock", &[("item", pl::hex32(item)), ("slot", pl::hex32(slot)), ("ret", r.map_or("vise_refused".into(), |r| (r[0] as u32 as i32).to_string()))]);
                }
                j.step = Step::Unlock { next: end, settled: false };
                return None;
            }
            if !settled {
                // one tick for the game to make the records
                j.step = Step::Unlock { next, settled: true };
                return None;
            }
            // Look up only the newly unlocked items via O(1) GUID_FROM_ITEM under `spot.guid` instead of re-dumping
            // up to 8,192 wardrobe children.
            let mut added = 0usize;
            for &item in &j.unlock {
                if j.before.iter().any(|o| o.item == item) {
                    added += 1;
                    continue;
                }
                if let Some(g) = guid_under(j.inv, spot.guid, item, ANY_SLOT) {
                    if let Some(e) = get(j.inv, g) {
                        j.before.push(Owned { item: e.item, worn: e.worn, guid: e.guid });
                        added += 1;
                    }
                }
            }
            match wl::plan_with(&j.before, &j.plan_look, &in_wardrobe_catalog, &is_unlisted_clothing, false) {
                Ok(p) => {
                    emit("player_wear_unlocked", &[("asked", j.unlock.len().to_string()), ("added", added.to_string()), ("not_owned", p.not_owned.len().to_string())]);
                    j.calls = p.off.iter().map(|&i| (i, false)).chain(p.on.iter().map(|&i| (i, true))).collect();
                    j.live_only = p.not_owned.clone();
                    j.plan = Some(p);
                }
                Err(_) => emit("player_wear_unlocked", &[("replan", "empty_look".into())]),
            }
            j.step = Step::Equip { next: 0 };
            None
        }
        Step::Equip { next } => {
            let end = (next + EQUIP_PER_TICK).min(j.calls.len());
            for &(i, on) in &j.calls[next..end] {
                let o = j.before[i];
                let g = guid_buf(o.guid);
                let r = invoke(nat::EQUIP, &[j.inv as u32 as u64, g.0.as_ptr() as u64, on as u64, EQUIP_REASON]);
                let ret = r.map(|r| r[0] as u32 as i32);
                emit("player_wear_equip", &[("item", pl::hex32(o.item)), ("on", on.to_string()), ("ret", ret.map_or("vise_refused".into(), |v| v.to_string()))]);
                if ret.is_none_or(|v| v == 0) {
                    j.call_failed.push(o.item);
                }
            }
            if end < j.calls.len() {
                j.step = Step::Equip { next: end };
                return None;
            }
            if let Some(n) = j.undo_refused {
                emit("player_wear_done", &[("undone", j.calls.len().to_string()), ("call_failed", j.call_failed.len().to_string()), ("live", "false".into())]);
                tell(&format!("Not worn: the title refused {n} of its pieces. What you wear stays."), false);
                return Some(false);
            }
            // Verify only the touched GUIDs via O(1) `GET_ITEM` instead of re-dumping up to 8,192 wardrobe children.
            if let Some(p) = j.plan.as_ref() {
                let mut after = Vec::with_capacity(p.off.len() + p.on.len());
                let mut unreadable = false;
                for &idx in p.off.iter().chain(p.on.iter()) {
                    let o = j.before[idx];
                    match get(j.inv, o.guid) {
                        Some(e) => after.push(Owned { item: e.item, worn: e.worn, guid: e.guid }),
                        None => {
                            unreadable = true;
                            break;
                        }
                    }
                }
                if !unreadable {
                    let (stayed, not_on) = wl::refused(&j.before, p, &after);
                    emit(
                        "player_wear_verify",
                        &[("stayed_on", stayed.len().to_string()), ("not_on", not_on.len().to_string()), ("stayed_items", list(&stayed)), ("not_on_items", list(&not_on)), ("call_failed", j.call_failed.len().to_string())],
                    );
                    j.live_only.extend(not_on);
                } else {
                    emit("player_wear_verify", &[("unreadable", "get_item_failed".into())]);
                    let on: Vec<u32> = p.on.iter().map(|&i| j.before[i].item).collect();
                    j.live_only.extend(on);
                }
            }
            j.step = Step::Live;
            None
        }
        Step::Live => live_begin(j, now),
        Step::LiveVerify { since } => {
            // The bool of the apply call only says the title took the request. Read what the ped wears now.
            let worn = live_worn_items();
            let (on, off) = wl::confirm_worn(&j.pairs, worn.as_deref());
            let waited = now.saturating_sub(since);
            if !off.is_empty() && waited < LIVE_SETTLE_MS {
                return None;
            }
            emit("player_wear_live_verify", &[("requested", j.pairs.len().to_string()), ("on", on.len().to_string()), ("not_on", off.len().to_string()), ("not_on_items", list(&off)), ("readable", worn.is_some().to_string()), ("after_ms", waited.to_string())]);
            j.live_only.extend(off.clone());
            let live = !on.is_empty();
            // the body itself stays in the look even when it is not on yet: `story_body` puts it on once it is there
            let body: Vec<(u32, u32)> = j.pairs.iter().copied().filter(|p| live && off.contains(&p.0) && crate::story_body_logic::is_anatomy(plain_item(p.0))).collect();
            j.pairs = on;
            j.pairs.extend(body);
            if j.restore && off.is_empty() && live {
                original_refresh_verified();
            }
            Some(finish(j, live))
        }
        Step::LiveWait { coll, key, since } => match invoke(nat::HAS_OUTFIT_REQUEST_LOADED, &[key.0, key.1]) {
            None => {
                release(coll);
                emit("player_wear_live_failed", &[("why", "HAS_OUTFIT_REQUEST_LOADED refused by VISE".into())]);
                Some(finish(j, false))
            }
            Some(r) if r[0] as u32 != 0 => {
                let applied = invoke(nat::APPLY_INVENTORY_ITEM_TO_PED, &[j.who.0, j.who.1, key.0, key.1, 0]);
                release(coll);
                let ok = applied.is_some_and(|r| r[0] as u32 != 0);
                emit(if ok { "player_wear_live_applied" } else { "player_wear_live_failed" }, &[("how", "request".into()), ("load_ms", now.saturating_sub(since).to_string()), ("ret", applied.map_or("vise_refused".into(), |r| (r[0] as u32).to_string()))]);
                live_done(j, ok, now)
            }
            Some(_) if now.saturating_sub(since) > LIVE_LOAD_MS => {
                release(coll);
                emit("player_wear_live_failed", &[("why", "the look did not load in 15 s".into())]);
                Some(finish(j, false))
            }
            Some(_) => None,
        },
    }
}

fn list(v: &[u32]) -> String {
    if v.is_empty() { "-".into() } else { pl::item_list(&v[..v.len().min(12)]) }
}

/// The live look on the player: one collection with the look (the player's own variants), requested and applied as
/// coll_dress does for the copy; without the request routine the force apply (Modmee apply_mode 0).
fn live_begin(j: &mut Job, now: u64) -> Option<bool> {
    // If a previous tick already queued the eye child and it is still building in `add_items::tick()`, wait here
    // BEFORE running `capture(j.who)` so we don't allocate/lock/release an outfit collection every single frame.
    if let Some(since) = j.eye_wait_since {
        if now.saturating_sub(since) < 2_000 && crate::add_items::eye_wants_pending() {
            return None;
        }
    }
    let mut look = wl::live_look(&j.look);
    let mut player_pairs = match capture(j.who) {
        Ok(p) => p,
        Err(e) => {
            emit("player_wear_live_failed", &[("why", pl::clean(&e))]);
            return Some(finish(j, false));
        }
    };
    // Merge appearance-collection pairs (head, skin, hair, beard) as fallback so hair/beard items always keep
    // their exact live ped variant instead of falling back to DEFAULT_PACK when absent from the outfit collection.
    if let Ok(app_pairs) = capture_appearance(j.who) {
        for (item, var) in app_pairs {
            if var != 0 && !player_pairs.iter().any(|(i, _)| *i == item) {
                player_pairs.push((item, var));
            }
        }
    }
    if player_pairs.is_empty() {
        // without the player's variants every piece would take its default colour: the live look is skipped
        emit("player_wear_live_skipped", &[("why", "player variants unreadable".into())]);
        return Some(finish(j, false));
    }
    // a torso without legs (or the other way round) never goes on: what is worn may have lost it before this Wear
    let worn_now: Vec<u32> = player_pairs.iter().map(|p| p.0).collect();
    if let Some(half) = crate::story_body::other_half(&look, &item_cat, &[&worn_now, &j.before_worn]) {
        look.push(half);
        emit("player_wear_body_half", &[("added", pl::hex32(half))]);
    }
    // a kept outfit's own variants first (snapshotted at `start()`; none when the restore puts the start outfit back)
    let (mut pairs, known) = pl::with_vars_over(&look[..look.len().min(pl::COLL_MAX_ITEMS)], &j.base_vars, &player_pairs);
    pl::fix_fur_default_vars(&mut pairs, &crate::no_default_var);
    let body = Some(if j.male { cac_core::Gender::Male } else { cac_core::Gender::Female });
    crate::add_items::twin_pairs(&mut pairs, body, "wear");
    dedup_pairs(&mut pairs);
    // If an eye colour is active and `twin_pairs` just queued its eye child in `EYE_WANTS`, wait up to 2 s for
    // `add_items::tick()` (500 ms cadence) to create the child before building the live outfit collection.
    if crate::add_items::eye_wants_pending() {
        let since = *j.eye_wait_since.get_or_insert(now);
        if now.saturating_sub(since) < 2_000 {
            return None;
        }
    }
    let c = match coll_new() {
        Err(e) => {
            emit("player_wear_live_failed", &[("why", pl::clean(&e))]);
            return Some(finish(j, false));
        }
        Ok(None) => {
            emit("player_wear_live_failed", &[("why", "no free outfit collection".into())]);
            return Some(finish(j, false));
        }
        Ok(Some(c)) => c,
    };
    let mut refused = Vec::new();
    for (item, var) in &mut pairs {
        match invoke(nat::INSERT_OUTFIT_COLLECTION_ITEM, &[u64::from(c), pl::coll_pair(*item, *var)]) {
            None => {
                release(c);
                emit("player_wear_live_failed", &[("why", "INSERT_OUTFIT_COLLECTION_ITEM refused by VISE".into())]);
                return Some(finish(j, false));
            }
            Some(r) if r[0] as u32 != 0 => {}
            Some(_) => {
                // Mirror coll_dress.rs: retry stale/foreign variant with DEFAULT_PACK once before refusing.
                if *var != pl::DEFAULT_PACK
                    && invoke(nat::INSERT_OUTFIT_COLLECTION_ITEM, &[u64::from(c), pl::coll_pair(*item, pl::DEFAULT_PACK)])
                        .is_some_and(|r| r[0] as u32 != 0)
                {
                    *var = pl::DEFAULT_PACK;
                    continue;
                }
                // a female fur item never falls back to its male item (owner 12-19)
                if let Some(parent) = crate::add_items_logic::parent_of_added_child(*item).filter(|_| !crate::add_items_logic::is_fur_child(*item)) {
                    if invoke(nat::INSERT_OUTFIT_COLLECTION_ITEM, &[u64::from(c), pl::coll_pair(parent, pl::DEFAULT_PACK)])
                        .is_some_and(|r| r[0] as u32 != 0)
                    {
                        *item = parent;
                        *var = pl::DEFAULT_PACK;
                        continue;
                    }
                }
                refused.push(*item);
            }
        }
    }
    j.pairs = pairs.iter().copied().filter(|(i, _)| !refused.contains(i)).collect();
    emit("player_wear_live_built", &[("pieces", pairs.len().to_string()), ("player_vars", known.to_string()), ("refused", refused.len().to_string()), ("refused_items", list(&refused))]);
    if j.strict && !refused.is_empty() {
        release(c);
        settle_whole(true, Whole::Over);
        emit("player_wear_live_failed", &[("why", "a saved outfit with refused pieces: what is worn stays".into())]);
        crate::log(&format!("saved_looks: not worn, the title refused {} of its {} pieces; what is worn stays", refused.len(), pairs.len()));
        // the equips already changed the wardrobe: they are undone, so the next dressing is not a part of this look
        let undo = wl::undo_calls(&j.calls, &j.before, &j.call_failed);
        if undo.is_empty() {
            tell(&format!("Not worn: the title refused {} of its pieces. What you wear stays.", refused.len()), false);
            return Some(false);
        }
        emit("player_wear_undo", &[("calls", undo.len().to_string())]);
        if j.whom == Who::Player {
            // what goes back on is no longer "just taken off" (start() noted it so)
            pl::note_dressed(&undo.iter().filter(|c| c.1).map(|&(i, _)| j.before[i].item).collect::<Vec<_>>(), &[]);
        }
        j.calls = undo;
        j.call_failed.clear();
        j.undo_refused = Some(refused.len());
        j.step = Step::Equip { next: 0 };
        return None;
    }
    if refused.len() >= pairs.len() {
        release(c);
        emit("player_wear_live_failed", &[("why", "every piece refused".into())]);
        return Some(finish(j, false));
    }
    if pl::own_pieces_lost(pl::OWN_MODEL_LOOKS.load(Relaxed), pairs.len() as u32, refused.len() as u32) {
        release(c);
        emit("player_wear_live_failed", &[("why", "model own pieces refused".into())]);
        return Some(finish(j, false));
    }
    if j.whom == Who::Player {
        // Publish OWNERS_OUTFIT before OUTFIT_REQUEST so pswap's outfit_entered hook lets our Wear look pass through.
        crate::appearance::note_worn(&j.pairs);
    }
    let b = base();
    if b != 0 && site_ok(b, &S_OUTFIT_REQUEST) {
        let (done, failed) = ([0u64; 4], [0u64; 4]);
        // SAFETY: the game's outfit request (bytes checked), a live collection id, two zeroed delegate blocks (Modmee
        // internal_request, as coll_dress); guarded.
        let f: extern "win64" fn(u32, i32, *const u64, *const u64) -> u8 = unsafe { std::mem::transmute(b + S_OUTFIT_REQUEST.rva) };
        let Ok(rq) = crate::guard::guarded(|| f(c, OWNER_SCRIPT, done.as_ptr(), failed.as_ptr())) else {
            release(c);
            emit("player_wear_live_failed", &[("why", "OUTFIT_REQUEST faulted".into())]);
            return Some(finish(j, false));
        };
        let key = invoke(nat::GET_APPEARANCE_OF_OUTFIT_COLLECTION, &[u64::from(c)]).and_then(|r| pl::coll_key(r[0], r[1]));
        if let Some(key) = key {
            emit("player_wear_live_requested", &[("request", rq.to_string())]);
            j.step = Step::LiveWait { coll: c, key, since: now };
            return None;
        }
        emit("player_wear_live_no_key", &[("request", rq.to_string())]);
    }
    let ov = invoke(nat::FORCE_APPLY_OUTFIT_AND_OV_FROM_COLL, &[u64::from(c), 0, j.who.0, j.who.1, 0, 0, 0]);
    let ok = match ov {
        Some(r) if r[0] as u32 != 0 => true,
        _ => invoke(nat::FORCE_APPLY_OUTFIT_FROM_COLL, &[u64::from(c), 0, j.who.0, j.who.1, 0]).is_some_and(|r| r[0] as u32 != 0),
    };
    release(c);
    emit(if ok { "player_wear_live_applied" } else { "player_wear_live_failed" }, &[("how", "force".into())]);
    live_done(j, ok, now)
}

/// A Restore the worn list confirmed whole: the kept original is rewritten with what the ped wears now (the only time it
/// changes after the first write), when that is a whole look with anatomy.
fn original_refresh_verified() {
    let key = KEY.load(Relaxed);
    let b = base();
    if key == 0 || b == 0 {
        return;
    }
    let pr = pl::read_player(&crate::live::ProcMem, b);
    let Some(slots) = pr.meta.and_then(|m| pl::read_worn(&crate::live::ProcMem, m).ok()).map(|(w, _)| w.iter().map(|w| (w.item, w.cat)).collect::<Vec<_>>()) else { return };
    if !crate::fitness::has_valid_anatomy(&slots) {
        return;
    }
    if let Some(path) = crate::beside(&wl::original_file(key)) {
        original_write(&path, &slots);
        cache_first_look(key, slots.iter().map(|&(item, _)| (item, pl::DEFAULT_PACK)).collect());
    }
    if let Ok(mut s) = START.try_lock() {
        if let Some(e) = s.iter_mut().find(|(k, _)| *k == key) {
            e.1 = slots.iter().map(|p| p.0).collect();
        }
    }
}

/// The title took the live look: the player's worn list is read back from the next tick on (`Step::LiveVerify`) before
/// anything is published. A failed apply, or another ped, finishes at once. (The other lead's worn list is not read
/// here: UNVERIFIED how to read a parked ped's list, so that one is trusted as before.)
fn live_done(j: &mut Job, ok: bool, now: u64) -> Option<bool> {
    if ok && j.whom == Who::Player {
        j.step = Step::LiveVerify { since: now };
        return None;
    }
    Some(finish(j, ok))
}

/// The end of a job: one summary line and one status line for the menu. `live` = the live look went on.
fn finish(j: &mut Job, live: bool) -> bool {
    settle_whole(j.strict, if live { Whole::On } else { Whole::Dropped });
    if live && j.whom == Who::Player {
        // worn over an appearance (Lucia as Vicki): kept, so the look comes back with these clothes (appearance.rs)
        crate::appearance::note_worn(&j.pairs);
        // Only a genuine user Wear arms dress_gate, with what the ped ACTUALLY wore before (`j.before_worn`, NOT the
        // entire owned wardrobe `j.before`) and the active story outfit. Restore, Full reset and Undress clear it;
        // background load-time dresses (`from_live`: hairstyle/eye/kept) never arm it.
        if j.restore || j.full_reset || j.undress {
            crate::dress_gate::clear_lead(usize::from(j.male));
        } else if !j.from_live {
            // Preserve the save's underlying title baseline when `live_hair_tick` / `kept_look_tick` already put
            // previous Wear items onto the live ped before the first Wear of this session.
            let kind_of = |i: u32| item_cat(i).unwrap_or(i);
            let is_grm = |k: u32| crate::appearance_logic::is_grooming(k);
            let mut prev_wear: Vec<(u32, u32)> = Vec::new();
            if let Some(h) = saved_hairstyle_for(j.model) {
                prev_wear.push(h);
            }
            let key = hair_key(j.model);
            with_kept(|l| {
                if let Some(k) = l.iter().find(|k| k.key == key) {
                    prev_wear.extend(k.pieces.iter().copied());
                }
            });
            // Also match synthetic child IDs in `before_worn_pairs` whose plain parent is in `prev_wear`.
            let extra_children: Vec<(u32, u32)> = j
                .before_worn_pairs
                .iter()
                .filter_map(|&(raw, pack)| {
                    let parent = plain_item(raw);
                    (parent != raw && prev_wear.iter().any(|&(pi, _)| pi == parent)).then_some((raw, pack))
                })
                .collect();
            prev_wear.extend(extra_children);
            let save_pairs: Vec<(u32, u32)> = SAVE_LOOK
                .lock()
                .ok()
                .and_then(|l| l.as_ref().filter(|(h, _)| *h == j.who).map(|(_, p)| p.iter().map(|x| (x.item, x.pack)).collect()))
                .unwrap_or_default();
            let gate_before = if !prev_wear.is_empty() && !save_pairs.is_empty() {
                crate::dress_gate_logic::merge_before_pairs(&prev_wear, &save_pairs, &j.before_worn_pairs, &kind_of, &is_grm)
            } else {
                j.before_worn_pairs.clone()
            };
            crate::dress_gate::publish(&j.pairs, &gate_before, usize::from(j.male), story_outfit(j.male), &kind_of, &is_grm);
        }
    }
    j.live_only.sort_unstable();
    j.live_only.dedup();
    if j.whom == Who::Player && j.full_reset {
        // Full reset stays clean: never re-persist `villain-wear-worn.txt` or `villain-wear-hairstyle.txt`.
        if live {
            SAVE_HAD_MIXED_BODY.store(false, Release);
        }
        save_kept(hair_key(j.model), None, "full_reset");
        save_hairstyle_for(j.model, None);
        if let Ok(mut w) = KEPT_WATCH.lock() {
            *w = None;
        }
        KEPT_DONE.store(hair_key(j.model), Relaxed);
        LIVE_HAIR_DONE.store(hair_key(j.model), Relaxed);
    } else if j.whom == Who::Player && !j.from_live && !j.undress {
        if live {
            crate::saved_looks::own_look_worn(j.male);
            crate::pswap::wears::look_picked(None);
        }
        // Persist chosen hairstyle across game restarts (cleared on Restore; only written when hairstyle changed
        // or was already persisted for this lead, so changing clothes alone never locks hair).
        if live {
            let model = j.model;
            if j.restore {
                save_hairstyle_for(model, None);
            } else if let Some(&(hair_item, hair_var)) = j.pairs.iter().find(|&&(i, _)| is_hairstyle_item(i)) {
                if Some(hair_item) != j.before_hair || saved_hairstyle_for(model).is_some() {
                    let var = if hair_var == 0 || cac_core::styles::is_headwear_hair_var(hair_var) {
                        pl::DEFAULT_PACK
                    } else {
                        hair_var
                    };
                    let last_pick = saved_hairstyle_for(model).map(|p| p.0);
                    save_hairstyle_for(model, Some((hair_item, var)));
                    if let Ok(mut w) = HAIR_WATCH.lock() {
                        w.get_or_insert_with(Default::default).picked(hair_key(model), hair_item, j.before_hair, last_pick);
                    }
                    crate::pswap::wears::forget_title_hair(lead_index(model));
                    LIVE_HAIR_DONE.store(hair_key(model), Relaxed);
                }
            }
        }
        if live {
            // kept over the next load and restart, and followed from here on
            let model = j.model;
            let key = hair_key(model);
            if let Ok(mut w) = KEPT_WATCH.lock() {
                let w = w.get_or_insert_with(Default::default);
                if w.key != key {
                    w.begin(key, j.before_worn.iter().map(|&i| plain_item(i)).collect());
                }
                w.dressed(true, put_on(&j.pairs));
            }
            keep_worn(model, &j.pairs);
            KEPT_DONE.store(key, Relaxed);
        }
    }
    // a dress for the hair alone leaves the watch as it is: what the title dropped just before is still to be noticed
    if j.whom == Who::Player && j.kept && live {
        if let Ok(mut w) = KEPT_WATCH.lock() {
            w.get_or_insert_with(Default::default).dressed(false, put_on(&j.pairs));
        }
        KEPT_DONE.store(hair_key(j.model), Relaxed);
    }
    if j.whom == Who::Partner && live {
        let partner_model = if j.male { cac_core::JASON_KEY } else { cac_core::LUCIA_KEY };
        if j.restore || j.full_reset {
            save_hairstyle_for(partner_model, None);
            if j.full_reset {
                save_kept(hair_key(partner_model), None, "full_reset_partner");
            }
        } else if !j.undress {
            keep_worn(partner_model, &j.pairs);
            if let Some(&(hair_item, hair_var)) = j.pairs.iter().find(|&&(i, _)| is_hairstyle_item(i)) {
                let var = if hair_var == 0 || cac_core::styles::is_headwear_hair_var(hair_var) {
                    pl::DEFAULT_PACK
                } else {
                    hair_var
                };
                save_hairstyle_for(partner_model, Some((hair_item, var)));
                crate::pswap::wears::forget_title_hair(lead_index(partner_model));
            }
        }
    }
    let persistent = j.plan.is_some();
    let n_live = j.live_only.len();
    emit(
        "player_wear_done",
        &[("inventory", persistent.to_string()), ("calls", j.calls.len().to_string()), ("call_failed", j.call_failed.len().to_string()), ("not_persistent", n_live.to_string()), ("not_persistent_items", list(&j.live_only)), ("live", live.to_string())],
    );
    if j.whom == Who::Partner {
        // the other lead (parked by the story system): the wardrobe is what the game dresses them from when they appear
        let n = j.name;
        match (persistent, live) {
            (true, true) => tell(&format!("{n} wears this look now; {n}'s wardrobe keeps it."), true),
            (true, false) => tell(&format!("Saved in {n}'s wardrobe; shown when {n} next appears."), true),
            (false, true) => tell(&format!("{n} wears this look for now only: the wardrobe could not keep it."), false),
            (false, false) => tell(&format!("Wear on {n} failed: nothing could go on. See the log."), false),
        }
        return persistent || live;
    }
    match (persistent, n_live, live) {
        (true, 0, _) => tell("Wearing this look. Your wardrobe keeps it.", true),
        (true, n, true) => tell(&format!("Wearing this look. {n} piece{} for now only (not in your wardrobe).", if n == 1 { "" } else { "s" }), true),
        (true, n, false) => tell(&format!("Your wardrobe keeps this look; {n} piece{} could not go on.", if n == 1 { "" } else { "s" }), false),
        (false, _, true) => tell("Wearing this look for now only: your wardrobe could not keep it.", false),
        (false, _, false) => tell("Wear failed: nothing could go on. See the log.", false),
    }
    persistent || live
}

// ------------------------------------------------------------------------------------------ collections (coll_dress)

fn coll_new() -> Result<Option<u32>, String> {
    let r = invoke(nat::REQUEST_OUTFIT_COLLECTION, &[]).ok_or("REQUEST_OUTFIT_COLLECTION refused by VISE")?;
    let c = r[0] as u32;
    Ok(pl::coll_valid(c).then_some(c))
}

fn release(c: u32) {
    if pl::coll_valid(c) {
        let _ = invoke(nat::RELEASE_OUTFIT_COLLECTION, &[u64::from(c)]);
    }
}

/// The collection's (item, variant) pairs under the game's outfit lock (as coll_dress `coll_items`; Modmee).
fn coll_items(c: u32) -> Option<Vec<(u32, u32)>> {
    let b = base();
    // the outfit lock is the title's: only on the script turn, never from another thread
    if b == 0 || !crate::script_host::on_script_turn() || !site_ok(b, &S_OUTFIT_LOOKUP) || !site_ok(b, &S_LOCK_ENTER) || !site_ok(b, &S_LOCK_LEAVE) {
        return None;
    }
    // SAFETY: the game's routines, first bytes checked above; every call guarded.
    let enter: extern "win64" fn(usize) = unsafe { std::mem::transmute(b + S_LOCK_ENTER.rva) };
    let leave: extern "win64" fn(usize) = unsafe { std::mem::transmute(b + S_LOCK_LEAVE.rva) };
    let lookup: extern "win64" fn(u32) -> usize = unsafe { std::mem::transmute(b + S_OUTFIT_LOOKUP.rva) };
    let lock = b + RVA_OUTFIT_LOCK;
    crate::guard::guarded(|| enter(lock)).ok()?;
    let e = crate::guard::guarded(|| lookup(c)).unwrap_or(0);
    let mut out = None;
    if e >= 0x10000 {
        if let (Some(n), Some(p)) = (crate::mem::u32(e + OUTFIT_ITEM_COUNT), rd(e + OUTFIT_ITEMS)) {
            let n = (n as usize).min(pl::COLL_MAX_ITEMS);
            let mut raw = vec![0u8; n * 8];
            if n == 0 || crate::mem::bytes(p, &mut raw) {
                out = Some(raw.chunks_exact(8).map(|k| (u32::from_le_bytes([k[0], k[1], k[2], k[3]]), u32::from_le_bytes([k[4], k[5], k[6], k[7]]))).collect());
            }
        }
    }
    let _ = crate::guard::guarded(|| leave(lock));
    out
}

/// The player's own pairs (its variants). Err: a native refused.
pub(crate) fn capture(me: H) -> Result<Vec<(u32, u32)>, String> {
    capture_with(me, nat::COPY_PED_OUTFIT_TO_COLLECTION, "COPY_PED_OUTFIT_TO_COLLECTION")
}

/// A ped's appearance pairs only (head, skin, hair, tattoos ... not the worn clothes; `body_split`). Err: a native refused.
pub(crate) fn capture_appearance(ped: H) -> Result<Vec<(u32, u32)>, String> {
    capture_with(ped, nat::COPY_APPEARANCE_OF_PED_TO_OUTFIT_COLLECTION, "COPY_APPEARANCE_OF_PED_TO_OUTFIT_COLLECTION")
}

fn capture_with(me: H, native: u64, name: &str) -> Result<Vec<(u32, u32)>, String> {
    let Some(c) = coll_new()? else { return Ok(Vec::new()) };
    let ok = invoke(native, &[me.0, me.1, u64::from(c)]);
    let items = match ok {
        None => {
            release(c);
            return Err(format!("{name} refused by VISE"));
        }
        Some(r) if r[0] as u32 != 0 => coll_items(c).unwrap_or_default(),
        Some(_) => Vec::new(),
    };
    release(c);
    Ok(items)
}

/// True when any active save/load memory signal is non-zero (`SIG_AUTOSAVE` is sticky after the first autosave and is
/// intentionally not checked; `SIG_BUSY2` tracks active save busy state alongside `SIG_SAVE_STATE` and `SIG_LOAD`).
fn save_signals_busy(save_state: Option<u32>, busy2: Option<u32>, load: Option<u8>) -> bool {
    save_state.is_some_and(|v| v != 0) || busy2.is_some_and(|v| v != 0) || load.is_some_and(|v| v != 0)
}

/// Deduplicates `(item, variant)` pairs by item id, keeping the first occurrence (prevents twin/eye-child rewrites
/// such as `0x9342c964 -> 0xfffb00c0` from creating a duplicate refused item in the outfit collection).
fn dedup_pairs(pairs: &mut Vec<(u32, u32)>) {
    let mut seen = Vec::with_capacity(pairs.len());
    pairs.retain(|(item, _)| {
        if seen.contains(item) {
            false
        } else {
            seen.push(*item);
            true
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lead_in_another_characters_look_uses_their_own_wardrobe() {
        assert_eq!(super::lead_of_ped(Some(cac_core::LUCIA_KEY), None), Some(false), "whatever body the menu still has");
        assert_eq!(super::lead_of_ped(Some(cac_core::JASON_KEY), None), Some(true));
        assert_eq!(super::lead_of_ped(Some(0x1234), Some(true)), Some(true), "Jason as another person");
        assert_eq!(super::lead_of_ped(Some(0x1234), None), None);
    }

    #[test]
    fn a_haircut_on_another_character_outlives_a_save_load() {
        let who = (0, 0x1234);
        let (pick, cut) = (Some((1, 9)), Some((2, 9)));
        assert_eq!(TITLE_PICK_BEFORE.lock().unwrap().step(who, pick, cut), Some(cut));
        crate::pswap::wears::reset_title_hair();
        // the title's outfits are seen anew: no choice in them yet
        assert_eq!(TITLE_PICK_BEFORE.lock().unwrap().step(who, cut, None), None);
    }

    #[test]
    fn save_signals_busy_checks_state_busy2_and_load() {
        assert!(!save_signals_busy(Some(0), Some(0), Some(0)));
        assert!(!save_signals_busy(None, None, None));
        assert!(save_signals_busy(Some(1), Some(0), Some(0)));
        assert!(save_signals_busy(Some(0), Some(1), Some(0)));
        assert!(save_signals_busy(Some(0), Some(0), Some(1)));
    }

    #[test]
    fn dedup_pairs_keeps_first_occurrence_by_item_id() {
        let mut pairs = vec![
            (0x1111_1111, 1),
            (0xfffb_00c0, 0x44e2_1c90),
            (0x2222_2222, 2),
            (0xfffb_00c0, 0x9999_9999),
            (0x1111_1111, 3),
        ];
        dedup_pairs(&mut pairs);
        assert_eq!(pairs, vec![(0x1111_1111, 1), (0xfffb_00c0, 0x44e2_1c90), (0x2222_2222, 2)]);
    }

    #[test]
    fn saves_only_triggers_eye_wear_for_presaved_eye_without_child() {
        assert!(!saves_only_needs_eye_wear(true, true, true, false), "global scope never needs dress");
        assert!(saves_only_needs_eye_wear(true, false, true, true), "eye changed triggers dress");
        assert!(saves_only_needs_eye_wear(true, false, false, true), "clearing eye colour triggers dress");
        assert!(saves_only_needs_eye_wear(false, false, true, false), "pre-saved eye without child triggers dress");
        assert!(!saves_only_needs_eye_wear(false, false, true, true), "already wearing eye child skips dress");
        assert!(!saves_only_needs_eye_wear(false, false, false, false), "no eye colour skips dress");
    }

    #[test]
    fn live_and_undress_never_route_to_partner_target() {
        use crate::target::Kind;
        assert!(dress_partner_target(false, false, Some(Kind::Partner)));
        assert!(!dress_partner_target(false, false, Some(Kind::Me)));
        assert!(!dress_partner_target(true, false, Some(Kind::Partner)), "live_eye/hair/kept always dress player");
        assert!(!dress_partner_target(false, true, Some(Kind::Partner)), "undress always dresses player");
    }
}
