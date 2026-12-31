use super::*;

/// The look of a whole outfit (the Outfits category, findings/CR-outfits.md) over `base`: the outfit's pieces, plus the
/// base pieces it does not take the place of. A base piece goes when it is clothing (a catalogued category an outfit does
/// not keep, `outfit_keeps_category`, and not an extension layer), or when an outfit piece holds its slot (the same
/// catalog slot group, `slot_group`; the same game slot "slot:<hex>" for pieces outside the catalog). Hair, face,
/// nails, makeup, tattoos, the bare layers and every piece of unknown category (head, eyes, teeth, body meshes) stay
/// unless the outfit brings its own for that slot, so a look that lists no hair never leaves the copy bald.
/// INFERRED (not run): an outfit of the same model brings body pieces the copy can wear (CR 3). The outfit's pieces are
/// never cut for the COLL_MAX_ITEMS bound; base pieces are, last first.
/// Over our own appearance swap (`OVER_APPEARANCE`, appearance.rs: Lucia wearing Vicki's look) the outfit's Lucia body
/// parts are left out (`cac_core::outfits::over_body`) and so is its hairstyle: the look's body, head, skin and hair stay
/// and only the clothes change (owner 12-11). A hairstyle the owner picks is a preview of its own (`compose_look`), not
/// an outfit card, so it still goes on.
/// Another model than the player's is played (model_swap sets it): its own looks are whole compositions of pieces the
/// player catalog does not file, so an outfit card replaces every base piece it does not name (run 38, Raul: his born
/// pieces were kept under each look, "a combined clipshow"; `outfit_look`).
pub static OWN_MODEL_LOOKS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The edited body wears another character's look through the appearance swap (appearance.rs sets it each tick): an
/// outfit card's own body parts and hairstyle are left out (`outfit_look_for`).
pub static OVER_APPEARANCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A look built for a played (swapped-in) model that lost more than a quarter of its pieces to the game's refusals:
/// not applied (the model's body and skin pieces are among them; run 38 Raul 22 of 40, Mandy parlor the same).
pub fn own_pieces_lost(foreign: bool, asked: u32, refused: u32) -> bool {
    foreign && refused > 0 && refused * 4 > asked
}

pub fn outfit_look(base: &[u32], outfit: &[u32], cat: &mut dyn FnMut(u32) -> Option<String>) -> Composed {
    if crate::outfits_logic::swap().is_some() {
        return outfit_look_over(base, outfit, cat, true, false);
    }
    // a person tried on (not played yet) dresses from that model's own pieces too: the last outfit's go (owner 12-16:
    // kept outfits piled up to 117 pieces and the game dropped the tops)
    let other = OWN_MODEL_LOOKS.load(std::sync::atomic::Ordering::Relaxed) || crate::model_swap::foreign_catalog();
    outfit_look_for(base, outfit, cat, other)
}

/// `outfit_look`; `own_model`: another model than the player's is played (uncatalogued base pieces go).
pub fn outfit_look_for(base: &[u32], outfit: &[u32], cat: &mut dyn FnMut(u32) -> Option<String>, own_model: bool) -> Composed {
    outfit_look_over(base, outfit, cat, own_model, OVER_APPEARANCE.load(std::sync::atomic::Ordering::Relaxed))
}

/// `outfit_look_for`; `over_appearance`: the edited body wears an appearance (its body, head, skin and hair stay).
pub fn outfit_look_over(base: &[u32], outfit: &[u32], cat: &mut dyn FnMut(u32) -> Option<String>, own_model: bool, over_appearance: bool) -> Composed {
    let mut outfit = cac_core::outfits::over_body(over_appearance, outfit);
    if over_appearance {
        outfit.retain(|i| cat(*i).as_deref() != Some(APPEARANCE_KEEPS_CATEGORY));
    }
    let mut look: Vec<u32> = Vec::with_capacity(outfit.len() + 16);
    for &i in &outfit {
        if i != 0 && !look.contains(&i) && !is_whole_look(i) {
            look.push(i);
        }
    }
    look.truncate(COLL_MAX_ITEMS);
    let own = look.len();
    // the slots the outfit fills: catalog slot groups, game slots
    let mut filled: Vec<String> = Vec::new();
    for &i in &look {
        if let Some(c) = cat(i) {
            let key = if c.starts_with("slot:") { Some(c.clone()) } else { slot_group(&c).map(str::to_string) };
            if let Some(k) = key.filter(|k| !filled.contains(k)) {
                filled.push(k);
            }
        }
    }
    let mut replaced = Vec::new();
    for &b in base {
        if b == 0 || look.contains(&b) || replaced.contains(&b) || is_whole_look(b) {
            continue;
        }
        let goes = match cat(b) {
            None => own_model,
            // a piece no catalog lists: clothing by its slot goes as a catalog piece does (a lamp stayed on Jason's
            // shoulder through every other outfit)
            Some(c) if c.starts_with("slot:") => {
                let by_slot = u32::from_str_radix(&c["slot:".len()..], 16).ok().and_then(worn_slot_category);
                own_model || filled.contains(&c) || by_slot.is_some_and(|c| !outfit_keeps_category(c))
            }
            Some(c) => {
                let slot_taken = slot_group(&c).is_some_and(|g| filled.iter().any(|f| f == g));
                let stays = outfit_keeps_category(&c) || cac_core::addon::is_addon_category(&c);
                slot_taken || !stays
            }
        };
        if goes {
            replaced.push(b);
        } else if look.len() < COLL_MAX_ITEMS {
            look.push(b);
        }
    }
    debug_assert!(look.len() >= own);
    look.sort_unstable();
    replaced.sort_unstable();
    Composed { look, replaced, stripped: Vec::new() }
}

/// The catalog category an outfit card does not change over an appearance (its hair stays the look's).
pub const APPEARANCE_KEEPS_CATEGORY: &str = "Hairstyles";

/// Which bare areas a clothing category covers: (upper, lower). Upper = tops, bras and bikini tops, dresses and
/// full-body pieces; lower = pants, shorts, skirts, leggings, underwear, swimwear bottoms, dresses and full-body pieces.
pub fn covers(cat: &str) -> (bool, bool) {
    let full = matches!(cat, "Dresses & Jumpsuits" | "Coveralls & Unitards" | "Outfits & Uniforms" | "Animal Suits" | "Bodysuits & Swimsuits");
    let upper = full || matches!(cat, "T-Shirts & Tops" | "Shirts" | "Hoodies" | "Sweatshirts" | "Jackets & Coats" | "Vests & Gilets" | "Body Armor" | "Bras & Bikini Tops");
    let lower = full || matches!(cat, "Pants" | "Shorts" | "Skirts" | "Leggings" | "Underwear" | "Bikini Bottoms & Leggings");
    (upper, lower)
}

/// The look as drawn (against clipping): extension-managed body layers stay in the base, but while covered by upper
/// or lower clothing, layers flagged by the active add-on's `hide_under_clothes` hook are left out of the drawn list.
/// When no add-on is loaded, the look is unchanged. Returns (shown, hidden), both in look order.
pub fn hide_covered(look: &[u32], cat: &mut dyn FnMut(u32) -> Option<String>) -> (Vec<u32>, Vec<u32>) {
    if !crate::addon_host::is_loaded() {
        return (look.to_vec(), Vec::new());
    }
    let (mut upper, mut lower) = (false, false);
    for &i in look {
        if let Some(c) = cat(i) {
            let (u, l) = covers(&c);
            let (bare_chest, bare_hips) = cac_core::bare::of(i);
            upper |= u && !bare_chest;
            lower |= l && !bare_hips;
        }
    }
    let mut shown = Vec::with_capacity(look.len());
    let mut hidden = Vec::new();
    for &i in look {
        let hide = cat(i).is_some_and(|c| cac_core::addon::is_addon_category(&c))
            && crate::addon_host::hide_under_clothes(i, upper, lower);
        if hide {
            hidden.push(i);
        } else {
            shown.push(i);
        }
    }
    (shown, hidden)
}

/// A takeover pick is on the copy: in the worn list (or its live skin-matched extension child), or (an add-on preset)
/// its look is the one shown.
pub(super) fn pick_on_copy(phase: &TPhase, item: u32, worn: &[u32]) -> bool {
    if is_whole_look(item) {
        matches!(phase, TPhase::Showing { item: i, .. } if *i == item)
    } else {
        worn.contains(&item) || crate::add_items_logic::worn_has_skin_child(worn, item) || crate::add_items_logic::worn_has_added_child(worn, item)
    }
}

/// One composed look.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Composed {
    /// Sorted, no repeats, no zero ids, at most COLL_MAX_ITEMS (the preview always kept).
    pub look: Vec<u32>,
    /// Base items the preview took the place of (same slot group), sorted.
    pub replaced: Vec<u32>,
    /// Base items left off while a tattoo is previewed (its area's cover), sorted; empty when `strip` is false.
    pub stripped: Vec<u32>,
}

/// One-piece garments (a dress, a jumpsuit, coveralls, a bodysuit or swimsuit, a uniform, an animal/fur suit) cover
/// torso and legs.
pub(super) const ONE_PIECE: [&str; 5] = ["Dresses & Jumpsuits", "Coveralls & Unitards", "Bodysuits & Swimsuits", "Outfits & Uniforms", "Animal Suits"];
/// Upper-body garments that occupy the torso slot and clash with each other, with worn bras/bandeaus, and with
/// one-pieces (owner 12-12 r19m-c: 20 T-Shirts & Tops, 5 Shirts, 2 Sweatshirts with hash < 0x28d00594 were dropped
/// by the game against a worn Stretch Bandeau in `Bras & Bikini Tops`).
pub(super) const TOPS: [&str; 4] = ["T-Shirts & Tops", "Shirts", "Hoodies", "Sweatshirts"];
/// Lower-body garments that occupy the legs slot and clash with each other and with one-pieces (owner 12-12 r19m-c:
/// 51 Pants and 13 Skirts with hash < 0xdaf6ac13 were dropped by the game against worn Cuffed Denim Shorts).
pub(super) const BOTTOMS: [&str; 4] = ["Pants", "Shorts", "Skirts", "Leggings"];

/// A preview of `preview` takes `worn` off although they are not one slot: a one-piece over tops, bottoms, bras, or
/// another one-piece; a top over another top, a worn bra/bandeau, or a one-piece; or a bottom over another bottom or a
/// one-piece (owner 12-12 capture run r19m-c: 22/22 dresses, 51/62 pants, 13/16 skirts, 20 tops refused over worn
/// shorts/bandeau, `not_worn_after_reapply`). Note: previewing `Bras & Bikini Tops` over a dress is handled by
/// `tattoo_strip` + `cover_bare` so the dress lands in `stripped` and the copy is never left bottomless.
pub fn body_clash(preview: &str, worn: &str) -> bool {
    let one = |c: &str| ONE_PIECE.contains(&c);
    let top = |c: &str| TOPS.contains(&c);
    let bot = |c: &str| BOTTOMS.contains(&c);
    let bra = |c: &str| c == "Bras & Bikini Tops";
    (one(preview) && (top(worn) || bot(worn) || bra(worn) || one(worn)))
        || (top(preview) && (top(worn) || bra(worn) || one(worn)))
        || (bot(preview) && (bot(worn) || one(worn)))
}

/// The look for one apply: the base (no repeats, no zero ids) with `preview` in place of every base item of the same
/// slot group (`slot_group` of the catalog category `cat` names; a stacking category replaces nothing). With `strip`
/// and a tattoo preview, base items covering the tattoo's area are left off (`tattoo_strip`). A category not known
/// on either side replaces nothing: the game resolves that conflict itself (UNVERIFIED how).
/// Taking a kept piece off (owner 12-13): the pieces it replaced go back on `base`, each only where it replaces
/// nothing now (a piece worn since in its slot stays). Returns those put back.
pub fn put_back(base: &mut Vec<u32>, replaced: &[u32], cat: &mut dyn FnMut(u32) -> Option<String>) -> Vec<u32> {
    let mut put = Vec::new();
    for &r in replaced {
        if r == 0 || base.contains(&r) || is_whole_look(r) {
            continue;
        }
        if compose_look(base, Some(r), false, cat).replaced.is_empty() {
            base.push(r);
            put.push(r);
        }
    }
    put
}

/// Pieces of `look` that lose their game slot to one of `newest` (the title draws one piece per slot, so the older one
/// would silently not draw and the guard would not know). Stacking categories never clash: tattoos, jewellery and a
/// character's own pieces share slot values without replacing each other.
pub(super) fn slot_losers(look: &[u32], newest: &[u32], slot: &mut dyn FnMut(u32) -> Option<u32>, cat: &dyn Fn(u32) -> Option<String>) -> Vec<u32> {
    let stacks = |i: u32| cat(i).is_some_and(|c| STACKING_CATEGORIES.contains(&c.as_str()) || is_tattoo_category(&c));
    let won: Vec<u32> = newest.iter().copied().filter(|n| look.contains(n) && !stacks(*n)).filter_map(|n| slot(n)).collect();
    if won.is_empty() {
        return Vec::new();
    }
    look.iter().copied().filter(|i| !newest.contains(i) && !stacks(*i) && slot(*i).is_some_and(|c| won.contains(&c))).collect()
}
