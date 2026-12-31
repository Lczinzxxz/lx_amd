//! The look a lead was last left in, kept over a restart and a save load (pure part; live side in player_wear.rs).
//!
//! The title saves only what its wardrobe holds. Tattoos, make-up, beards and add-on clothes that Villain Wear put on
//! are gone after a load, and pieces it took off come back (PuppyD 12-23: Jason's tattoos after a restart). So the
//! whole look of a Wear is kept in a file, and what the title changes afterwards (a shop, a tattoo parlor, a salon, a
//! wardrobe) is taken over into it. Hairstyles have their own memory (`HairWatch`).

/// `<character> <story outfit>` lines, each followed by its `  <item> <variant>` lines, all hex.
pub const FILE: &str = "villain-wear-worn.txt";
const MAX_LOOKS: usize = 32;
const MAX_PIECES: usize = 96;
/// Dresses in a row that may put lost pieces back before they are seen worn again.
pub const PUT_BACKS: u8 = 3;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Kept {
    /// Whose look: the lead's model, or the character they play as.
    pub key: u64,
    /// The story outfit the title named when the look was worn (0: none).
    pub story: u32,
    pub pieces: Vec<(u32, u32)>,
}

pub fn parse(text: &str) -> Vec<Kept> {
    let mut out: Vec<Kept> = Vec::new();
    // pieces under a refused head line belong to nobody
    let mut open = false;
    for line in text.lines() {
        let t = line.split('#').next().unwrap_or("");
        let mut w = t.split_whitespace();
        let (Some(a), Some(b)) = (w.next(), w.next()) else { continue };
        let Ok(b) = u32::from_str_radix(b, 16) else { continue };
        if t.starts_with(' ') {
            if let (true, Ok(item), Some(k)) = (open, u32::from_str_radix(a, 16), out.last_mut()) {
                if item != 0 && k.pieces.len() < MAX_PIECES && !k.pieces.iter().any(|p| p.0 == item) {
                    k.pieces.push((item, b));
                }
            }
            continue;
        }
        let key = u64::from_str_radix(a, 16).unwrap_or(0);
        open = key != 0 && out.len() < MAX_LOOKS && !out.iter().any(|k| k.key == key);
        if open {
            out.push(Kept { key, story: b, pieces: Vec::new() });
        }
    }
    out
}

pub fn encode(looks: &[Kept]) -> String {
    let mut s = String::from("# Villain Wear: the look each character was left in (put back at load)\n");
    for k in looks {
        s.push_str(&format!("{:016x} {:08x}\n", k.key, k.story));
        for (item, var) in &k.pieces {
            s.push_str(&format!("  {item:08x} {var:08x}\n"));
        }
    }
    s
}

/// Sets or removes the look of `key`; true when `looks` changed. The oldest goes when there are too many.
pub fn set(looks: &mut Vec<Kept>, key: u64, look: Option<Kept>) -> bool {
    let at = looks.iter().position(|k| k.key == key);
    match (at, look) {
        (Some(i), Some(l)) if looks[i] == l => false,
        (Some(i), Some(l)) => {
            looks[i] = l;
            true
        }
        (Some(i), None) => {
            looks.remove(i);
            true
        }
        (None, Some(l)) => {
            if looks.len() >= MAX_LOOKS {
                looks.remove(0);
            }
            looks.push(l);
            true
        }
        (None, None) => false,
    }
}

/// One tracked piece as the player wears it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    pub item: u32,
    pub slot: u32,
    pub clothing: bool,
    /// A piece the title's wardrobe cannot hold (Villain Wear's or an add-on's).
    pub addon: bool,
    pub words: [u32; 8],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Change {
    /// The kept look is another one now.
    pub changed: bool,
    /// The title dropped pieces it does not know: they go back on.
    pub put_back: bool,
}

/// Follows the player's worn pieces while a look is kept.
#[derive(Clone, Debug, Default)]
pub struct Watch {
    pub key: u64,
    /// Pieces the title itself has put on: what it dresses the lead in on its own.
    title: Vec<u32>,
    seen: Option<Vec<Seen>>,
    /// Another list, seen once: it counts when the next look shows it again.
    next: Option<Vec<Seen>>,
    /// The kept piece a title's choice took the place of, per slot: back when the choice was only a try-on.
    under: Vec<(u32, (u32, u32))>,
    put_back: u8,
    /// Pieces the last dress was seen to put on, besides clothes: one missing at the next look was dropped by the title.
    put_on: Vec<u32>,
}

impl Watch {
    /// A new character, a load, or the first Wear: `title` is what the title has them in.
    pub fn begin(&mut self, key: u64, title: Vec<u32>) {
        *self = Watch { key, title, ..Default::default() };
    }

    /// Villain Wear dressed the player in the kept look: the next look is where changes count from. `put_on`: the pieces
    /// besides clothes read back as worn.
    pub fn dressed(&mut self, own_choice: bool, put_on: Vec<u32>) {
        (self.seen, self.next) = (None, None);
        self.put_on = put_on;
        if own_choice {
            self.under.clear();
            self.put_back = 0;
        }
    }

    /// One look at the player. `story`: the title has them in a story outfit, whose clothes are not the player's choice.
    /// `var_of` reads a worn piece's variant.
    pub fn see(&mut self, kept: &mut Vec<(u32, u32)>, now: Vec<Seen>, story: bool, var_of: &mut dyn FnMut(u32) -> u32) -> Change {
        let mut out = Change::default();
        let Some(seen) = self.seen.as_ref() else {
            let dropped = std::mem::take(&mut self.put_on).into_iter().any(|i| kept.iter().any(|k| k.0 == i) && !now.iter().any(|s| s.item == i));
            if dropped && self.put_back < PUT_BACKS {
                self.put_back += 1;
                out.put_back = true;
            }
            self.seen = Some(now);
            return out;
        };
        if *seen == now {
            self.next = None;
            if now.iter().all(|s| s.clothing || kept.iter().any(|k| k.0 == s.item)) {
                self.put_back = 0;
            }
            return out;
        }
        let items = |l: &[Seen]| l.iter().map(|s| (s.item, s.slot)).collect::<Vec<_>>();
        if self.next.as_ref().is_none_or(|n| items(n) != items(&now)) {
            self.next = Some(now);
            return out;
        }
        self.next = None;
        let before = kept.clone();
        let has = |l: &[Seen], item: u32| l.iter().any(|s| s.item == item);
        let lost: Vec<Seen> = seen.iter().filter(|s| !has(&now, s.item)).copied().collect();
        let new: Vec<Seen> = now.iter().filter(|s| !has(seen, s.item)).copied().collect();
        let restyled: Vec<Seen> = now.iter().filter(|s| seen.iter().any(|o| o.item == s.item && o.words != s.words)).copied().collect();
        let old_clothes: Vec<Seen> = seen.iter().filter(|s| s.clothing).copied().collect();

        // the title dressing the lead on its own drops what it does not know and shows its own pieces instead
        let title = self.title.clone();
        let chosen = |n: &Seen| !title.contains(&n.item);
        let ours_lost = |l: &&Seen| !l.clothing && !title.contains(&l.item) && kept.iter().any(|k| k.0 == l.item);
        let redress = lost.iter().filter(ours_lost).any(|l| !new.iter().any(|n| n.slot == l.slot && chosen(n)));

        if !story {
            let dropped = |l: &Seen| redress && l.addon && !new.iter().any(|n| n.slot == l.slot && chosen(n));
            let stays: Vec<u32> = lost.iter().filter(|l| l.clothing && dropped(l)).map(|l| l.slot).collect();
            kept.retain(|k| !lost.iter().any(|l| l.clothing && l.item == k.0 && !dropped(l)));
            for n in new.iter().filter(|n| n.clothing && !stays.contains(&n.slot)) {
                kept.retain(|k| k.0 != n.item);
                kept.push((n.item, var_of(n.item)));
            }
        }

        for l in lost.iter().filter(|l| !l.clothing) {
            let Some(at) = kept.iter().position(|k| k.0 == l.item) else { continue };
            let replaced = new.iter().any(|n| n.slot == l.slot && (chosen(n) || !redress));
            if replaced {
                let old = kept.remove(at);
                self.under.retain(|u| u.0 != l.slot);
                self.under.push((l.slot, old));
            } else if self.title.contains(&l.item) {
                kept.remove(at);
                if let Some(u) = self.under.iter().position(|u| u.0 == l.slot) {
                    kept.push(self.under.remove(u).1);
                    out.put_back = true;
                }
            }
        }
        let picks: Vec<u32> = new.iter().filter(|n| !n.clothing && (chosen(n) || !redress)).map(|n| n.item).collect();
        for item in picks {
            if !kept.iter().any(|k| k.0 == item) {
                kept.push((item, var_of(item)));
            }
            if !self.title.contains(&item) {
                self.title.push(item);
            }
        }
        for r in restyled.iter().filter(|r| !(story && r.clothing)) {
            let var = var_of(r.item);
            if let Some(k) = kept.iter_mut().find(|k| k.0 == r.item && var != 0) {
                k.1 = var;
            }
        }
        out.put_back |= redress;
        if out.put_back {
            if self.put_back >= PUT_BACKS {
                out.put_back = false;
            } else {
                self.put_back += 1;
            }
        }
        // under a story outfit the clothes from before it stay the ones to compare with
        self.seen = Some(if story { now.into_iter().filter(|s| !s.clothing).chain(old_clothes).collect() } else { now });
        kept.truncate(MAX_PIECES);
        out.changed = *kept != before;
        out
    }
}

/// What to dress the player in: the pieces they wear that are not tracked (body, head, hair), and the kept look. In a
/// story outfit the worn clothes stay and only the rest of the kept look goes on.
pub fn dress(worn: &[u32], kept: &[(u32, u32)], story: bool, tracked: &dyn Fn(u32) -> bool, clothing: &dyn Fn(u32) -> bool) -> (Vec<u32>, Vec<(u32, u32)>) {
    let vars: Vec<(u32, u32)> = kept.iter().copied().filter(|k| !(story && clothing(k.0))).collect();
    let mut look: Vec<u32> = worn.iter().copied().filter(|&i| i != 0 && (!tracked(i) || (story && clothing(i)))).chain(vars.iter().map(|k| k.0)).collect();
    look.sort_unstable();
    look.dedup();
    (look, vars)
}

/// The outfit `pieces` as `dress` left it (`look`, `vars`), in its own order, what is new last; with `hair` in place of
/// its hairstyle.
pub fn pieces_of(pieces: &[(u32, u32)], look: &[u32], vars: &[(u32, u32)], hair: Option<(u32, u32)>, hairstyle: &dyn Fn(u32) -> bool) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = pieces.iter().copied().filter(|p| look.contains(&p.0)).collect();
    for &(item, var) in vars {
        match out.iter_mut().find(|p| p.0 == item) {
            Some(p) => p.1 = var,
            None => out.push((item, var)),
        }
    }
    if let Some(hair) = hair.filter(|h| !out.contains(h)) {
        out.retain(|p| !hairstyle(p.0));
        out.push(hair);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIRT: u32 = 10;
    const SHIRT_2: u32 = 11;
    const INK: u32 = 20;
    const INK_2: u32 = 21;
    const SAVE_INK: u32 = 22;
    const ARM: u32 = 0xA;

    fn ink(item: u32) -> Seen {
        Seen { item, slot: ARM, clothing: false, addon: false, words: [0; 8] }
    }
    fn cloth(item: u32) -> Seen {
        Seen { item, slot: 0xC, clothing: true, addon: false, words: [0; 8] }
    }
    /// Shows `now` until it counts.
    fn show(w: &mut Watch, kept: &mut Vec<(u32, u32)>, now: &[Seen], story: bool) -> Change {
        w.see(kept, now.to_vec(), story, &mut |_| 7);
        w.see(kept, now.to_vec(), story, &mut |_| 7)
    }
    fn start(title: &[u32], worn: &[Seen]) -> (Watch, Vec<(u32, u32)>) {
        let mut w = Watch::default();
        w.begin(1, title.to_vec());
        let mut kept = worn.iter().map(|s| (s.item, 1)).collect();
        show(&mut w, &mut kept, worn, false);
        (w, kept)
    }

    #[test]
    fn a_lead_not_played_gets_the_chosen_beard_and_hair_and_keeps_the_titles_clothes() {
        const BODY: u32 = 1;
        const HAIR: u32 = 30;
        const HAIR_2: u32 = 31;
        let title = [(INK, 7), (BODY, 7), (SHIRT, 7), (HAIR, 7)];
        let worn: Vec<u32> = title.iter().map(|p| p.0).collect();
        let (tracked, clothing) = (|i: u32| (10..30).contains(&i), |i: u32| i == SHIRT || i == SHIRT_2);
        let hairstyle = |i: u32| i >= 30;
        let on = |kept: &[(u32, u32)], hair| {
            let (look, vars) = dress(&worn, kept, true, &tracked, &clothing);
            pieces_of(&title, &look, &vars, hair, &hairstyle)
        };
        assert_eq!(on(&[(SHIRT_2, 5), (INK_2, 5)], Some((HAIR_2, 5))), [(BODY, 7), (SHIRT, 7), (INK_2, 5), (HAIR_2, 5)]);
        // the same look again: nothing to change
        assert_eq!(on(&[(INK, 7)], Some((HAIR, 7))), title);
        // the kept beard is off: so is the title's
        assert_eq!(on(&[(SHIRT_2, 5)], None), [(BODY, 7), (SHIRT, 7), (HAIR, 7)]);
    }

    #[test]
    fn file_round_trips_and_drops_what_it_cannot_read() {
        let looks = vec![Kept { key: 0xAB, story: 3, pieces: vec![(1, 2), (3, 4)] }, Kept { key: 0xCD, story: 0, pieces: vec![] }];
        assert_eq!(parse(&encode(&looks)), looks);
        assert_eq!(parse("  00000001 00000002\nzz 0\n  5 6\n0 0\n  7 8\n"), vec![]);
        let mut l = looks.clone();
        assert!(!set(&mut l, 0xAB, Some(looks[0].clone())));
        assert!(set(&mut l, 0xAB, None) && l.len() == 1);
    }

    #[test]
    fn a_load_gives_the_kept_look_back_and_takes_the_saves_own_tattoo_off() {
        let tracked = |i: u32| i >= 10;
        let clothing = |i: u32| i < 20;
        let kept = [(INK, 5), (SHIRT_2, 6)];
        assert_eq!(dress(&[1, 2, SHIRT, SAVE_INK], &kept, false, &tracked, &clothing), (vec![1, 2, SHIRT_2, INK], kept.to_vec()));
        assert_eq!(dress(&[1, 2, SHIRT, SAVE_INK], &kept, true, &tracked, &clothing), (vec![1, 2, SHIRT, INK], vec![(INK, 5)]));
    }

    #[test]
    fn clothes_bought_or_changed_in_the_title_are_kept() {
        let (mut w, mut kept) = start(&[SHIRT], &[cloth(SHIRT), ink(INK)]);
        let c = show(&mut w, &mut kept, &[cloth(SHIRT_2), ink(INK)], false);
        assert_eq!((c.changed, c.put_back), (true, false));
        assert_eq!(kept, vec![(INK, 1), (SHIRT_2, 7)]);
        // another colour of the same piece
        let mut red = cloth(SHIRT_2);
        red.words[2] = 9;
        w.see(&mut kept, vec![red, ink(INK)], false, &mut |_| 8);
        assert!(w.see(&mut kept, vec![red, ink(INK)], false, &mut |_| 8).changed);
        assert!(kept.contains(&(SHIRT_2, 8)));
    }

    #[test]
    fn a_story_outfit_is_not_the_players_choice() {
        let (mut w, mut kept) = start(&[SHIRT], &[cloth(SHIRT)]);
        assert!(!show(&mut w, &mut kept, &[cloth(SHIRT_2)], true).changed);
        assert!(!show(&mut w, &mut kept, &[cloth(SHIRT)], false).changed);
        assert_eq!(kept, vec![(SHIRT, 1)]);
    }

    #[test]
    fn a_new_tattoo_from_the_parlor_is_kept_and_a_removed_one_goes() {
        let (mut w, mut kept) = start(&[], &[cloth(SHIRT)]);
        assert!(show(&mut w, &mut kept, &[cloth(SHIRT), ink(INK_2)], false).changed);
        assert!(kept.contains(&(INK_2, 7)));
        let c = show(&mut w, &mut kept, &[cloth(SHIRT)], false);
        assert_eq!((c.changed, c.put_back), (true, false));
        assert_eq!(kept, vec![(SHIRT, 1)]);
    }

    #[test]
    fn a_tattoo_only_tried_on_leaves_the_kept_one() {
        let (mut w, mut kept) = start(&[SAVE_INK], &[ink(INK)]);
        assert!(show(&mut w, &mut kept, &[ink(INK_2)], false).changed);
        assert_eq!(kept, vec![(INK_2, 7)]);
        // backed out: the title shows none, as it never knew of ours
        assert!(show(&mut w, &mut kept, &[], false).put_back);
        assert_eq!(kept, vec![(INK, 1)]);
    }

    #[test]
    fn the_title_dressing_the_lead_does_not_lose_our_tattoo() {
        let (mut w, mut kept) = start(&[SHIRT, SAVE_INK], &[cloth(SHIRT_2), ink(INK)]);
        let c = show(&mut w, &mut kept, &[cloth(SHIRT), ink(SAVE_INK)], false);
        assert!(c.put_back);
        assert_eq!(kept, vec![(INK, 1), (SHIRT, 7)]); // the clothes shown stay the player's
        // it never fights the title for good
        for _ in 0..PUT_BACKS {
            w.dressed(false, vec![INK]);
            show(&mut w, &mut kept, &[cloth(SHIRT), ink(INK)], false);
            w.put_back = PUT_BACKS;
            assert!(!show(&mut w, &mut kept, &[cloth(SHIRT), ink(SAVE_INK)], false).put_back);
        }
        assert!(kept.contains(&(INK, 1)));
    }

    #[test]
    fn a_title_dress_right_after_ours_does_not_lose_our_makeup() {
        let (mut w, mut kept) = start(&[SHIRT], &[cloth(SHIRT), ink(INK)]);
        for n in 0..=PUT_BACKS {
            w.dressed(false, vec![INK]);
            let c = w.see(&mut kept, vec![cloth(SHIRT)], false, &mut |_| 7);
            assert_eq!(c.put_back, n < PUT_BACKS, "never for ever");
        }
        assert!(kept.contains(&(INK, 1)));
        w.dressed(true, vec![INK]);
        assert!(!w.see(&mut kept, vec![cloth(SHIRT), ink(INK)], false, &mut |_| 7).put_back);
    }

    #[test]
    fn an_addon_shirt_dropped_with_our_tattoo_goes_back_on_too() {
        let ours = Seen { addon: true, ..cloth(SHIRT_2) };
        let (mut w, mut kept) = start(&[SHIRT], &[ours, ink(INK)]);
        assert!(show(&mut w, &mut kept, &[cloth(SHIRT)], false).put_back);
        assert_eq!(kept, vec![(SHIRT_2, 1), (INK, 1)]);
    }

    #[test]
    fn one_look_at_a_change_is_not_enough() {
        let (mut w, mut kept) = start(&[], &[cloth(SHIRT)]);
        assert_eq!(w.see(&mut kept, vec![], false, &mut |_| 7), Change::default());
        assert_eq!(w.see(&mut kept, vec![cloth(SHIRT)], false, &mut |_| 7), Change::default());
        assert_eq!(kept, vec![(SHIRT, 1)]);
    }
}
