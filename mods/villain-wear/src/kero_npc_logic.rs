//! Pure rules for Copy Nearest NPC, Dress Like Me, Saved NPCs and Match Body. The game side is `kero_npc.rs`.
//!
//! THIRD-PARTY: the features and their wording follow Kerosene 0.14.0-alpha (MIT, Copyright 2026 ACDevkit and the
//! Kerosene contributors): peds.cpp (Copy Nearest NPC, Dress Like Me, Saved NPCs) and wearlook.cpp (Match Body, Keep
//! It On). Nothing here ever refuses a look: a filter that would leave nothing is dropped and the look goes on whole.

use crate::probe_logic::keep_body;
use cac_core::Gender;

/// The longest a request waits for the menu's target to be ready (the person standing, or the lead's edit target).
pub const WAIT_MS: u64 = 6_000;

/// What the menu asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// The lead wears the nearest person's outfit.
    CopyNearest,
    /// The nearest person wears the lead's outfit.
    DressLikeMe,
    /// The nearest person's (or the last copied) look goes into the saved looks.
    SaveNearest,
    /// A saved NPC look: its person is made in front of the lead, dressed in it and kept.
    SpawnSaved,
    /// The person the menu has as its target wears a chosen saved look.
    DressTarget,
}

/// The target a saved look can be put on: a person (nearest or made), not one of the leads.
pub fn dress_target_of(current: Option<crate::target_logic::Kind>) -> Option<crate::target_logic::Kind> {
    current.filter(|k| k.is_npc())
}

/// How a saved NPC look names its person's model: the key as 16 hex digits (the look's model line).
pub fn model_text(key: u64) -> String {
    format!("{key:#018x}")
}

/// The model key a saved look names: `0x` and hex digits only. Anything else (a model name) is not a key.
pub fn model_key_of(text: &str) -> Option<u64> {
    let hex = text.trim().strip_prefix("0x")?;
    if hex.is_empty() || hex.len() > 16 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(hex, 16).ok().filter(|k| *k != 0)
}

/// The lead a copied look goes on. Match Body on: a woman's look on Lucia, a man's on Jason. Off, or the person's
/// body unknown: the played lead, and the existing cross-body fit does the rest.
pub fn lead_for(played: Gender, npc_female: Option<bool>, match_body: bool) -> Gender {
    match (match_body, npc_female) {
        (true, Some(true)) if played != Gender::Any => Gender::Female,
        (true, Some(false)) if played != Gender::Any => Gender::Male,
        _ => played,
    }
}

/// The body parts of a lead (its skin, head, hands): Lucia's list, or Jason's four.
pub fn body_parts(lead: Gender) -> &'static [u32] {
    match lead {
        Gender::Male => &crate::appearance_logic::JASON_BODY,
        _ => &cac_core::outfits::LUCIA_BODY,
    }
}

/// A person's worn pairs made into a look for `lead`: empty items dropped, another body's own pieces (`is_anatomy`
/// and not in `own`) dropped, and the lead's own body parts from `own_worn` put back when none is left (keep_body).
/// Variants follow their items. A look the filters would empty is returned unfiltered (never a hard block).
pub fn copy_look(pairs: &[(u32, u32)], lead: Gender, own: &[u32], own_worn: &[u32], is_anatomy: &dyn Fn(u32) -> bool) -> (Vec<u32>, Vec<(u32, u32)>) {
    let mut items: Vec<u32> = Vec::new();
    for (i, _) in pairs {
        if *i != 0 && !items.contains(i) {
            items.push(*i);
        }
    }
    let all = items.clone();
    items.retain(|i| !is_anatomy(*i) || own.contains(i));
    if items.is_empty() {
        items = all;
    }
    keep_body(&mut items, body_parts(lead), &[own_worn]);
    let vars = pairs
        .iter()
        .copied()
        .filter(|(i, v)| items.contains(i) && *v != 0 && *v != crate::probe_logic::DEFAULT_PACK)
        .collect();
    (items, vars)
}

/// What Dress Like Me puts on a person: the lead's pieces without the lead's own body parts (`is_anatomy`), plus the
/// person's own body parts from `npc_worn`, so they keep their face and skin. Returns (items, vars, the person's own
/// body parts). A look the filter would empty goes on whole (never a hard block).
pub fn dress_look(pairs: &[(u32, u32)], npc_worn: &[u32], is_anatomy: &dyn Fn(u32) -> bool) -> (Vec<u32>, Vec<(u32, u32)>, Vec<u32>) {
    let mut items: Vec<u32> = Vec::new();
    for (i, _) in pairs {
        if *i != 0 && !items.contains(i) {
            items.push(*i);
        }
    }
    let all = items.clone();
    items.retain(|i| !is_anatomy(*i));
    if items.is_empty() {
        items = all;
    }
    let mine: Vec<u32> = npc_worn.iter().copied().filter(|i| *i != 0 && is_anatomy(*i)).collect();
    for i in &mine {
        if !items.contains(i) {
            items.push(*i);
        }
    }
    let vars = pairs.iter().copied().filter(|(i, v)| items.contains(i) && *v != 0 && *v != crate::probe_logic::DEFAULT_PACK).collect();
    (items, vars, mine)
}

/// Where a request stands: waiting for the target, ready to go, or given up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Wait,
    Go,
    GiveUp,
}

pub fn step(ready: bool, since_ms: u64, now_ms: u64) -> Step {
    if ready {
        Step::Go
    } else if now_ms.saturating_sub(since_ms) > WAIT_MS {
        Step::GiveUp
    } else {
        Step::Wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_person_can_be_dressed_in_a_saved_look() {
        use crate::target_logic::Kind;
        assert_eq!(dress_target_of(Some(Kind::Nearest)), Some(Kind::Nearest));
        assert_eq!(dress_target_of(Some(Kind::Create(7))), Some(Kind::Create(7)));
        assert_eq!(dress_target_of(Some(Kind::Me)), None);
        assert_eq!(dress_target_of(Some(Kind::Partner)), None);
        assert_eq!(dress_target_of(None), None);
    }
    use cac_core::outfits::LUCIA_BODY;

    #[test]
    fn a_saved_person_names_its_model_as_hex_and_reads_it_back() {
        let k = 0x6B13_B6B4_3F95_9856;
        assert_eq!(model_text(k), "0x6b13b6b43f959856");
        assert_eq!(model_key_of(&model_text(k)), Some(k));
        assert_eq!(model_key_of("0x1"), Some(1));
        for bad in ["", "cs_vicki", "0x", "0x0", "0xzz", "0x11111111111111111", "6b13"] {
            assert_eq!(model_key_of(bad), None, "{bad}");
        }
    }

    #[test]
    fn match_body_picks_the_lead_of_the_looks_body() {
        assert_eq!(lead_for(Gender::Female, Some(false), true), Gender::Male);
        assert_eq!(lead_for(Gender::Male, Some(true), true), Gender::Female);
        assert_eq!(lead_for(Gender::Female, Some(false), false), Gender::Female);
        assert_eq!(lead_for(Gender::Male, None, true), Gender::Male);
    }

    #[test]
    fn foreign_anatomy_goes_and_lucia_keeps_her_body() {
        let skin = 0x1111;
        let pairs = [(skin, 0), (0x20, 0x77), (0x30, 0), (0, 0)];
        let (items, vars) = copy_look(&pairs, Gender::Female, &[], &[LUCIA_BODY[0], 0x99], &|i| i == skin);
        assert!(!items.contains(&skin) && items.contains(&0x20) && items.contains(&0x30));
        assert!(items.contains(&LUCIA_BODY[0]) && !items.contains(&0x99));
        assert_eq!(vars, vec![(0x20, 0x77)]);
    }

    #[test]
    fn a_look_the_filter_would_empty_goes_on_whole() {
        let (items, _) = copy_look(&[(5, 0), (6, 0)], Gender::Male, &[], &[], &|_| true);
        assert_eq!(items, vec![5, 6]);
    }

    #[test]
    fn own_anatomy_stays() {
        let (items, _) = copy_look(&[(5, 0), (6, 0)], Gender::Male, &[5], &[], &|i| i == 5);
        assert_eq!(items, vec![5, 6]);
    }

    #[test]
    fn dress_like_me_keeps_the_persons_body() {
        let (lucia_skin, npc_skin) = (0x1111, 0x2222);
        let anatomy = |i: u32| i == lucia_skin || i == npc_skin;
        let (items, vars, mine) = dress_look(&[(lucia_skin, 0), (0x20, 0x55), (0, 0)], &[npc_skin, 0x40], &anatomy);
        assert!(!items.contains(&lucia_skin) && items.contains(&0x20) && items.contains(&npc_skin) && !items.contains(&0x40));
        assert_eq!((vars, mine), (vec![(0x20, 0x55)], vec![npc_skin]));
    }

    #[test]
    fn a_request_gives_up_after_the_wait() {
        assert_eq!(step(false, 100, 200), Step::Wait);
        assert_eq!(step(true, 100, 200), Step::Go);
        assert_eq!(step(false, 100, 100 + WAIT_MS + 1), Step::GiveUp);
    }
}
