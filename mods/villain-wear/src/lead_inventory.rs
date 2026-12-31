//! The weapon and item wheels of a person played instead of Lucia or Jason (model_swap.rs): they work on that person,
//! with the lead's own weapons and items (9070xt 12-23: empty wheels on an NPC).
//!
//! How the title does it (1.0.2.1, disassembled): a person's inventory is chosen by their character identity
//! (0xDE0460, asked by 0xDE0400 and 0x2EC0BE0 only). Lucia's and Jason's identities name their saved inventories
//! (0xC0000002, 0xC0000003); a person without one gets an empty shared inventory while played. The control change
//! (0x1EBA830) asks again for both people, once the player part (component 0x33) has moved, and hands the inventory
//! over with its own routine (0xC7A0F0): owner, weapon objects and wheel handler.
//!
//! So only the answer to "who is this" changes, and the title does the rest: while played, the person has the lead's
//! identity; the lead, hidden and not played, has none and gets a street person's inventory. Both answers follow the
//! player part, so a control change made by the title itself gives everything back too.
//!
//! The wheel handler (0x4DD120) is made for the played person when their model's record allows weapons (+0x34). For a
//! model that does not, the byte is 1 for the one call that makes it.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::Mutex;

use crate::hook::{self, Patch, Regs};
use crate::preview_copy::{ped_ptr, site_ok, Site};

type H = (u64, u64);

const RVA_IDENTITY: usize = 0x00DE_0460;
const IDENTITY_PROLOGUE: [u8; 7] = [0x56, 0x48, 0x83, 0xEC, 0x20, 0x89, 0xCE];
/// Three lookups by entity id with the same first bytes: the player part, the inventory part, the ped's own part.
const PART: [u8; 16] = [0x89, 0xC8, 0x25, 0x00, 0x00, 0x3E, 0x00, 0x3D, 0x00, 0x00, 0x06, 0x00, 0x75, 0x3A, 0x81, 0xE1];
const S_PLAYER_PART: Site = Site { rva: 0x04DA_6540, bytes: PART };
const S_INVENTORY_PART: Site = Site { rva: 0x004D_D490, bytes: PART };
const S_PED_PART: Site = Site { rva: 0x04E5_9150, bytes: PART };
const S_WHEEL_HANDLER: Site = Site {
    rva: 0x004D_D120,
    bytes: [0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x8B, 0x79, 0x08, 0x48, 0x89, 0xCE, 0x48],
};
/// The method table of the handler the title makes for the played person.
const PLAYER_HANDLER_VTABLE: usize = 0x061F_0480;

const PED_ENTITY_ID: usize = 0x9C;
const PART_INVENTORY: usize = 0x18;
const PART_HANDLER: usize = 0x40;
const INVENTORY_ID: usize = 0x08;
const INVENTORY_OWNER: usize = 0x130;
const PED_PART_RECORD: usize = 0x18;
const RECORD_WEAPONS: usize = 0x34;

/// Where the title is loaded, kept for the hook.
static GAME: AtomicUsize = AtomicUsize::new(0);
/// Entity ids: the played person (high half) and the lead (low half). 0 = nothing lent.
static LENT: AtomicU64 = AtomicU64::new(0);
/// The lead's identity; the title reads it through the address the hook answers with.
static IDENTITY: AtomicU32 = AtomicU32::new(0);
/// The id of the lead's inventory when it was lent.
static LENT_INVENTORY: AtomicU32 = AtomicU32::new(0);
/// The person whose wheel handler was made although their model's record says no weapons (entity id).
static FORCED_HANDLER: AtomicU32 = AtomicU32::new(0);
static HOOKED: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicUsize = AtomicUsize::new(0);
static PATCHES: Mutex<Vec<Patch>> = Mutex::new(Vec::new());

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Answer {
    /// The title's own answer.
    Own,
    Lead,
    Nobody,
}

const fn pack(person: u32, lead: u32) -> u64 {
    (person as u64) << 32 | lead as u64
}

/// Who `asked` is to the title while `lent` holds. `played` is asked only for the two people it concerns.
fn answer(lent: u64, asked: u32, played: impl FnOnce() -> bool) -> Answer {
    let (person, lead) = ((lent >> 32) as u32, lent as u32);
    if lent == 0 || asked == 0 {
        Answer::Own
    } else if asked == person {
        if played() { Answer::Lead } else { Answer::Own }
    } else if asked == lead && !played() {
        Answer::Nobody
    } else {
        Answer::Own
    }
}

/// Only a story character's saved inventory is lent: `0xC0......`, without the shared one of other played people.
const fn is_story_inventory(id: u32) -> bool {
    id >> 24 == 0xC0 && id != 0xC000_0001
}

fn part(base: usize, site: &Site, entity: u32) -> usize {
    let f: extern "win64" fn(u32) -> usize = unsafe { std::mem::transmute(base + site.rva) };
    f(entity)
}

unsafe extern "win64" fn identity_asked(regs: *mut Regs) {
    let regs = unsafe { &mut *regs };
    regs.rax = 0;
    let lent = LENT.load(Acquire);
    if lent == 0 {
        return;
    }
    BUSY.fetch_add(1, AcqRel);
    // SAFETY of the call: a lookup without side effects, bytes checked before the hook was placed
    match answer(lent, regs.rcx as u32, || part(GAME.load(Acquire), &S_PLAYER_PART, regs.rcx as u32) != 0) {
        Answer::Own => {}
        Answer::Lead => regs.rax = IDENTITY.as_ptr() as u64,
        Answer::Nobody => regs.rcx = 0,
    }
    BUSY.fetch_sub(1, AcqRel);
}

fn log(line: &str) {
    crate::log(&format!("wheels: {line}"));
}

/// Startup: the identity hook, when every routine is where this build has it. Without it a swapped person gets copies
/// of the lead's weapons, as before.
pub fn place_early(game: usize) {
    if game == 0 || HOOKED.load(Acquire) {
        return;
    }
    if ![&S_PLAYER_PART, &S_INVENTORY_PART, &S_PED_PART, &S_WHEEL_HANDLER].into_iter().all(|s| site_ok(game, s)) {
        return log("not the title build this knows, a swapped person gets copies of the lead's weapons only");
    }
    GAME.store(game, Release);
    let patch = match hook::hook_entry_skippable(game + RVA_IDENTITY, &IDENTITY_PROLOGUE, identity_asked, "wheels: identity") {
        Ok(p) => p,
        Err(e) => return log(&format!("hook not placed: {e}")),
    };
    let patches = vec![patch];
    if let Err(e) = hook::write_live(&patches) {
        return log(&format!("hook not placed: {}", e.reason));
    }
    if let Ok(mut p) = PATCHES.lock() {
        *p = patches;
    }
    HOOKED.store(true, Release);
    log("ready, a swapped person gets the lead's own weapon and item wheels");
}

fn entity_of(base: usize, h: H) -> u32 {
    match ped_ptr(base, h, 0) {
        0 => 0,
        p => crate::mem::u32(p + PED_ENTITY_ID).unwrap_or(0),
    }
}

fn read_ptr(at: usize) -> usize {
    crate::mem::u64(at).unwrap_or(0) as usize
}

/// (inventory part, inventory, its id) of a person; zeros where there is none.
fn inventory_of(base: usize, entity: u32) -> (usize, usize, u32) {
    let part = match entity {
        0 => 0,
        e => crate::guard::guarded(|| part(base, &S_INVENTORY_PART, e)).unwrap_or(0),
    };
    let inv = if part == 0 { 0 } else { read_ptr(part + PART_INVENTORY) };
    let id = if inv == 0 { 0 } else { crate::mem::u32(inv + INVENTORY_ID).unwrap_or(0) };
    (part, inv, id)
}

/// Before control goes to `person`: from the moment they are played they are `lead` to the title's inventory code.
pub fn lend(person: H, lead: H) {
    let base = GAME.load(Acquire);
    if !HOOKED.load(Acquire) || person == lead {
        return;
    }
    let (p, l) = (entity_of(base, person), entity_of(base, lead));
    if p == 0 || l == 0 {
        end();
        return log("the played person or the lead was not found, the lead's weapons are copied instead");
    }
    // from one person to the next: the lead's identity is known already, and theirs is hidden at the moment
    if LENT.load(Acquire) as u32 != l {
        end();
        let (_, _, id) = inventory_of(base, l);
        let ask: extern "win64" fn(u32) -> usize = unsafe { std::mem::transmute(base + RVA_IDENTITY) };
        // SAFETY: the routine hooked above, with nothing lent it runs as the title has it
        let identity = crate::guard::guarded(|| ask(l)).ok().filter(|a| *a != 0).and_then(crate::mem::u32).unwrap_or(0);
        if identity == 0 || !is_story_inventory(id) {
            return log(&format!("the lead has no saved inventory (identity {identity:#010x}, inventory {id:#010x}), weapons are copied instead"));
        }
        IDENTITY.store(identity, Release);
        LENT_INVENTORY.store(id, Release);
    }
    LENT.store(pack(p, l), Release);
}

/// The lead is played again, or nobody of ours is: everyone is who they are.
pub fn end() {
    LENT.store(0, Release);
}

/// After control went to `person`: whether they really have the lead's inventory. Makes the wheel handler if the title
/// did not, and logs what it found.
pub fn settled(person: H, lead: H) -> bool {
    let lent = LENT.load(Acquire);
    let base = GAME.load(Acquire);
    if lent == 0 || base == 0 {
        return false;
    }
    let ptr = ped_ptr(base, person, 0);
    let entity = (lent >> 32) as u32;
    let (part, inv, id) = inventory_of(base, entity);
    let has = id != 0 && id == LENT_INVENTORY.load(Acquire);
    let owner = inv != 0 && ptr != 0 && read_ptr(inv + INVENTORY_OWNER) == ptr;
    let handler = part != 0 && wheel_handler(base, entity, part);
    let (_, _, lead_id) = inventory_of(base, entity_of(base, lead));
    log(&format!(
        "the played person has inventory {id:#010x} ({}), owner {owner}, wheel handler {handler}; the lead meanwhile {lead_id:#010x}",
        if has { "the lead's" } else { "not the lead's, weapons are copied instead" },
    ));
    has
}

/// Whether the played person has the played person's wheel handler, made now if the title did not make it.
fn wheel_handler(base: usize, entity: u32, part: usize) -> bool {
    let there = || read_ptr(part + PART_HANDLER) != 0 && read_ptr(read_ptr(part + PART_HANDLER)) == base + PLAYER_HANDLER_VTABLE;
    if there() {
        return true;
    }
    if make_handler(base, entity, part) {
        FORCED_HANDLER.store(entity, Release);
    }
    there()
}

/// The title's own handler routine, with the model's record allowing weapons for the call. True when it had not.
fn make_handler(base: usize, entity: u32, inventory_part: usize) -> bool {
    let own = crate::guard::guarded(|| part(base, &S_PED_PART, entity)).unwrap_or(0);
    let record = if own == 0 { 0 } else { read_ptr(own + PED_PART_RECORD) };
    let mut was = [1u8];
    if record == 0 || !crate::mem::bytes(record + RECORD_WEAPONS, &mut was) {
        return false;
    }
    let forced = was[0] != 1;
    if forced && !crate::mem::write_bytes(record + RECORD_WEAPONS, &[1]) {
        return false;
    }
    let make: extern "win64" fn(usize) = unsafe { std::mem::transmute(base + S_WHEEL_HANDLER.rva) };
    // SAFETY: the title's routine (bytes checked) on the script thread, with this person's live inventory part
    let ran = crate::guard::guarded(|| make(inventory_part)).is_ok();
    if forced {
        crate::mem::write_bytes(record + RECORD_WEAPONS, &was);
    }
    log(&format!("wheel handler asked for (the model's record allows weapons: {}), ran {ran}", !forced));
    forced && ran
}

/// A person who stays in the world after being played: a handler made against their model's record goes again.
pub fn let_go(person: H) {
    let base = GAME.load(Acquire);
    let forced = FORCED_HANDLER.load(Acquire);
    if base == 0 || forced == 0 || entity_of(base, person) != forced {
        return;
    }
    FORCED_HANDLER.store(0, Release);
    let (part, _, _) = inventory_of(base, forced);
    if part != 0 {
        make_handler(base, forced, part);
    }
}

/// Takes the hook out and waits briefly for a call still in it.
pub fn unload() {
    end();
    HOOKED.store(false, Release);
    let undo: Vec<Patch> = PATCHES.try_lock().map(|p| p.iter().map(hook::undo).collect()).unwrap_or_default();
    if !undo.is_empty() && hook::write_live(&undo).is_ok() {
        if let Ok(mut p) = PATCHES.try_lock() {
            p.clear();
        }
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(50);
    while BUSY.load(Acquire) != 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PERSON: u32 = 0x0106_0010;
    const LEAD: u32 = 0x0206_0020;
    const LENT_NOW: u64 = pack(PERSON, LEAD);

    #[test]
    fn the_played_person_is_the_lead_and_the_waiting_lead_is_nobody() {
        assert_eq!(answer(LENT_NOW, PERSON, || true), Answer::Lead);
        assert_eq!(answer(LENT_NOW, LEAD, || false), Answer::Nobody);
    }

    #[test]
    fn everything_goes_back_with_the_control() {
        // the title gave control back by itself, nothing was ended yet
        assert_eq!(answer(LENT_NOW, PERSON, || false), Answer::Own);
        assert_eq!(answer(LENT_NOW, LEAD, || true), Answer::Own);
    }

    #[test]
    fn nobody_else_is_touched_or_even_looked_at() {
        let never = || -> bool { panic!("asked for someone else") };
        assert_eq!(answer(LENT_NOW, 0x0306_0030, never), Answer::Own);
        assert_eq!(answer(LENT_NOW, 0, never), Answer::Own);
        assert_eq!(answer(0, PERSON, never), Answer::Own);
        assert_eq!(answer(0, 0, never), Answer::Own);
    }

    #[test]
    fn only_a_saved_story_inventory_is_lent() {
        assert!(is_story_inventory(0xC000_0002) && is_story_inventory(0xC000_0003));
        assert!(!is_story_inventory(0xC000_0001)); // shared by every other played person
        assert!(!is_story_inventory(0xA100_0004) && !is_story_inventory(0xD000_0002) && !is_story_inventory(0));
    }
}
