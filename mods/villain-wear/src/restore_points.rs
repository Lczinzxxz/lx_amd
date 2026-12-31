//! Failsafe restore points, Restore Character and hold-saves for the played lead's whole look. The ring, the slots and
//! the hold timer are `cac_core::restore_points` (host-tested); this is the live side, shared by the Linux and Windows
//! builds. A restore point is taken just before a look is put on (`saved_looks::queue_apply_when_ready`) and before the
//! appearance swap changes it, from what the player wears now (`player_wear::published_pairs`, the same capture as the
//! quick outfit). Keys (villain-wear-render.txt, `cac_core::hotkey_cfg`): active only while the studio is open;
//! `restore_key` (End) puts back the newest automatic point, Shift + it the newest hold-save, Ctrl + it the pinned
//! first look; `hold_save_key` (Insert) held about a second saves the look to a hold-save slot. Books live in
//! villain-wear-restore-<lead>.txt, new files that no other save touches.
//!
//! THIRD-PARTY: the idea (keep the last good look, put it back on demand) is Kerosene's failsafe restore, v0.14.0-alpha
//! (MIT, Copyright 2026 ACDevkit and the Kerosene contributors). See NOTICE.md.

use std::sync::Mutex;

use cac_core::restore_points::{self as rp, HoldTimer};
use cac_core::store::SlotBook;
use cac_core::Gender;

use crate::input::hooks;

/// `queue_apply_when_ready`'s reason for a restore: no restore point is taken for it.
pub const WHY_RESTORE: &str = "restore_point";

struct State {
    books: [Option<SlotBook>; 2],
    hold: HoldTimer,
    restore_down: bool,
}

static STATE: Mutex<State> = Mutex::new(State { books: [None, None], hold: HoldTimer::new(), restore_down: false });

fn idx(lead: Gender) -> usize {
    usize::from(lead == Gender::Male)
}

fn book<'a>(s: &'a mut State, lead: Gender) -> &'a mut SlotBook {
    s.books[idx(lead)].get_or_insert_with(|| crate::saved_looks::load_restore_book(lead))
}

/// The look worn now, read from the live ped first (clothes and appearance pieces: a restore point needs the head to
/// be a whole look); the menu's published base only when that read gives nothing (Modmee orig.inc:39-46).
/// GUESS: the live outfit collection may hold the head only in the appearance copy, hence both are read.
pub(crate) fn live_pieces() -> Option<Vec<cac_core::Piece>> {
    // natives run on the script turn only; a menu click (UI thread) falls back to the published base
    if !crate::script_host::on_script_turn() {
        return None;
    }
    let me = crate::preview_copy::player()?;
    let mut pairs = crate::player_wear::capture(me).ok()?;
    pairs.extend(crate::player_wear::capture_appearance(me).unwrap_or_default());
    pairs.sort_unstable();
    pairs.dedup_by_key(|p| p.0);
    (!pairs.is_empty()).then(|| pairs.into_iter().map(|(item, var)| cac_core::Piece { item, pack: if var == 0 { cac_core::DEFAULT_PACK } else { var } }).collect())
}

fn capture(lead: Gender) -> Option<cac_core::Appearance> {
    let pieces = live_pieces().or_else(|| crate::player_wear::published_pairs().filter(|p| !p.is_empty()))?;
    let cw = crate::saved_looks::current_colourways();
    let mat = crate::saved_looks::current_mat_overrides();
    Some(crate::saved_looks::capture_live_appearance(lead, &pieces, &cw, &mat))
}

/// Takes an automatic restore point of `lead`'s look as worn now, if it is a good one that differs from the newest.
pub fn snapshot(lead: Gender) {
    let Some(look) = capture(lead) else { return };
    let Ok(mut s) = STATE.lock() else { return };
    let b = book(&mut s, lead);
    if rp::push_auto(b, &look) {
        let b = b.clone();
        match crate::saved_looks::save_restore_book(lead, &b) {
            Ok(()) => crate::log(&format!("restore_points: point taken for {lead:?} ({} pieces)", look.outfit.len())),
            Err(e) => crate::log(&format!("restore_points: not written ({e})")),
        }
    }
}

/// Restore Character: puts back the newest automatic restore point (`hold`: the newest hold-save).
pub fn restore(lead: Gender, hold: bool) -> Result<(), String> {
    let look = {
        let mut s = STATE.lock().map_err(|_| "restore points busy".to_string())?;
        rp::newest(book(&mut s, lead), hold).cloned()
    };
    let look = look.ok_or_else(|| if hold { "no hold-save yet" } else { "no restore point yet" }.to_string())?;
    crate::saved_looks::put_on_look(lead, look, WHY_RESTORE)
}

/// Restore Character, the first look: puts back the pinned original point.
pub fn restore_original(lead: Gender) -> Result<(), String> {
    let look = {
        let mut s = STATE.lock().map_err(|_| "restore points busy".to_string())?;
        rp::original(book(&mut s, lead)).cloned()
    };
    let look = look.ok_or_else(|| "no original look kept yet".to_string())?;
    crate::saved_looks::put_on_look(lead, look, WHY_RESTORE)
}

/// Saves the look as worn now to a hold-save slot.
pub fn hold_save(lead: Gender) -> Result<String, String> {
    let look = capture(lead).ok_or_else(|| "character look is not ready yet".to_string())?;
    let mut s = STATE.lock().map_err(|_| "restore points busy".to_string())?;
    let b = book(&mut s, lead);
    let name = rp::hold_save(b, &look).ok_or_else(|| "nothing worn to save".to_string())?;
    let b = b.clone();
    crate::saved_looks::save_restore_book(lead, &b)?;
    Ok(name)
}

fn step_keys(s: &mut State, now: u64, studio_open: bool, restore_down: bool, hold_down: bool) -> (bool, bool) {
    if !studio_open {
        s.restore_down = restore_down;
        s.hold.step(now, false);
        return (false, false);
    }
    let edge = restore_down && !s.restore_down;
    s.restore_down = restore_down;
    (edge, s.hold.step(now, hold_down))
}

/// Script thread, every tick: reads the keys and acts on them (only while the studio is open).
pub fn tick() {
    let now = crate::preview_copy::now_ms();
    let keys = crate::key_binds::hotkeys();
    // a key pressed for the Settings page's rebinding restores and saves nothing
    if cac_core::hotkey_cfg::capturing() {
        return;
    }
    let open = hooks::studio_open();
    let (restore_down, hold_down) = (hooks::real_key_down(keys.restore_key), hooks::real_key_down(keys.hold_save_key));
    let (restore_edge, hold_fire) = {
        let Ok(mut s) = STATE.lock() else { return };
        step_keys(&mut s, now, open, restore_down, hold_down)
    };
    if !restore_edge && !hold_fire {
        return;
    }
    let lead = crate::controls::active_lead_gender();
    if restore_edge {
        let shift = hooks::real_key_down(0x10);
        // Ctrl + the key: the pinned first look (VK_CONTROL)
        let ctrl = hooks::real_key_down(0x11);
        let res = if ctrl { restore_original(lead) } else { restore(lead, shift) };
        match res {
            Ok(()) => crate::log(&format!("restore_points: Restore Character ({})", if ctrl { "original look" } else if shift { "hold-save" } else { "restore point" })),
            Err(e) => crate::log(&format!("restore_points: Restore Character refused ({e})")),
        }
    }
    if hold_fire {
        match hold_save(lead) {
            Ok(n) => crate::log(&format!("restore_points: hold-save {n}")),
            Err(e) => crate::log(&format!("restore_points: hold-save refused ({e})")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        State { books: [None, None], hold: HoldTimer::new(), restore_down: false }
    }

    #[test]
    fn restore_and_hold_save_only_fire_while_studio_is_open() {
        let mut s = state();
        // Closed studio: End press and prolonged Insert hold both do nothing.
        assert_eq!(step_keys(&mut s, 0, false, true, true), (false, false));
        assert_eq!(step_keys(&mut s, 2_000, false, true, true), (false, false));
        // Opening studio while End is already held does not fire a spurious restore edge.
        assert_eq!(step_keys(&mut s, 2_100, true, true, false), (false, false));
        // Release then press End while studio is open fires once.
        assert_eq!(step_keys(&mut s, 2_200, true, false, false), (false, false));
        assert_eq!(step_keys(&mut s, 2_300, true, true, false), (true, false));
        assert_eq!(step_keys(&mut s, 2_400, true, true, false), (false, false));
        // Closing studio mid-hold resets the Insert hold timer; a full hold while open fires.
        assert_eq!(step_keys(&mut s, 3_000, true, false, true), (false, false));
        assert_eq!(step_keys(&mut s, 3_500, false, false, true), (false, false));
        assert_eq!(step_keys(&mut s, 3_600, true, false, true), (false, false));
        assert_eq!(step_keys(&mut s, 4_200, true, false, true), (false, false));
        assert_eq!(step_keys(&mut s, 4_700, true, false, true), (false, true));
    }
}
