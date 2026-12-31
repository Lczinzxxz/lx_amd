//! NPC style kits answered as their template item in the game's item natives (part of `npc_items`, item_tables.rs).
//! The game's scripts ask ITEMDATABASE, INVENTORY and UNLOCK natives about an item by its key in the first argument;
//! for an NPC kit they would get "no such item" and refuse it (shop, wardrobe, inventory checks, unlocks). Each of
//! those handlers runs inside a stub that, when the low half of argument 0 is an NPC kit with a template, puts the
//! template's key there for the call and the kit's back after it (method after ExtendedShops b8a3078
//! `shop/native_aliases.cpp` `call_as`, GPL-3.0; own implementation). An inventory id or pointer in argument 0
//! matching a kit key by chance is as unlikely as in ExtendedShops (one in about four million per call).
//!
//! Before a handler is hooked: its embedded hash must match (VISE's `cmp [rcx+10h],0; js` stub, as native_trace.rs)
//! and its first bytes must decode as whole, position-independent instructions. All hooks go in at once, or none.
//! Nothing is swapped until the templates are known (`set_pairs`, once per session).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};
use std::sync::{Mutex, OnceLock};

use crate::item_alias_sites::SITES;
use crate::item_tables_logic::Pair;
use crate::handler_check as nt;

/// NPC kit -> template, sorted by kit key.
static MAP: OnceLock<Vec<Pair>> = OnceLock::new();
static SWAPS: AtomicU64 = AtomicU64::new(0);
static UNLOADING: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicU32 = AtomicU32::new(0);
static PATCHES: Mutex<Vec<crate::hook::Patch>> = Mutex::new(Vec::new());
/// The first calls answered for a template are logged (site tag, kit).
static LOGGED: [AtomicU64; 20] = [const { AtomicU64::new(0) }; 20];
const NO_SWAP: u64 = u64::MAX;

struct BusyGuard;

impl Drop for BusyGuard {
    fn drop(&mut self) {
        BUSY.fetch_sub(1, AcqRel);
    }
}

/// The templates (sorted by key), once per session.
pub fn set_pairs(pairs: &[Pair]) {
    let mut v = pairs.to_vec();
    v.sort_by_key(|p| p.key);
    v.dedup_by_key(|p| p.key);
    let _ = MAP.set(v);
}

pub fn swaps() -> u64 {
    SWAPS.load(Relaxed)
}

/// The template for `arg0`'s low half, if it is an NPC kit.
fn template_of(map: &[Pair], arg0: u64) -> Option<u32> {
    let key = arg0 as u32;
    map.binary_search_by_key(&key, |p| p.key).ok().map(|i| map[i].tmpl)
}

/// Argument 0 with its low half set to `key`.
fn with_low(arg0: u64, key: u32) -> u64 {
    (arg0 & !0xFFFF_FFFF) | u64::from(key)
}

/// Before the handler (game thread). The context is VISE's native call context: args at +0, arg count at +0x10;
/// the handler reads both right after, so they are valid here. Never panics.
unsafe extern "win64" fn swap(ctx: usize, tag: u64) -> u64 {
    if UNLOADING.load(Acquire) {
        return NO_SWAP;
    }
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    if UNLOADING.load(Acquire) {
        return NO_SWAP;
    }
    let Some(map) = MAP.get() else { return NO_SWAP };
    if ctx == 0 {
        return NO_SWAP;
    }
    let args = unsafe { *(ctx as *const *mut u64) };
    let count = unsafe { *((ctx + 0x10) as *const i32) };
    if args.is_null() || count < 1 {
        return NO_SWAP;
    }
    let a0 = unsafe { *args };
    let Some(tmpl) = template_of(map, a0) else { return NO_SWAP };
    unsafe { *args = with_low(a0, tmpl) };
    let n = SWAPS.fetch_add(1, Relaxed) as usize;
    if let Some(slot) = LOGGED.get(n) {
        slot.store((tag << 32) | (a0 & 0xFFFF_FFFF), Relaxed);
    }
    a0
}

/// After the handler: the kit's key back in argument 0.
unsafe extern "win64" fn restore(ctx: usize, saved: u64) {
    if saved == NO_SWAP || ctx == 0 {
        return;
    }
    BUSY.fetch_add(1, AcqRel);
    let _busy = BusyGuard;
    let args = unsafe { *(ctx as *const *mut u64) };
    if !args.is_null() {
        unsafe { *args = saved };
    }
}

/// The first answered calls, for the log (off the game thread).
pub fn take_log() -> Vec<String> {
    LOGGED
        .iter()
        .filter_map(|s| {
            let v = s.swap(0, Relaxed);
            (v != 0).then(|| format!("{} asked about NPC kit {:08x}", SITES.get((v >> 32) as usize).map_or("?", |s| s.0), v as u32))
        })
        .collect()
}

fn image_size(base: usize) -> usize {
    let pe = crate::mem::u32(base + 0x3c).unwrap_or(0) as usize;
    crate::mem::u32(base + pe + 0x50).unwrap_or(0) as usize
}

/// Checks every handler and hooks those that pass, all at once. Returns (hooked, skipped).
pub fn install(base: usize) -> Result<(usize, usize), String> {
    if UNLOADING.load(Acquire) {
        return Err("unloading".into());
    }
    let size = image_size(base);
    if size == 0 {
        return Err("game image size unreadable".into());
    }
    let mut patches = Vec::new();
    let mut skipped = 0;
    for (i, (name, hash, rva)) in SITES.iter().enumerate() {
        let at = base + *rva as usize;
        let mut code = [0u8; 80];
        let ok = (*rva as usize) < size
            && crate::mem::bytes(at, &mut code)
            && nt::js_target(&code, at as u64).is_some_and(|t| {
                let mut block = [0u8; 24];
                (t as usize) >= base && (t as usize) < base + size && crate::mem::bytes(t as usize, &mut block) && nt::block_has_hash(&block, *hash)
            })
            && !crate::hook::is_our_code(at);
        let Some(n) = ok.then(|| nt::prologue_len(&code)).flatten() else {
            skipped += 1;
            crate::log(&format!("npc items: {name} left alone (handler does not match this build)"));
            continue;
        };
        match crate::hook::hook_entry_around(at, &code[..n], swap, restore, i as u64, "npc items: item native") {
            Ok(p) => patches.push(p),
            Err(e) => {
                skipped += 1;
                crate::log(&format!("npc items: {name} left alone: {e}"));
            }
        }
    }
    if patches.is_empty() {
        return Err("no item native passed the checks".into());
    }
    let n = patches.len();
    crate::hook::write_live(&patches).map_err(|e| e.reason)?;
    if UNLOADING.load(Acquire) {
        let undo: Vec<crate::hook::Patch> = patches.iter().map(crate::hook::undo).collect();
        let _ = crate::hook::write_live(&undo);
        return Err("unloading".into());
    }
    if let Ok(mut g) = PATCHES.lock() {
        *g = patches;
    }
    Ok((n, skipped))
}

/// Restores all item-native around hooks and waits briefly for any in-flight callback to exit before unload.
pub fn unload() {
    UNLOADING.store(true, Release);
    let undo: Vec<crate::hook::Patch> = PATCHES
        .try_lock()
        .map(|p| p.iter().map(crate::hook::undo).collect())
        .unwrap_or_default();
    if !undo.is_empty() && crate::hook::write_live(&undo).is_ok() {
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

    #[test]
    fn only_a_kit_key_in_the_low_half_is_answered_as_its_template() {
        let map = [Pair { key: 0x10, tmpl: 0xA0 }, Pair { key: 0x30, tmpl: 0xB0 }];
        assert_eq!(template_of(&map, 0x10), Some(0xA0));
        assert_eq!(template_of(&map, 0xFFFF_FFFF_0000_0030), Some(0xB0), "the high half is not part of the key");
        assert_eq!(template_of(&map, 0x20), None);
        assert_eq!(with_low(0x1234_5678_0000_0010, 0xA0), 0x1234_5678_0000_00A0);
    }

    #[test]
    fn the_site_table_holds_only_item_natives_once_each() {
        let mut h: Vec<u64> = SITES.iter().map(|s| s.1).collect();
        h.sort_unstable();
        h.dedup();
        assert_eq!(h.len(), SITES.len());
        assert!(SITES.iter().all(|s| s.2 != 0));
    }

    #[test]
    fn the_stub_swaps_calls_and_restores_around_the_handler() {
        let code = crate::hook::around_stub(0x1111, 0x2222, 7, &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28], 0x9000);
        assert_eq!(&code[..2], &[0x53, 0x56]);
        assert!(code.windows(8).any(|w| w == 0x1111u64.to_le_bytes()));
        assert!(code.windows(8).any(|w| w == 0x2222u64.to_le_bytes()));
        assert!(code.windows(8).any(|w| w == 7u64.to_le_bytes()));
        // the call reaches the copied prologue, which jumps back after the patched bytes
        let call = code.windows(4).position(|w| w == [0x48, 0x89, 0xD9, 0xE8]).unwrap() + 3;
        let rel = i32::from_le_bytes(code[call + 1..call + 5].try_into().unwrap());
        let orig = (call as i32 + 5 + rel) as usize;
        assert_eq!(&code[orig..orig + 6], &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28]);
        assert_eq!(&code[orig + 6..orig + 8], &[0xFF, 0x25]);
        assert_eq!(&code[code.len() - 8..], &0x9000u64.to_le_bytes());
    }
}
