//! Save to wardrobe, live side: puts a look into one of the title's own wardrobe slots, so the title's wardrobe can
//! dress it without Villain Wear. Port of Modmee 0.41.1 `wardrobesave.inc` (KLVS and Z-ROX, GPL-3.0-or-later; native
//! hashes VISE, MIT; see NOTICE.md). Shared by the Linux and Windows builds; every native runs on the script thread
//! (`tick`, from `script_host`). The menu asks (`ask_read`, `ask_save`) and takes the answer (`view`, `take_outcome`).
//!
//! Safety, as Modmee: only the slot the player picked, only when empty; the book is read twice and must agree; one
//! copy and two small writes, each read back; never a retry; after an unverified write nothing more is saved this
//! session. Nothing else of the character, the outfit worn or the saved game is written.
//!
//! UNVERIFIED in game (none of this has run): that a slot with no collection takes the copy, and that this build's
//! clothes-only pairs (every body piece dropped) read back from the slot as written.

use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::Mutex;

use cac_core::outfits::{CHAR_JASON, CHAR_LUCIA};
use cac_core::Gender;

use crate::probe_logic as pl;
use crate::vise_link::invoke;
use crate::wardrobe_save_logic::{self as wl, Book, Slot, SlotState, ABSENT, KEYS, TITLE};

mod nat {
    pub const REQUEST_OUTFIT_COLLECTION: u64 = 0xF3C8_7E2F_9F2F_F6B1;
    pub const INSERT_OUTFIT_COLLECTION_ITEM: u64 = 0x7022_29C7_0178_11F7;
    pub const RELEASE_OUTFIT_COLLECTION: u64 = 0x8D7F_C247_5110_7432;
    pub const GET_ACTIVE_PERSCHAR_OUTFIT_HASH: u64 = 0x191B_F9A5_3177_25A0; // (character, bool second) -> Hash
    pub const GET_HANDLE_OF_PERSCHAR_OUTFIT: u64 = 0x0E21_C276_1D0F_B0EB; // (character, outfit) -> collection
    pub const GET_SLOTTED_CHARACTER_ITEM: u64 = 0xD8FB_6FBC_27A4_DA76; // (character, outfit) -> label
    pub const GET_SLOTTED_CHARACTER_ITEM_INDEX: u64 = 0x0ACC_0AA2_A49B_0ABF; // (character, outfit) -> number
    pub const COPY_OUTFIT_COLLECTION_TO_PERSCHAR_OUTFIT: u64 = 0xFE3B_247C_095D_E5E5; // (character, collection, outfit) -> bool
    pub const SET_SAVED_PERSCHAR_OUTFIT_SOURCE: u64 = 0x5DEA_1F1A_979D_E4FB; // (character, outfit, number)
    pub const SET_SAVED_PERSCHAR_OUTFIT_TYPE: u64 = 0xF33E_27C8_D1F0_3DC0; // (character, outfit, type)
    pub const IS_SAVE_IN_PROGRESS: u64 = 0xF5B0_5E48_C919_637E; // () -> bool
    pub const IS_AUTOSAVE_QUEUED: u64 = 0x0F62_045B_14D3_B3B1; // () -> bool
}

enum Ask {
    Read(Gender),
    Save { lead: Gender, slot: usize, pairs: Vec<(u32, u32)> },
}

static ASK: Mutex<Option<Ask>> = Mutex::new(None);
/// The slots as last read: (character, states), or why they could not be read.
static VIEW: Mutex<Option<Result<(u32, Vec<SlotState>), String>>> = Mutex::new(None);
/// The answer to the last save: (text, good).
static OUTCOME: Mutex<Option<(String, bool)>> = Mutex::new(None);
/// A write that did not read back: no more saves this session (Modmee `uncertain`).
static UNCERTAIN: AtomicBool = AtomicBool::new(false);

fn character(lead: Gender) -> Option<u32> {
    match lead {
        Gender::Female => Some(CHAR_LUCIA),
        Gender::Male => Some(CHAR_JASON),
        Gender::Any => None,
    }
}

/// Menu: read the wardrobe slots of `lead` (answer: `view`).
pub fn ask_read(lead: Gender) {
    if let Ok(mut a) = ASK.lock() {
        if !matches!(*a, Some(Ask::Save { .. })) {
            *a = Some(Ask::Read(lead));
        }
    }
}

/// Menu: save `pairs` (item, variant) into slot `slot` (0-based) of `lead`, the slot the player picked.
pub fn ask_save(lead: Gender, slot: usize, pairs: Vec<(u32, u32)>) {
    if let Ok(mut a) = ASK.lock() {
        *a = Some(Ask::Save { lead, slot, pairs });
    }
}

/// The slots last read (taken once per read).
pub fn take_view() -> Option<Result<(u32, Vec<SlotState>), String>> {
    VIEW.lock().ok().and_then(|mut v| v.take())
}

pub fn take_outcome() -> Option<(String, bool)> {
    OUTCOME.lock().ok().and_then(|mut o| o.take())
}

fn say(text: &str, good: bool) {
    crate::log(&format!("wardrobe_save: {text}"));
    if let Ok(mut o) = OUTCOME.lock() {
        *o = Some((text.to_string(), good));
    }
}

fn read32(hash: u64, who: u32, key: u32) -> Option<u32> {
    invoke(hash, &[u64::from(who), u64::from(key)]).map(|r| r[0] as u32)
}

fn ask_bool(hash: u64) -> Option<bool> {
    invoke(hash, &[]).map(|r| r[0] as u32 != 0)
}

fn coll_release(c: u32) {
    if pl::coll_valid(c) {
        let _ = invoke(nat::RELEASE_OUTFIT_COLLECTION, &[u64::from(c)]);
    }
}

/// Why the wardrobe must be left alone now (None: it may be read and written).
fn blocked(who: u32) -> Option<&'static str> {
    if !crate::vise_link::attached() {
        return Some("Not ready yet.");
    }
    let played = crate::coll_dress::PLAYER_MODEL.load(Relaxed);
    if cac_core::outfits::character_of(played) != Some(who) {
        return Some("Play as this character to save to the wardrobe.");
    }
    if crate::vise_link::cutscene_playing() || crate::player_wear::busy() {
        return Some("Wait until the scene or dressing is over.");
    }
    // the title's own safe context (Modmee wardrobesave.inc safeContext 115-144): loading screen, fade, character
    // switch, dead player, pause byte, model swap in flight
    match crate::preview_copy::player() {
        Some(me) if crate::player_wear::blocked(me).is_none() => {}
        _ => return Some("Wait until the title is ready, then try again."),
    }
    match (ask_bool(nat::IS_SAVE_IN_PROGRESS), ask_bool(nat::IS_AUTOSAVE_QUEUED)) {
        (Some(false), Some(false)) => None,
        (Some(_), Some(_)) => Some("Wait for the title to finish saving."),
        _ => Some("Could not check the title's save state."),
    }
}

/// What the title and this build know of `item` for the played body (`mtype`).
fn facts(item: u32, mtype: Option<u8>) -> wl::Facts {
    use crate::add_items_logic as ai;
    let ours = ai::is_ours(item) || ai::is_added(item) || ai::is_fur_child(item) || ai::parent_of_added_child(item).is_some() || ai::is_garment_item(item);
    let rec = mtype.and_then(|t| match pl::metaped_lookup(&crate::live::ProcMem, crate::preview_copy::base(), t, item) {
        Ok(pl::Lookup::Found(r)) => Some(r),
        _ => None,
    });
    wl::Facts {
        ours,
        in_catalog: crate::player_wear::in_catalog(item),
        fits_body: rec.is_some(),
        // GUESS: Modmee's `p->cat>30` is its own catalogue category; the title's item record category (+0x18, as
        // player_wear.rs item_cat) is the nearest thing this build reads, with the same bound
        category: rec.and_then(|r| crate::mem::u32(r + 0x18)),
    }
}

fn slot_read(who: u32, key: u32) -> Option<Slot> {
    let handle = read32(nat::GET_HANDLE_OF_PERSCHAR_OUTFIT, who, key)?;
    let label = read32(nat::GET_SLOTTED_CHARACTER_ITEM, who, key)?;
    let number = read32(nat::GET_SLOTTED_CHARACTER_ITEM_INDEX, who, key)?;
    let items = if wl::handle_absent(handle) {
        Vec::new()
    } else if pl::coll_valid(handle) {
        crate::coll_dress::coll_items(handle)?
    } else {
        return None;
    };
    Some(Slot::new(handle, label, number, items))
}

fn collect(who: u32) -> Result<Book, &'static str> {
    let active = read32(nat::GET_ACTIVE_PERSCHAR_OUTFIT_HASH, who, 0).filter(|a| *a != 0 && *a != ABSENT).ok_or("No story outfit is worn yet.")?;
    let other = read32(nat::GET_ACTIVE_PERSCHAR_OUTFIT_HASH, who, 1).ok_or("Could not read the worn outfit.")?;
    let active_handle = read32(nat::GET_HANDLE_OF_PERSCHAR_OUTFIT, who, active).filter(|h| pl::coll_valid(*h)).ok_or("The worn outfit is not ready.")?;
    let active_items = crate::coll_dress::coll_items(active_handle).filter(|i| !i.is_empty()).ok_or("The worn outfit is not ready.")?;
    let mut slots = Vec::with_capacity(KEYS.len());
    for key in KEYS {
        slots.push(slot_read(who, key).ok_or("A wardrobe slot could not be read.")?);
    }
    let book = Book { who, active, other, active_handle, active_items: wl::sorted(active_items), slots };
    // a slot that shares the worn collection is not ours to write
    if book.slots.iter().zip(KEYS).any(|(s, k)| s.handle == active_handle && k != active) {
        return Err("A wardrobe slot shares the worn outfit.");
    }
    Ok(book)
}

/// A staged collection of `pairs`, read back equal; released on drop.
struct Stage(u32);

impl Stage {
    fn build(pairs: &[(u32, u32)]) -> Option<Stage> {
        let c = invoke(nat::REQUEST_OUTFIT_COLLECTION, &[]).map(|r| r[0] as u32).filter(|c| pl::coll_valid(*c))?;
        let st = Stage(c);
        for (item, var) in pairs {
            if !invoke(nat::INSERT_OUTFIT_COLLECTION_ITEM, &[u64::from(c), pl::coll_pair(*item, *var)]).is_some_and(|r| r[0] as u32 != 0) {
                return None;
            }
        }
        (wl::sorted(crate::coll_dress::coll_items(c)?) == wl::sorted(pairs.to_vec())).then_some(st)
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        coll_release(self.0);
    }
}

fn write3(hash: u64, who: u32, a: u32, b: u32) -> Option<bool> {
    invoke(hash, &[u64::from(who), u64::from(a), u64::from(b)]).map(|r| r[0] as u32 != 0)
}

fn read(lead: Gender) {
    let result = match character(lead) {
        None => Err("Choose Lucia or Jason.".to_string()),
        Some(who) => match blocked(who) {
            Some(why) => Err(why.to_string()),
            None => collect(who).map(|b| (who, wl::views(&b))).map_err(str::to_string),
        },
    };
    if let Ok(mut v) = VIEW.lock() {
        *v = Some(result);
    }
}

fn save(lead: Gender, slot: usize, pairs: Vec<(u32, u32)>) {
    if UNCERTAIN.load(Relaxed) {
        return say("Check the title's wardrobe. No more saves until you restart.", false);
    }
    let Some(who) = character(lead) else { return say("Choose Lucia or Jason.", false) };
    if let Some(why) = blocked(who) {
        return say(why, false);
    }
    // as Modmee wardrobesave.inc 149-176: nothing of Villain Wear's own, nothing the catalogue or the played body does
    // not know, nothing past category 30 goes into the title's slot
    let mtype = pl::read_player(&crate::live::ProcMem, crate::preview_copy::base()).mtype;
    let (pairs, dropped) = wl::saveable_pairs(&pairs, &|i| facts(i, mtype));
    for (i, why) in &dropped {
        crate::log(&format!("wardrobe_save: left out {i:08x} ({why})"));
    }
    if pairs.is_empty() {
        return say("None of these pieces can go into the title's wardrobe. Nothing written.", false);
    }
    let first = match collect(who) {
        Ok(b) => b,
        Err(why) => return say(why, false),
    };
    let dest = match wl::plan(&first, slot, &pairs) {
        Ok(d) => d,
        Err(r) => return say(&r.text(), false),
    };
    let Some(stage) = Stage::build(&pairs) else { return say("The title refused these clothes. Nothing written.", false) };
    // the book must read the same again, and the slot be read alone once more, just before the write
    let second = match collect(who) {
        Ok(b) => b,
        Err(why) => return say(why, false),
    };
    if second != first || blocked(who).is_some() {
        return say("The outfit changed. Nothing written.", false);
    }
    let key = KEYS[dest.slot];
    if slot_read(who, key).as_ref() != Some(&first.slots[dest.slot]) {
        return say("That slot changed. Nothing written.", false);
    }
    let mut written = ABSENT;
    let mut last_post: Option<Book> = None;
    let mut check = |label: u32, number: u32| {
        collect(who).is_ok_and(|post| {
            let ok = wl::read_back_ok(&first, &post, dest.slot, &mut written, label, number, &pairs);
            if ok {
                last_post = Some(post);
            }
            ok
        })
    };
    // one copy, then the number, then the type; never retried (Modmee)
    match write3(nat::COPY_OUTFIT_COLLECTION_TO_PERSCHAR_OUTFIT, who, stage.0, key) {
        Some(true) => {}
        _ => {
            // a refusal does not prove nothing landed: read the book back, empty slot or uncertain (Modmee 249-263)
            if collect(who).is_ok_and(|post| wl::copy_left_nothing(&first, &post, dest.slot)) {
                return say("The title refused the save. Nothing written.", false);
            }
            UNCERTAIN.store(true, Relaxed);
            return say("Not verified. Check slot and do not save again.", false);
        }
    }
    let ok = check(0, 0)
        && write3(nat::SET_SAVED_PERSCHAR_OUTFIT_SOURCE, who, key, dest.number).is_some()
        && check(0, dest.number)
        && write3(nat::SET_SAVED_PERSCHAR_OUTFIT_TYPE, who, key, TITLE).is_some()
        && check(TITLE, dest.number);
    crate::log(&format!("wardrobe_save: owner {who:08x} slot {} key {key:08x} pieces {} readback {ok}", dest.slot + 1, pairs.len()));
    if ok {
        if let Some(post) = last_post {
            if let Ok(mut v) = VIEW.lock() {
                *v = Some(Ok((who, wl::views(&post))));
            }
        }
        say(&format!("Saved to wardrobe slot {}.", dest.slot + 1), true);
    } else {
        UNCERTAIN.store(true, Relaxed);
        say("Not verified. Check slot and do not save again.", false);
    }
}

/// Script thread, once per tick: answers the menu's ask.
pub fn tick() {
    let Some(ask) = ASK.try_lock().ok().and_then(|mut a| a.take()) else { return };
    match ask {
        Ask::Read(lead) => read(lead),
        Ask::Save { lead, slot, pairs } => {
            save(lead, slot, pairs);
            if UNCERTAIN.load(Relaxed) {
                read(lead);
            }
        }
    }
}
