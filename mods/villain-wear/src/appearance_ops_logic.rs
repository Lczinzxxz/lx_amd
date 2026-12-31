//! Fix Illegal Combination and Remove Kit: the pure part (no game access; host-tested).
//!
//! THIRD-PARTY (method, call shapes): Kerosene v0.14.0-alpha `sdk/vicehook/inc/natives.h` and `src/metaped.cpp` (MIT,
//! Copyright 2026 ACDevkit and the Kerosene contributors; see NOTICE.md): `_0xD91AA37E72B91618 (Ped, item)` takes one
//! item off (`removePiece`, metaped.cpp:755) and `_0x115D54F1C14FDA93 (Ped) -> BOOL` is the game's own removal of its
//! six restricted outfit categories (metaped.cpp:14, natives.h:8554). Names and the (Ped, kit) wording from VISE's
//! vi-natives (`_REMOVE_OUTFIT_KIT_FROM_PED`, `_REMOVE_PED_RESTRICTED_OUTFIT_ITEMS`).

/// `_REMOVE_OUTFIT_KIT_FROM_PED` (Ped, Hash) -> void.
pub const REMOVE_OUTFIT_KIT_FROM_PED: u64 = 0xD91A_A37E_72B9_1618;
/// `_REMOVE_PED_RESTRICTED_OUTFIT_ITEMS` (Ped) -> BOOL.
pub const REMOVE_PED_RESTRICTED_OUTFIT_ITEMS: u64 = 0x115D_54F1_C14F_DA93;
/// Most pieces one Remove Kit takes off.
pub const MAX_KITS: usize = 16;

/// The pieces Remove Kit takes off: the ones removed in the menu, once each, never 0.
pub fn kits(removed: &[u32]) -> Vec<u32> {
    let mut v: Vec<u32> = Vec::new();
    for &i in removed {
        if i != 0 && !v.contains(&i) && v.len() < MAX_KITS {
            v.push(i);
        }
    }
    v
}

/// The notice after Remove Kit (one short sentence).
pub fn kit_notice(asked: usize, taken: usize) -> String {
    match (asked, taken) {
        (0, _) => "Remove a piece in the menu first.".into(),
        (_, 0) => "The game did not take the pieces off.".into(),
        (_, 1) => "Took 1 piece off.".into(),
        (_, n) => format!("Took {n} pieces off."),
    }
}

/// The notice after Fix Illegal Combination (`ok`: the game's answer, None when the call did not run).
pub fn fix_notice(ok: Option<bool>) -> &'static str {
    match ok {
        Some(true) => "Restricted pieces taken off.",
        Some(false) => "The game found no one to fix.",
        None => "The game did not run the fix.",
    }
}

/// Items worn before the fix and not after it, in the order they were worn.
pub fn came_off(before: &[u32], after: &[u32]) -> Vec<u32> {
    before.iter().copied().filter(|i| *i != 0 && !after.contains(i)).collect()
}

/// The notice after Fix Illegal Combination when the worn list was read again: what came off (`after` None: the
/// re-read failed, the game's answer alone speaks).
pub fn fix_report(ok: Option<bool>, off: Option<&[u32]>) -> String {
    match (ok, off) {
        (Some(true), Some([])) => "The game took nothing off.".into(),
        (Some(true), Some([_])) => "Took 1 restricted piece off.".into(),
        (Some(true), Some(o)) => format!("Took {} restricted pieces off.", o.len()),
        _ => fix_notice(ok).into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kits_are_unique_nonzero_and_capped() {
        assert_eq!(kits(&[5, 0, 5, 7]), vec![5, 7]);
        let many: Vec<u32> = (1..100).collect();
        assert_eq!(kits(&many).len(), MAX_KITS);
        assert!(kits(&[]).is_empty());
    }

    #[test]
    fn notices() {
        assert_eq!(kit_notice(0, 0), "Remove a piece in the menu first.");
        assert_eq!(kit_notice(3, 0), "The game did not take the pieces off.");
        assert_eq!(kit_notice(1, 1), "Took 1 piece off.");
        assert_eq!(kit_notice(4, 3), "Took 3 pieces off.");
        assert_eq!(fix_notice(Some(true)), "Restricted pieces taken off.");
        assert_eq!(fix_notice(None), "The game did not run the fix.");
    }

    #[test]
    fn fix_reports_what_came_off() {
        assert_eq!(came_off(&[1, 2, 3, 0], &[2]), vec![1, 3]);
        assert!(came_off(&[1, 2], &[2, 1, 9]).is_empty());
        assert_eq!(fix_report(Some(true), Some(&[])), "The game took nothing off.");
        assert_eq!(fix_report(Some(true), Some(&[4])), "Took 1 restricted piece off.");
        assert_eq!(fix_report(Some(true), Some(&[4, 5])), "Took 2 restricted pieces off.");
        assert_eq!(fix_report(Some(true), None), "Restricted pieces taken off.");
        assert_eq!(fix_report(Some(false), Some(&[4])), "The game found no one to fix.");
        assert_eq!(fix_report(None, None), "The game did not run the fix.");
    }
}
