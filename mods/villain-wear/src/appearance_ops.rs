//! Fix Illegal Combination and Remove Kit on the played lead (Character screen buttons; pure part
//! `appearance_ops_logic.rs`, Kerosene credit there). Both go through the game's own script natives on the script
//! thread (VISE), as Kerosene does; nothing is written to the title's memory. Windows and Linux share all of it.
//!
//! - Remove Kit: the pieces removed in the menu since the last Wear (`undress::removed_now`) come off the live
//!   character at once with `_REMOVE_OUTFIT_KIT_FROM_PED`, the call Kerosene's `removePiece` makes with an item hash.
//! - Fix Illegal Combination: `_REMOVE_PED_RESTRICTED_OUTFIT_ITEMS` takes off the pieces of the game's six restricted
//!   outfit categories. VISE's docs say the removal itself was never seen on a ped, and for Jason and Lucia it edits
//!   the stored outfit: UNVERIFIED in the title.

use std::sync::atomic::{AtomicU8, Ordering::*};

use crate::appearance_ops_logic as al;

const FIX: u8 = 1;
const KIT: u8 = 2;
static ASK: AtomicU8 = AtomicU8::new(0);

fn say(s: &str, good: bool) {
    crate::player_wear::note(s, good);
}

/// UI thread: Fix Illegal Combination asked.
pub fn ask_fix() {
    ASK.fetch_or(FIX, Release);
}

/// UI thread: Remove Kit asked.
pub fn ask_kit() {
    ASK.fetch_or(KIT, Release);
}

/// Script thread, every tick.
pub fn tick() {
    if ASK.load(Acquire) == 0 {
        return;
    }
    let ask = ASK.swap(0, AcqRel);
    // no player yet: answer now, a press that waited unseen would fire minutes later
    let Some(me) = crate::preview_copy::player() else {
        say("No player character right now.", false);
        return;
    };
    // Resolve the edited lead's ped (Me or Partner); reject non-lead NPC targets.
    let target_ped = match crate::target::status().kind {
        Some(crate::target::Kind::Partner) => match crate::target::resolve_partner(me) {
            Ok(p) => p.ped,
            Err(why) => {
                say(&format!("Other lead unavailable ({why})."), false);
                return;
            }
        },
        None | Some(crate::target::Kind::Me) => me,
        Some(_) => {
            say("Only for Jason or Lucia.", false);
            return;
        }
    };
    if let Some(why) = crate::player_wear::blocked(me) {
        crate::log(&format!("appearance ops: not now ({why})"));
        say("Not now: the game is busy.", false);
        return;
    }
    if ask & KIT != 0 {
        let kits = al::kits(&crate::undress::removed_now());
        let taken = kits
            .iter()
            .filter(|&&k| crate::guard::guarded(|| crate::vise_link::invoke(al::REMOVE_OUTFIT_KIT_FROM_PED, &[target_ped.0, target_ped.1, u64::from(k)])).ok().flatten().is_some())
            .count();
        if taken > 0 {
            let lead = usize::from(crate::controls::active_lead_gender() == cac_core::Gender::Male);
            let _ = crate::dress_gate::release(lead, &kits);
        }
        crate::log(&format!("appearance ops: remove kit asked={} taken={taken}", kits.len()));
        say(&al::kit_notice(kits.len(), taken), taken > 0);
    }
    if ask & FIX != 0 {
        // a restore point first: the game's removal edits the stored outfit and was never seen on a ped (UNVERIFIED),
        // so the look before it must be recoverable (Kerosene failsafe beforeChange, same as Take Off Everything)
        crate::restore_points::snapshot(crate::controls::active_lead_gender());
        let worn = |p| crate::player_wear::capture(p).ok().map(|v| v.iter().map(|x| x.0).collect::<Vec<u32>>());
        let before = worn(target_ped);
        let r = crate::guard::guarded(|| crate::vise_link::invoke(al::REMOVE_PED_RESTRICTED_OUTFIT_ITEMS, &[target_ped.0, target_ped.1])).ok().flatten();
        let ok = r.map(|r| (r[0] & 1) != 0);
        // read the worn list back: what came off is what the title says now, not the answer of the call
        let off = match (before, worn(target_ped)) {
            (Some(b), Some(a)) => Some(al::came_off(&b, &a)),
            _ => None,
        };
        crate::log(&format!("appearance ops: fix illegal combination -> {ok:?}, came off {:?}", off.as_ref().map(|o| o.iter().map(|i| format!("{i:08x}")).collect::<Vec<_>>())));
        say(&al::fix_report(ok, off.as_deref()), ok == Some(true));
    }
}
