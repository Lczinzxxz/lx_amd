use super::*;

pub fn compose_look(base: &[u32], preview: Option<u32>, strip: bool, cat: &mut dyn FnMut(u32) -> Option<String>) -> Composed {
    compose_look_with(base, preview, strip, cat, &|new, worn| crate::catalog().is_some_and(|c| c.tattoo_covers(new, worn)))
}

/// `covers(new, worn)`: whether tattoo `new` lies over tattoo `worn`, which then comes off.
pub(super) fn compose_look_with(base: &[u32], preview: Option<u32>, strip: bool, cat: &mut dyn FnMut(u32) -> Option<String>, covers: &dyn Fn(u32, u32) -> bool) -> Composed {
    // a whole-body preset of an external add-on tab is no item: it is the look itself, for a preview and for a keep alike
    if let Some(p) = preview.filter(|p| cac_core::addon::is_preset(*p)) {
        // the edited target's body (an NPC target's own, not the played lead's)
        return preset_look(base, p, edited_body(), cat);
    }
    // an outfit of the Outfits category: its pieces take the place of the look (an outfit no longer in the table, or
    // the placeholder card, changes nothing)
    if let Some(o) = preview.filter(|p| cac_core::outfits::is_outfit(*p)) {
        return match crate::outfits_logic::outfit_pairs(o) {
            Some(pairs) => outfit_look(base, &pairs.iter().map(|p| p.0).collect::<Vec<_>>(), cat),
            None => compose_look_with(base, None, strip, cat, covers),
        };
    }
    let mut look: Vec<u32> = Vec::with_capacity(base.len() + 1);
    for b in base {
        if *b != 0 && !look.contains(b) {
            look.push(*b);
        }
    }
    let preview = preview.filter(|p| *p != 0);
    let mut replaced = Vec::new();
    let mut stripped = Vec::new();
    if let Some(p) = preview {
        if let Some(pc) = cat(p) {
            let group = slot_group(&pc).map(str::to_string);
            let cover = if strip { tattoo_strip(&pc) } else { &[] };
            let hidden = if strip { hidden_cover(&pc) } else { Vec::new() };
            let own_face = own_face_of_item(p, &pc);
            let tattoo = is_tattoo_category(&pc);
            look.retain(|b| {
                if *b == p {
                    return true;
                }
                if own_face.contains(b) {
                    replaced.push(*b);
                    return false;
                }
                let bc = cat(*b);
                if tattoo && bc.as_deref().is_some_and(is_tattoo_category) && covers(p, *b) {
                    replaced.push(*b);
                    return false;
                }
                if let (Some(g), Some(bc)) = (group.as_deref(), bc.as_deref()) {
                    if slot_group(bc) == Some(g) || body_clash(&pc, bc) {
                        replaced.push(*b);
                        return false;
                    }
                }
                if bc.as_deref().is_some_and(|c| cover.contains(&c) || slot_covers(cover, c) || (strip && crate::addon_host::preview_strip_cat(&pc, c))) || hidden.contains(b) {
                    stripped.push(*b);
                    return false;
                }
                // (owner 12-10, later: "keep the dye on when trying hairstyles": hair colours are their own option,
                // so a kept dye stays over every hairstyle tried; the earlier dye removal is gone)
                true
            });
        }
        if !look.contains(&p) {
            look.push(p);
        }
    }
    while look.len() > COLL_MAX_ITEMS {
        match look.iter().position(|x| Some(*x) != preview) {
            Some(i) => {
                look.remove(i);
            }
            None => break,
        }
    }
    look.sort_unstable();
    replaced.sort_unstable();
    stripped.sort_unstable();
    Composed { look, replaced, stripped }
}

/// (item, variant) pairs for INSERT_OUTFIT_COLLECTION_ITEM: each item with the variant the player wears it in (read
/// from the player's own outfit collection), else the default variant DEFAULT_PACK. Also how many had the player's.
pub fn with_vars(look: &[u32], player: &[(u32, u32)]) -> (Vec<(u32, u32)>, usize) {
    let mut known = 0;
    let pairs = look
        .iter()
        .map(|i| match player.iter().find(|(h, _)| h == i) {
            Some((_, v)) if *v != 0 => {
                known += 1;
                (*i, *v)
            }
            _ => (*i, DEFAULT_PACK),
        })
        .collect();
    (pairs, known)
}

/// As `with_vars`, with `over` first: the variants an outfit of the Outfits category gives its own pieces (a previewed
/// outfit's, then the kept outfits' of the base), wear styles and hat hair (`look_style_vars`). A variant 0 there
/// means the default and is passed over; `HAIR_UNHIDDEN` takes the player's variant unless it is the hat variant.
/// Pairs left on the default variant whose item has no default element get the item's first listed variant
/// (`alt`; findings/DO-fur-on-lucia.md: the novelty shoes 7c92e429 / 37d14207 list only low_fh / mid_fh / calf
/// variants, and with the default one the game accepts and applies the look but never wears them, on both bodies).
/// Only items `alt` answers for change. Returns the items changed. Pure.
pub fn fix_missing_default(pairs: &mut [(u32, u32)], alt: &dyn Fn(u32) -> Option<u32>) -> Vec<u32> {
    let mut changed = Vec::new();
    for (item, var) in pairs.iter_mut() {
        if *var == DEFAULT_PACK {
            if let Some(v) = alt(*item).filter(|v| *v != 0 && *v != DEFAULT_PACK) {
                *var = v;
                changed.push(*item);
            }
        }
    }
    changed
}

/// Non-fur items whose metaped record has no default (`44e21c90`) element and that the game refuses when sent the
/// default variant (findings/DR-lucia-refused-72.md Class A: Pullover Hoodie #07, Sneakers #50, White Boots #05;
/// 2026-12-14 audit Class C concrete `fr1` children with 1 element, absent from `styles.tsv`: Casual Shirt #18,
/// Jacket #01).
pub(super) const NO_DEFAULT_EXTRA: &[(u32, Option<u32>)] = &[
    (0x017e_2aa8, None),
    (0xeba8_4116, None),
    (0xedef_a407, None),
    (0x3167_a59a, Some(0x85c1_961a)),
    (0x0504_0263, Some(0x788c_69c1)),
    // Eris Rook 5 High (shoessneakers_fr1_016_low_fh_full): base 9ca3b426 defines only 1e2f0834/c90f7944/3d26f8c9
    // with no 44e21c90; sending 44e21c90 fell back to male parent 4dbbbc3e (missing MH_Toe bones -> stretched toes).
    (0x9ca3_b426, Some(0x1e2f_0834)),
    (0x6976_bd84, Some(0x1e2f_0834)),
    (0xe772_3979, Some(0x1e2f_0834)),
    (0x854e_5478, Some(0x1e2f_0834)),
    (0x6afe_2bff, Some(0x1e2f_0834)),
    (0x6732_b7ec, Some(0x1e2f_0834)),
    (0xd4e9_33b9, Some(0x1e2f_0834)),
    (0x52b9_900a, Some(0x1e2f_0834)),
    (0x2c18_c2c9, Some(0x1e2f_0834)),
    (0x104f_0b36, Some(0x1e2f_0834)),
    (0x428c_efb1, Some(0x1e2f_0834)),
    (0x204b_ab2f, Some(0x1e2f_0834)),
    (0xacab_43ec, Some(0x1e2f_0834)),
    (0x850e_74b3, Some(0x1e2f_0834)),
    // Pack fur shoes under the fur shoe 7c92e429 (shoesnovelty_mr1_000), absent from styles.tsv because their packs
    // load late: Fox feet 07e75ff4 (pack 2571) own colour elements only at 1e2f0834 / 3d26f8c9 / c90f7944 and Apex feet
    // 8c896b7a (pack 972) own none, and 7c92e429 has no 44e21c90 element either (packs.rpf, furmat dump 12-20). Sent
    // 44e21c90 they drew nothing on either body (run 12-20: `takeover_coll_worn missing 07e75ff4`, reverted as not
    // drawn), while 37d14207 on the same parent drew the fitted copy once rewritten to 1e2f0834.
    (0x07e7_5ff4, Some(0x1e2f_0834)),
    (0x8c89_6b7a, Some(0x1e2f_0834)),
];

/// `fix_missing_default` for fur items (`FUR_ITEMS`) and the verified non-fur items lacking a default element
/// (`NO_DEFAULT_EXTRA`), with an explicit fallback winning over `no_default_var` when pinned.
pub fn fix_fur_default_vars(pairs: &mut [(u32, u32)], no_default_var: &dyn Fn(u32) -> Option<u32>) -> Vec<u32> {
    fix_missing_default(pairs, &|i| {
        if let Some(&(_, fallback)) = NO_DEFAULT_EXTRA.iter().find(|&&(id, _)| id == i) {
            return fallback.or_else(|| no_default_var(i));
        }
        if FUR_ITEMS.get().is_some_and(|f| f.binary_search(&i).is_ok()) {
            return no_default_var(i);
        }
        None
    })
}

pub fn with_vars_over(look: &[u32], over: &[(u32, u32)], player: &[(u32, u32)]) -> (Vec<(u32, u32)>, usize) {
    let mut known = 0;
    let pairs = look
        .iter()
        .map(|i| {
            let given = over.iter().find(|(h, v)| h == i && *v != 0);
            let unhidden = given.is_some_and(|(_, v)| *v == HAIR_UNHIDDEN);
            let given = given.filter(|_| !unhidden).or_else(|| {
                player
                    .iter()
                    .find(|(h, _)| h == i)
                    .filter(|(_, v)| *v != 0 && !(unhidden && cac_core::styles::is_headwear_hair_var(*v)))
            });
            match given {
                Some((_, v)) => {
                    known += 1;
                    (*i, *v)
                }
                None => (*i, DEFAULT_PACK),
            }
        })
        .collect();
    (pairs, known)
}

/// An `over` variant (`look_style_vars`, read by `with_vars_over`): this hair is not under a hat; it takes the
/// player's variant unless that is the hidden hat variant, which becomes the default. Never sent to the game.
pub const HAIR_UNHIDDEN: u32 = 1;

pub use cac_core::styles::HAT_HAIR_VAR;

/// The variants a look takes from the menu and the headwear (findings/CS-wear-styles.md), in the order `with_vars_over`
/// reads them (first wins): with a hair-hiding hat or helmet in `look`, each hair item that has the hidden hat variant
/// gets `HAT_HAIR_VAR` (owner 12-11: "hats are worn but hidden"); then the previewed piece's chosen style; then `rest`
/// (outfits' and kept pieces' own variants; a hat variant there is dropped while no headwear is worn); last, without
/// headwear, `HAIR_UNHIDDEN` for those hair items, so a player's hat hair never outlives the hat. Pieces not in the
/// look are left out.
pub fn look_style_vars(look: &[u32], preview: Option<(u32, u32)>, rest: &[(u32, u32)], cat: &mut dyn FnMut(u32) -> Option<String>, has_hat_hair: &dyn Fn(u32) -> bool) -> Vec<(u32, u32)> {
    look_style_vars_for(look, preview, rest, cat, &|item, hw| match hw {
        cac_core::styles::HeadwearKind::FullMask | cac_core::styles::HeadwearKind::Helmet => {
            has_hat_hair(item).then_some(HAT_HAIR_VAR)
        }
        _ => None,
    })
}

/// Game-accurate headwear hair adaptation (`hathairalt`, `helmethairalt`, `maskhairalt`, `hairhidden`):
/// - Each hairstyle in `look` that has a dedicated variant for the worn `HeadwearKind` gets that variant.
/// - Hairstyles with no variant for the worn headwear (e.g. short hair under a cap) get `HAIR_UNHIDDEN` so a
///   previous helmet/mask's hidden variant never sticks.
/// - Without headwear, all automatic headwear hair variants are filtered out of `rest` and `HAIR_UNHIDDEN` restores
///   the hair's normal variant.
pub fn look_style_vars_for(
    look: &[u32],
    preview: Option<(u32, u32)>,
    rest: &[(u32, u32)],
    cat: &mut dyn FnMut(u32) -> Option<String>,
    resolve: &dyn Fn(u32, cac_core::styles::HeadwearKind) -> Option<u32>,
) -> Vec<(u32, u32)> {
    let (hw, hw_pairs, all_hair) = cac_core::styles::headwear_hair(look, cat, resolve);
    let mut out: Vec<(u32, u32)> = Vec::with_capacity(rest.len() + all_hair.len() + 1);
    out.extend(hw_pairs.iter().copied());
    if let Some((i, v)) = preview.filter(|(i, v)| *v != 0 && look.contains(i)) {
        out.push((i, v));
    }
    let has_hw = hw != cac_core::styles::HeadwearKind::None;
    out.extend(
        rest.iter()
            .copied()
            .filter(|(i, v)| look.contains(i) && (has_hw || !cac_core::styles::is_headwear_hair_var(*v))),
    );
    for h in all_hair {
        if !hw_pairs.iter().any(|(i, _)| *i == h) {
            out.push((h, HAIR_UNHIDDEN));
        }
    }
    out
}

/// The cell INSERT_OUTFIT_COLLECTION_ITEM takes: `variant << 32 | item` (findings/BU 2.1).
pub fn coll_pair(item: u32, var: u32) -> u64 {
    (u64::from(var) << 32) | u64::from(item)
}

/// A collection id REQUEST_OUTFIT_COLLECTION handed out (0xFFFF in the low half = none free; Modmee coll_valid).
pub fn coll_valid(c: u32) -> bool {
    c & 0xFFFF != 0xFFFF
}

/// The request key GET_APPEARANCE_OF_OUTFIT_COLLECTION returns in two cells (second cell: low 32 bits only, Modmee
/// coll_request_id); None when both are zero (no key).
pub fn coll_key(r0: u64, r1: u64) -> Option<(u64, u64)> {
    let k = (r0, r1 & 0xFFFF_FFFF);
    (k != (0, 0)).then_some(k)
}

/// Mandy parlor diagnostics: `now` without the items `prev` did not have, and `now` with those new items moved last
/// (both keep the rest in `now`'s order).
pub fn parlor_diag_orders(prev: &[(u32, u32)], now: &[(u32, u32)]) -> (Vec<(u32, u32)>, Vec<(u32, u32)>) {
    let old = |p: &(u32, u32)| prev.iter().any(|q| q.0 == p.0);
    let minus: Vec<(u32, u32)> = now.iter().copied().filter(old).collect();
    let mut last = minus.clone();
    last.extend(now.iter().copied().filter(|p| !old(p)));
    (minus, last)
}

/// A look with none of the body's own parts (its skin, head and so on) draws an invisible body: the parts the
/// character was dressed with before (`own`, `start`) go back in. Only parts of `body_parts` are ever added, so a
/// character that does not use that list is untouched. Returns what was added.
pub fn keep_body(look: &mut Vec<u32>, body_parts: &[u32], sources: &[&[u32]]) -> Vec<u32> {
    if look.is_empty() || look.iter().any(|i| body_parts.contains(i)) {
        return Vec::new();
    }
    let mut added = Vec::new();
    for src in sources {
        for i in src.iter().filter(|i| body_parts.contains(i)) {
            if !look.contains(i) {
                look.push(*i);
                added.push(*i);
            }
        }
        if !added.is_empty() {
            break;
        }
    }
    look.sort_unstable();
    added
}

#[cfg(test)]
mod keep_body_tests {
    use super::keep_body;

    const BODY: [u32; 3] = [10, 11, 12];

    #[test]
    fn stripped_look_gets_its_body_back() {
        // tail + bra + briefs + hair, as seen after every chip was removed
        let mut look = vec![100, 101, 102, 103];
        let added = keep_body(&mut look, &BODY, &[&[], &[5, 10, 12, 100]]);
        assert_eq!(added, vec![10, 12]);
        assert!(look.contains(&10) && look.contains(&12) && look.len() == 6);
    }

    #[test]
    fn look_that_has_a_body_part_is_left_alone() {
        let mut look = vec![11, 100];
        assert!(keep_body(&mut look, &BODY, &[&[10, 12]]).is_empty());
        assert_eq!(look, vec![11, 100]);
    }

    #[test]
    fn other_characters_and_empty_looks_are_untouched() {
        let mut look = vec![100];
        assert!(keep_body(&mut look, &BODY, &[&[200, 201]]).is_empty());
        let mut none: Vec<u32> = Vec::new();
        assert!(keep_body(&mut none, &BODY, &[&[10]]).is_empty());
        assert!(none.is_empty());
    }
}
