use super::*;

/// Catalog categories whose items stack: a preview or keep of one never replaces another of the same category
/// (several tattoos, earrings, rings, bracelets, chains, makeup layers, nails worn at once). "Other" and
/// "Other (grooming)" are mixed bags (INFERRED: no conflict known). Watches are single (one wrist piece).
/// "People's Pieces" stack too (12-13): one previewed piece of a character's own must not take every other body piece
/// of that character off (they share the category, not a slot).
pub const STACKING_CATEGORIES: [&str; 9] = [
    "Tattoos",
    "Piercings & Earrings",
    "Rings",
    "Bracelets",
    "Necklaces & Chains",
    "Makeup",
    "Other",
    "Other (grooming)",
    PEOPLES_PIECES,
];

/// A tattoo category: "Tattoos" or a placed "<Area> Tattoos" (core `Catalog::set_tattoo_zones`).
pub fn is_tattoo_category(cat: &str) -> bool {
    cat == "Tattoos" || cat.ends_with(" Tattoos")
}

/// What a category replaces: the slot group key, or None when the category stacks (`STACKING_CATEGORIES`, every
/// tattoo area). Head group: Masks, Hats & Caps, Helmets and Glasses replace one another (owner run 12: a kept mask
/// made the kept hat drop; masks would not show over hats).
/// Every other category replaces its own category (a second T-shirt, pants, shoes or hairstyle stayed drawn beside the
/// player's in run 11).
pub fn slot_group(cat: &str) -> Option<&str> {
    if is_tattoo_category(cat) || STACKING_CATEGORIES.contains(&cat) {
        return None;
    }
    Some(match cat {
        "Masks" | "Hats & Caps" | "Helmets" | "Glasses" => "head:gear",
        "Brows" | "Eyebrows" => "face:brows",
        "Nails" | "Fingernails" => "nails:finger",
        "Toenails" => "nails:toe",
        // tails are one place, shared by the animal suits that have their own tail (owner 12-11: "two tails")
        c => cac_core::catalog::shared_place(c),
    })
}

/// Torso, back and arm cover: stripped from the look while a tattoo of those areas is previewed.
pub const TATTOO_STRIP_TOP: [&str; 12] = [
    "T-Shirts & Tops",
    "Shirts",
    "Hoodies",
    "Sweatshirts",
    "Jackets & Coats",
    "Vests & Gilets",
    "Body Armor",
    "Dresses & Jumpsuits",
    "Coveralls & Unitards",
    "Outfits & Uniforms", "Animal Suits",
    "Bodysuits & Swimsuits",
];
/// Mandy's bikini set + Bun & Asymmetrical Side Fringe (owner 12-13: Tattoos tab and Parlor capture look).
pub const PARLOR_BRA: u32 = 0x191c_995c;
/// Tied-up hairstyle for parlor mode (Bun & Asymmetrical Side Fringe, keeps neck and upper back clear).
pub const PARLOR_UPDO: u32 = 0x07f3_877b;
/// Parlor mode (owner 12-11: "the change should just happen while in the tattoo tab, not once per draw"): while the
/// Tattoos tab is open, or the card capture works through its tattoo block, every look shown on the copy (its base and
/// each tattoo preview) is the parlor's: down to underwear (`TATTOO_STRIP_ALL`) and, for a woman, the parlor's bra
/// when she wears none and the up-do in place of her hairstyle. Set by the overlay (tab) and the card capture; the
/// takeover re-shows the current look once when it changes. The base (Keep, Undo, Wear) is never changed by it.
pub static PARLOR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The overlay's half of `PARLOR` (the Tattoos tab open) and the card capture's (its tattoo block).
pub static PARLOR_TAB: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static PARLOR_CAPTURE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// True while card capture frames ears, neck, or upper back: swaps loose female hair to `PARLOR_UPDO` (keeping
/// custom hair tint) on both the base shot and each earring/tattoo shot so hair never hides the item (owner 12-14).
pub static CAPTURE_UPDO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn capture_updo_on() -> bool {
    CAPTURE_UPDO.load(std::sync::atomic::Ordering::Relaxed)
}

/// True while card capture frames lower-body garments (`legs` / `hips` / `pelvis_close`): strips male upper-body
/// clothing on both the base shot and each item shot so a shirt never hides Jason's pants, shorts, or underwear.
pub static CAPTURE_SHIRTLESS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn capture_shirtless_on() -> bool {
    CAPTURE_SHIRTLESS.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn parlor_on() -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    PARLOR.load(Relaxed) || PARLOR_TAB.load(Relaxed) || PARLOR_CAPTURE.load(Relaxed)
}

/// External add-on tab strip mode: while an add-on tab is open, strip categories requested by the add-on
/// from the shown look without changing `base`, so clothes redraw on top when leaving the tab.
pub static ADDON_TAB: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// True while the Hair, Eyes, or Face tab is open: temporarily hides worn masks on the preview copy without altering base.
pub static MASK_HIDE_TAB: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The look shown is posted again whole: two combined items (`takeover_core`), or Mandy's bikini became known for the
/// Tattoos tab (`pack_hold`).
pub static MAT_OVERRIDE_DIRTY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn addon_tab_on() -> bool {
    ADDON_TAB.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn mask_hide_tab_on() -> bool {
    MASK_HIDE_TAB.load(std::sync::atomic::Ordering::Relaxed)
}

/// Temporarily hides worn masks (category `"Masks"` or mask slot `7505ef42`) while on Hair, Eyes, or Face tabs.
pub fn mask_hide_look(c: &mut Composed, cat: &mut dyn FnMut(u32) -> Option<String>) {
    let mut keep = Vec::with_capacity(c.look.len());
    for &i in &c.look {
        let is_mask = cat(i).is_some_and(|k| k == "Masks" || k.contains("7505ef42"));
        if is_mask {
            c.stripped.push(i);
        } else {
            keep.push(i);
        }
    }
    c.look = keep;
    c.stripped.sort_unstable();
    c.stripped.dedup();
}

/// A shown look while an external add-on tab is open: categories the add-on marks for stripping come off into
/// `stripped` (plus any hidden IDs registered by the add-on). `base` is untouched, so leaving the tab redraws clothes.
pub fn addon_tab_look(c: &mut Composed, cat: &mut dyn FnMut(u32) -> Option<String>) {
    let hidden = cac_core::addon::hidden_strip_ids();
    let mut keep = Vec::with_capacity(c.look.len());
    for &i in &c.look {
        let strip_it = hidden.contains(&i)
            || cat(i).is_some_and(|k| cac_core::addon::tab_strip_cat(&k));
        if strip_it {
            c.stripped.push(i);
        } else {
            keep.push(i);
        }
    }
    keep.sort_unstable();
    keep.dedup();
    c.look = keep;
    c.stripped.sort_unstable();
    c.stripped.dedup();
}

/// A shown look in parlor mode: the pieces of `TATTOO_STRIP_ALL` off (into `stripped`); for a woman (`female`) the
/// parlor's bra when no bra or bikini top is on, and `PARLOR_UPDO` in place of her hairstyles. Sorted, no repeats.
/// `clear_tattoos` (the capture's tattoo block, owner 12-11: "remove all tattoos from the model first"): every tattoo
/// item but `preview` comes off too, so a card shows only its own tattoo.
pub fn parlor_look(c: &mut Composed, female: bool, clear_tattoos: bool, preview: Option<u32>, cat: &mut dyn FnMut(u32) -> Option<String>) {
    let mut keep = Vec::with_capacity(c.look.len());
    let mut hair = false;
    let mut has_top = false;
    let mut has_bottom = false;
    for &i in &c.look {
        let k = cat(i);
        let kc = k.as_deref().unwrap_or("");
        let strip_under = female && matches!(kc, "Underwear" | "Bras & Bikini Tops") && i != PARLOR_BRA && i != PARLOR_BRIEF_F;
        if TATTOO_STRIP_ALL.contains(&kc) || strip_under || (female && kc == "Hairstyles" && i != PARLOR_UPDO) || (clear_tattoos && is_tattoo_category(kc) && Some(i) != preview) {
            hair |= kc == "Hairstyles";
            c.stripped.push(i);
        } else {
            has_top |= i == PARLOR_BRA;
            has_bottom |= i == PARLOR_BRIEF_F;
            keep.push(i);
        }
    }
    if female {
        if !has_top {
            keep.push(PARLOR_BRA);
        }
        if !has_bottom {
            keep.push(PARLOR_BRIEF_F);
        }
        if hair || !keep.contains(&PARLOR_UPDO) {
            keep.push(PARLOR_UPDO);
        }
    }
    keep.sort_unstable();
    keep.dedup();
    c.look = keep;
    c.stripped.sort_unstable();
    c.stripped.dedup();
}

/// The catalog category a strip gives a piece the catalog does not know (or knows only as "People's Pieces"), by its
/// worn slot (item def +0x54,
/// Menyoo wardrobe cat_hash): head gear, face and hand pieces (run 38, 12-11: "it also isn't removing mask").
/// A piece's category for a strip: the catalog's, but a piece the catalog does not know or knows only as one of
/// "People's Pieces" goes by its worn slot (`worn_slot_category`, asked of the dress link once, then remembered in
/// `seen`); a slot with no clothing category keeps the catalog's.
pub(super) fn strip_category(i: u32, catalog: Option<&CategoryFn>, seen: &mut Vec<(u32, String)>, slot_seen: &[(u32, String)], mtype: u8, dress: &mut dyn DressLink) -> Option<String> {
    let cat = catalog.and_then(|f| f(i));
    if cat.as_deref().is_some_and(|c| c != PEOPLES_PIECES) {
        return cat;
    }
    let known = seen.iter().chain(slot_seen.iter()).find(|(x, _)| *x == i).map(|(_, c)| c.clone());
    let slot = known.or_else(|| {
        let c = format!("slot:{:x}", dress.category(mtype, i)?);
        seen.push((i, c.clone()));
        Some(c)
    });
    slot.and_then(|c| c.strip_prefix("slot:").and_then(|h| u32::from_str_radix(h, 16).ok())).and_then(worn_slot_category).map(str::to_string).or(cat)
}
