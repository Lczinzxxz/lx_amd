//! Dress gate, pure part (no game access; host-tested). When the title itself dresses the played character (a shop's
//! preview or purchase, the wardrobe, a bed, a cutscene, a mission), the look Villain Wear put on survives: the outfit
//! the title asks for is read, and the outfit the character wears with it is worked out here, so the title gets that
//! one in place of its own and nothing has to be put right afterwards.
//!
//! Port of the rules of Modmee 0.41.1 `dressgate.inc` (KLVS and Z-ROX, GPL-3.0-or-later; Villain Wear is
//! GPL-3.0-or-later, see NOTICE.md): the person (body, head, skin, hair) stays the set's; a clothing kind of the set
//! gives way where the title's outfit shows something new in it (not the set's piece, not what the title showed there
//! when the kind was last picked: `base`; Modmee `WearSet::base`, `gt_steps_aside`); where the title shows its usual
//! pieces again the set is back; a purchase stays because the title keeps showing it. A kind that holds several pieces
//! at once (jewellery) is merged: the title's new ones go on beside the set's. The look rules themselves (which items
//! are the person, which are hair) are the ones the look machines use (`appearance_logic::is_person` / `is_hair`);
//! the caller classifies, this module only decides.
//!
//! Anything not sure answers `Verdict::Leave`: the title's own outfit is used and the polling repair stays in charge.

/// How a piece takes part in the decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Core anatomy (body, head, eyes, teeth, eyecaps, skintone): always the set's.
    Person,
    /// Salon, barber, mirror, makeup, nails and tattoos: stays through cutscenes and trunk/wardrobe outfit swaps,
    /// steps aside per kind when the title shows a new pick (or a restyle variant of the same piece) unless `lock_wear`.
    Grooming,
    /// Clothes & accessories: gives way per kind on store previews/purchases, steps aside as a whole on trunk /
    /// wardrobe / mission outfit swaps (>= 2 new kinds), stays through cutscenes (and always when `lock_wear`).
    Clothing,
}

/// Runtime policy for [`SetState::gate_with_policy`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GatePolicy {
    /// User enabled "Keep Wear look" on the Model/Character tab: keep Wear look through missions, trunk, wardrobe,
    /// mirror, salon and stores instead of updating from game changes.
    pub lock_wear: bool,
}

/// One piece of an outfit: the item, its variant, the kind (the item's category) and its role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    pub item: u32,
    pub pack: u32,
    pub kind: u32,
    pub role: Role,
}

/// What the gate knows about the played character's set.
#[derive(Clone, Debug, Default)]
pub struct SetState {
    /// The set Villain Wear put on.
    mine: Vec<Piece>,
    /// What the title showed in each kind when the set was put on (`base`). A piece outside it and outside the set is
    /// the title's own choice, and stays one for as long as the title shows it (a purchase stays).
    base: Vec<Piece>,
    /// True after a whole new outfit (>= 2 new clothing kinds at once: car trunk, wardrobe, mission outfit, or shop
    /// full-outfit preview) stepped aside so unrepresented Wear accessories (hats, eyewear, gloves, masks) do not layer
    /// over it. Clears back to false as soon as the title returns to `base` (0 new clothing kinds).
    whole_aside: bool,
}

/// Builds the title baseline (`before`) for a new Wear publish so consecutive Wear presses and post-reload
/// Wear presses (after `live_hair_tick`/`kept_look_tick`) never replace the title's underlying stock/salon/store
/// items with Wear's own previous picks.
///
/// - Any `(item, pack)` in `before` that matches `prev_wear` (and not `prev_base`) is replaced by `prev_base`'s
///   entry(s) of the same kind (or omitted when `prev_base` had none in that kind).
/// - Any `(item, pack)` in `before` that is not in `prev_wear` is kept as-is (a genuine title/store/salon/mirror/
///   wardrobe change).
/// - Any grooming item in `prev_base` whose kind is absent from the result (e.g. a fur mask hid hair during Wear #1)
///   is carried forward so the title's underlying hair/brows stay in `base`.
pub fn merge_before_pairs(
    prev_wear: &[(u32, u32)],
    prev_base: &[(u32, u32)],
    before: &[(u32, u32)],
    kind_of: &dyn Fn(u32) -> u32,
    is_grooming_kind: &dyn Fn(u32) -> bool,
) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::with_capacity(before.len().max(prev_base.len()));
    let matches_pair = |list: &[(u32, u32)], item: u32, pack: u32| {
        list.iter().any(|&(li, lp)| li == item && (lp == 0 || pack == 0 || lp == pack))
    };
    for &(item, pack) in before {
        if matches_pair(prev_wear, item, pack) && !matches_pair(prev_base, item, pack) {
            let k = kind_of(item);
            for &pb in prev_base.iter().filter(|&&(bi, _)| kind_of(bi) == k) {
                if !out.iter().any(|&(i, _)| i == pb.0) {
                    out.push(pb);
                }
            }
        } else if !out.iter().any(|&(i, _)| i == item) {
            out.push((item, pack));
        }
    }
    for &pb in prev_base {
        let k = kind_of(pb.0);
        if is_grooming_kind(k) && !out.iter().any(|&(i, _)| kind_of(i) == k) {
            out.push(pb);
        }
    }
    out
}

/// The clothes a dress of the title takes off: the title shows `game`, the character wears `worn` (clothes only matter).
/// A take-off in the title's wheel is the worn clothes minus some, nothing added: that is a choice of the player's, and
/// the set must not give the pieces back. Empty when the outfit shows a piece that is not worn (the title's own outfit:
/// the set's rules decide) or shows no clothes at all.
pub fn removed(worn: &[Piece], game: &[Piece]) -> Vec<Piece> {
    let game_clothes: Vec<&Piece> = game.iter().filter(|g| g.role == Role::Clothing).collect();
    let worn_clothes: Vec<&Piece> = worn.iter().filter(|w| w.role == Role::Clothing).collect();
    if game_clothes.is_empty() || game_clothes.iter().any(|g| !worn_clothes.iter().any(|w| w.item == g.item)) {
        return Vec::new();
    }
    worn_clothes.into_iter().filter(|w| !game_clothes.iter().any(|g| g.item == w.item)).copied().collect()
}

/// Whether the set of lead `set` is for the character now played, lead `played` (0 Lucia, 1 Jason). Fails closed when
/// either lead is unknown so a transition frame never lays one lead's body or clothes onto the other.
pub fn set_applies(set: Option<usize>, played: Option<usize>) -> bool {
    matches!((set, played), (Some(s), Some(p)) if s == p)
}

/// Whether the gate's set applies while the title names story outfit `cur_story` (0: none), given `set_story` active
/// when the set was worn. A different non-zero story outfit (mission disguise/fight outfit) is left alone.
pub fn story_allows(set_story: u32, cur_story: u32) -> bool {
    cur_story == 0 || cur_story == set_story
}

/// The answer for one dress of the played character.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The title's outfit goes on as it is.
    Leave,
    /// This (item, variant) list goes on in its place.
    Replace(Vec<(u32, u32)>),
}

fn has(list: &[Piece], kind: u32, item: u32) -> bool {
    list.iter().any(|p| p.kind == kind && p.item == item)
}

fn kinds_of(list: &[Piece], kind: u32) -> usize {
    list.iter().filter(|p| p.kind == kind && p.role == Role::Clothing).count()
}

impl SetState {
    pub fn is_empty(&self) -> bool {
        self.mine.is_empty()
    }

    /// The set Villain Wear put on, with the pieces the title had worn before (`before`: the title's own pieces, the
    /// base of each kind). A new set forgets the last one's notes.
    pub fn set(&mut self, mine: Vec<Piece>, before: Vec<Piece>) {
        self.mine = mine;
        self.base = before;
        self.whole_aside = false;
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// The clothes the character wears right after the set went on: the set's, and the title's usual pieces in the kinds
    /// the set has none of.
    pub fn worn(&self) -> Vec<Piece> {
        let mut out: Vec<Piece> = self.mine.iter().copied().filter(|p| p.role == Role::Clothing).collect();
        for b in self.base.iter().filter(|b| b.role == Role::Clothing) {
            if !out.iter().any(|p| p.kind == b.kind) {
                out.push(*b);
            }
        }
        out
    }

    /// The items of the set that a dress taking `removed` off (see `removed`) gives up: every clothing piece of the set in
    /// a kind the outfit `game` has nothing in any more, else only the piece that went.
    pub fn released_by(&self, removed: &[Piece], game: &[Piece]) -> Vec<u32> {
        let mut items: Vec<u32> = Vec::new();
        for r in removed {
            let emptied = !game.iter().any(|g| g.role == Role::Clothing && g.kind == r.kind);
            items.extend(self.mine.iter().filter(|m| m.role == Role::Clothing && m.kind == r.kind && (emptied || m.item == r.item)).map(|m| m.item));
        }
        items.sort_unstable();
        items.dedup();
        items
    }

    /// Removes items released by a title take-off from `mine` in place (keeps `base` and other kinds intact).
    pub fn release_items(&mut self, items: &[u32]) {
        self.mine.retain(|p| !items.contains(&p.item));
    }

    /// Whether the title's `game` piece in kind `k` is new there: not the set's, not the base's.
    fn is_new(&self, g: &Piece) -> bool {
        !has(&self.base, g.kind, g.item) && !has(&self.mine, g.kind, g.item)
    }

    /// Modmee `gt_steps_aside`: the set's kind `k` gives way when the title shows a new piece of a kind the set has
    /// one piece of. `choice` says whether the piece is one the title chose (a shop's, the wardrobe's, a cutscene's),
    /// not a piece of the person or of the look. If no baseline at all was captured (`base.is_empty()`), keeps the set;
    /// otherwise a kind absent from `base` (e.g. no grill or hat worn before Wear) lets any new piece step aside.
    /// A kind holding several pieces of the set is merged instead, not given way.
    pub fn steps_aside(&self, k: u32, game: &[Piece], choice: &dyn Fn(&Piece) -> bool) -> bool {
        if kinds_of(&self.mine, k) > 1 || self.base.is_empty() {
            return false;
        }
        game.iter().any(|g| g.kind == k && g.role == Role::Clothing && self.is_new(g) && choice(g))
    }

    /// Like [`gate_with_worn`], parameterized by [`GatePolicy`] (`lock_wear = false` by default: keep Wear items
    /// through cutscenes, update on story missions, trunk/wardrobe, mirror, salon and stores; `lock_wear = true`:
    /// keep the Wear look through all of them).
    pub fn gate_with_policy(&mut self, game: &[Piece], worn: &[Piece], policy: GatePolicy, choice: &dyn Fn(&Piece) -> bool) -> Verdict {
        if self.mine.is_empty() || game.is_empty() {
            return Verdict::Leave;
        }
        let plain = |v: &[Piece]| -> Vec<(u32, u32)> {
            let mut r: Vec<(u32, u32)> = v.iter().map(|p| (p.item, p.pack)).collect();
            r.sort_unstable();
            r.dedup();
            r
        };
        if policy.lock_wear {
            let mut out: Vec<Piece> = Vec::new();
            out.extend(self.mine.iter().copied());
            for g in game {
                if !out.iter().any(|p| p.kind == g.kind) {
                    out.push(*g);
                }
            }
            let (a, b) = (plain(&out), plain(game));
            return if a == b { Verdict::Leave } else { Verdict::Replace(a) };
        }
        let mut new_vs_base: Vec<u32> = Vec::new();
        let mut new_vs_both: Vec<u32> = Vec::new();
        for g in game.iter().filter(|g| g.role == Role::Clothing && self.is_new(g) && choice(g)) {
            if !new_vs_base.contains(&g.kind) {
                new_vs_base.push(g.kind);
            }
            if !worn.iter().any(|w| w.role == Role::Clothing && w.kind == g.kind && w.item == g.item)
                && !new_vs_both.contains(&g.kind)
            {
                new_vs_both.push(g.kind);
            }
        }
        if !self.base.is_empty() && (new_vs_both.len() >= 2 || (self.whole_aside && new_vs_base.len() >= 2)) {
            self.whole_aside = true;
            let mut out: Vec<Piece> = Vec::new();
            self.push_person_and_grooming(&mut out, game, choice);
            out.extend(game.iter().copied().filter(|g| g.role == Role::Clothing));
            let (a, b) = (plain(&out), plain(game));
            return if a == b { Verdict::Leave } else { Verdict::Replace(a) };
        }
        if new_vs_base.is_empty() {
            self.whole_aside = false;
        }
        self.gate(game, choice)
    }

    /// Backwards-compatible wrapper with default policy (`lock_wear = false`).
    pub fn gate_with_worn(&mut self, game: &[Piece], worn: &[Piece], choice: &dyn Fn(&Piece) -> bool) -> Verdict {
        self.gate_with_policy(game, worn, GatePolicy::default(), choice)
    }

    /// Appends `Role::Person` (always the set's) and `Role::Grooming` (stays unless the title shows a new pick in that
    /// kind or a variant change on the same item, e.g. salon haircut/brows/makeup or mirror restyle).
    fn push_person_and_grooming(&self, out: &mut Vec<Piece>, game: &[Piece], choice: &dyn Fn(&Piece) -> bool) {
        // Core anatomy: always the set's; title anatomy only in kinds the set lacks.
        out.extend(self.mine.iter().filter(|p| p.role == Role::Person));
        for g in game.iter().filter(|g| g.role == Role::Person) {
            if !out.iter().any(|p| p.kind == g.kind) {
                out.push(*g);
            }
        }
        // Salon / barber / mirror / makeup / nails / tattoos: step aside per kind on new title picks or restyle variants.
        let mut gkinds: Vec<u32> = self
            .mine
            .iter()
            .chain(game.iter())
            .filter(|p| p.role == Role::Grooming)
            .map(|p| p.kind)
            .collect();
        gkinds.sort_unstable();
        gkinds.dedup();
        for k in gkinds {
            let mine: Vec<Piece> = self.mine.iter().copied().filter(|p| p.kind == k && p.role == Role::Grooming).collect();
            let theirs: Vec<Piece> = game.iter().copied().filter(|p| p.kind == k && p.role == Role::Grooming).collect();
            if mine.is_empty() {
                out.extend(theirs);
            } else if mine.len() > 1 {
                out.extend(mine.iter().copied());
                out.extend(theirs.iter().copied().filter(|g| self.is_new(g) && choice(g) && !has(&mine, k, g.item)));
            } else {
                let m = mine[0];
                let step = !self.base.is_empty()
                    && theirs.iter().any(|g| {
                        let same_as_base_pack =
                            self.base.iter().any(|b| b.kind == k && b.item == g.item && b.pack != 0 && b.pack == g.pack);
                        let restyled = g.item == m.item && g.pack != 0 && g.pack != m.pack && !same_as_base_pack;
                        choice(g) && (self.is_new(g) || restyled)
                    });
                if step {
                    out.extend(theirs);
                } else {
                    out.extend(mine);
                }
            }
        }
    }

    /// Works out the outfit for the title's `game` outfit.
    pub fn gate(&self, game: &[Piece], choice: &dyn Fn(&Piece) -> bool) -> Verdict {
        if self.mine.is_empty() || game.is_empty() {
            return Verdict::Leave;
        }
        let mut out: Vec<Piece> = Vec::new();
        self.push_person_and_grooming(&mut out, game, choice);
        let mut kinds: Vec<u32> = self.mine.iter().chain(game.iter()).filter(|p| p.role == Role::Clothing).map(|p| p.kind).collect();
        kinds.sort_unstable();
        kinds.dedup();
        for k in kinds {
            let mine: Vec<Piece> = self.mine.iter().copied().filter(|p| p.kind == k && p.role == Role::Clothing).collect();
            let theirs: Vec<Piece> = game.iter().copied().filter(|p| p.kind == k && p.role == Role::Clothing).collect();
            if mine.is_empty() {
                out.extend(theirs);
            } else if mine.len() > 1 {
                // several at once: the title's new ones go on beside the set's
                out.extend(mine.iter().copied());
                out.extend(theirs.iter().copied().filter(|g| self.is_new(g) && choice(g) && !has(&mine, k, g.item)));
            } else if self.steps_aside(k, game, choice) {
                out.extend(theirs);
            } else {
                out.extend(mine);
            }
        }
        let plain = |v: &[Piece]| -> Vec<(u32, u32)> {
            let mut r: Vec<(u32, u32)> = v.iter().map(|p| (p.item, p.pack)).collect();
            r.sort_unstable();
            r.dedup();
            r
        };
        let (a, b) = (plain(&out), plain(game));
        if a == b {
            Verdict::Leave
        } else {
            Verdict::Replace(a)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: u32 = 1;
    const HAIR: u32 = 2;
    const TOP: u32 = 10;
    const BOTTOM: u32 = 11;
    const RING: u32 = 20;

    fn per(item: u32, kind: u32) -> Piece {
        Piece { item, pack: 0, kind, role: Role::Person }
    }
    fn clo(item: u32, kind: u32) -> Piece {
        Piece { item, pack: 0, kind, role: Role::Clothing }
    }
    fn all_choice(_: &Piece) -> bool {
        true
    }
    fn state() -> SetState {
        let mut s = SetState::default();
        // the set: own body and hair, a red top (100), jeans (200), one ring (300); the title had worn top 1, jeans 2
        s.set(vec![per(500, BODY), per(501, HAIR), clo(100, TOP), clo(200, BOTTOM), clo(300, RING)], vec![clo(1, TOP), clo(2, BOTTOM)]);
        s
    }
    fn items(v: &Verdict) -> Vec<u32> {
        match v {
            Verdict::Replace(r) => r.iter().map(|p| p.0).collect(),
            Verdict::Leave => vec![],
        }
    }

    #[test]
    fn no_set_leaves_the_title_alone() {
        let s = SetState::default();
        assert_eq!(s.gate(&[per(9, BODY), clo(1, TOP)], &all_choice), Verdict::Leave);
    }

    #[test]
    fn stock_dress_keeps_the_set_and_the_head() {
        let s = state();
        // the title redresses with its own body, own hair and usual top and jeans
        let v = s.gate(&[per(9, BODY), per(8, HAIR), clo(1, TOP), clo(2, BOTTOM)], &all_choice);
        let mut got = items(&v);
        got.sort_unstable();
        assert_eq!(got, vec![100, 200, 300, 500, 501]);
    }

    #[test]
    fn shop_preview_gives_way_then_set_returns() {
        let s = state();
        let shop = [per(9, BODY), clo(77, TOP), clo(2, BOTTOM)];
        let v = s.gate(&shop, &all_choice);
        let mut got = items(&v);
        got.sort_unstable();
        // the shop's top wins, the set's jeans and ring stay, person stays
        assert_eq!(got, vec![77, 200, 300, 500, 501]);
        // left without buying: the usual top again, the set's top is back
        let v = s.gate(&[per(9, BODY), clo(1, TOP), clo(2, BOTTOM)], &all_choice);
        let mut got = items(&v);
        got.sort_unstable();
        assert_eq!(got, vec![100, 200, 300, 500, 501]);
    }

    #[test]
    fn purchase_stays_while_the_title_keeps_showing_it() {
        let s = state();
        for _ in 0..3 {
            let v = s.gate(&[per(9, BODY), clo(77, TOP), clo(2, BOTTOM)], &all_choice);
            assert!(items(&v).contains(&77) && !items(&v).contains(&100));
        }
    }

    #[test]
    fn a_kind_without_baseline_keeps_the_set() {
        let mut s = SetState::default();
        s.set(vec![per(500, BODY), clo(100, TOP)], vec![]);
        let v = s.gate(&[per(9, BODY), clo(77, TOP)], &all_choice);
        assert_eq!(items(&v), vec![100, 500]);
    }

    #[test]
    fn several_at_once_merge() {
        let mut s = SetState::default();
        s.set(vec![per(500, BODY), clo(300, RING), clo(301, RING)], vec![clo(3, RING)]);
        let v = s.gate(&[per(9, BODY), clo(333, RING)], &all_choice);
        let mut got = items(&v);
        got.sort_unstable();
        assert_eq!(got, vec![300, 301, 333, 500]);
    }

    #[test]
    fn a_piece_that_is_not_a_choice_does_not_give_way() {
        let s = state();
        let v = s.gate(&[per(9, BODY), clo(77, TOP), clo(2, BOTTOM)], &|g: &Piece| g.item != 77);
        assert!(items(&v).contains(&100) && !items(&v).contains(&77));
    }

    #[test]
    fn kinds_the_set_lacks_take_the_titles_pieces() {
        let mut s = SetState::default();
        s.set(vec![per(500, BODY), clo(100, TOP)], vec![clo(1, TOP)]);
        let v = s.gate(&[per(9, BODY), clo(1, TOP), clo(2, BOTTOM)], &all_choice);
        let mut got = items(&v);
        got.sort_unstable();
        assert_eq!(got, vec![2, 100, 500]);
    }

    #[test]
    fn identical_outfit_leaves() {
        let mut s = SetState::default();
        s.set(vec![per(500, BODY), clo(100, TOP)], vec![clo(1, TOP)]);
        assert_eq!(s.gate(&[per(500, BODY), clo(100, TOP)], &all_choice), Verdict::Leave);
    }

    #[test]
    fn a_set_applies_only_to_the_lead_it_was_put_on() {
        let cases = [
            ("same lead", Some(0), Some(0), true),
            ("another lead is played", Some(0), Some(1), false),
            ("played lead unknown fails closed", Some(1), None, false),
            ("set lead unknown fails closed", None, Some(0), false),
        ];
        for (what, set, played, want) in cases {
            assert_eq!(set_applies(set, played), want, "{what}");
        }
        assert!(story_allows(0, 0));
        assert!(story_allows(0x1234, 0));
        assert!(story_allows(0x1234, 0x1234));
        assert!(!story_allows(0, 0x5678), "new story outfit steps aside");
        assert!(!story_allows(0x1234, 0x5678), "different story outfit steps aside");
    }

    #[test]
    fn shop_preview_steps_aside_when_kind_was_empty_before_wear() {
        const GRILL: u32 = 40;
        let mut s = SetState::default();
        // Before Wear: top 1 + jeans 2, NO grill. After Wear: top 100 + diamond grill 400.
        s.set(vec![per(500, BODY), clo(100, TOP), clo(400, GRILL)], vec![clo(1, TOP), clo(2, BOTTOM)]);
        // Shop previews panels grill 401: must step aside instead of locking the diamond grill!
        let v = s.gate(&[per(9, BODY), clo(1, TOP), clo(2, BOTTOM), clo(401, GRILL)], &all_choice);
        let got = items(&v);
        assert!(got.contains(&401) && !got.contains(&400), "shop preview grill must show: {got:?}");
        // Leaving shop without buying (no grill in game outfit): worn diamond grill stays.
        let v = s.gate(&[per(9, BODY), clo(1, TOP), clo(2, BOTTOM)], &all_choice);
        assert!(items(&v).contains(&400));
    }

    #[test]
    fn a_take_off_in_the_wheel_gives_the_pieces_up_for_good() {
        const HAT: u32 = 30;
        const GLASSES: u32 = 31;
        // worn: the set's top and hat, the title's usual jeans; the wheel takes the hat off
        let mut s = SetState::default();
        s.set(vec![per(500, BODY), clo(100, TOP), clo(400, HAT)], vec![clo(1, TOP), clo(2, BOTTOM)]);
        let worn = s.worn();
        assert_eq!(worn.iter().map(|p| p.item).collect::<Vec<_>>(), vec![100, 400, 2]);
        let game = [per(9, BODY), clo(100, TOP), clo(2, BOTTOM)];
        let off = removed(&worn, &game);
        assert_eq!(off.iter().map(|p| p.item).collect::<Vec<_>>(), vec![400]);
        assert_eq!(s.released_by(&off, &game), vec![400]);
        // nothing added: another piece makes it the title's own outfit, an empty outfit is left to the rules
        assert!(removed(&worn, &[per(9, BODY), clo(100, TOP), clo(77, GLASSES)]).is_empty());
        assert!(removed(&worn, &[per(9, BODY)]).is_empty());
        // one of two rings off: only that ring goes, the other stays
        let mut r = SetState::default();
        r.set(vec![clo(300, RING), clo(301, RING)], vec![]);
        let game = [clo(301, RING)];
        assert_eq!(r.released_by(&removed(&r.worn(), &game), &game), vec![300]);
    }

    #[test]
    fn car_boot_whole_outfit_drops_old_hat_and_eyewear_and_wheel_takeoff_stays_off() {
        const HAT: u32 = 12;
        const EYEWEAR: u32 = 13;
        let mut s = SetState::default();
        // Wear outfit had Top 100, Shorts 200, Hat 300, Eyewear 400; base before Wear had Top 1, Shorts 2.
        s.set(
            vec![per(500, BODY), clo(100, TOP), clo(200, BOTTOM), clo(300, HAT), clo(400, EYEWEAR)],
            vec![clo(1, TOP), clo(2, BOTTOM)],
        );
        let worn0 = s.worn();
        // Car boot switches to a whole wardrobe outfit: Top 70, Pants 80, Cap 90, NO eyewear.
        let boot = [per(9, BODY), clo(70, TOP), clo(80, BOTTOM), clo(90, HAT)];
        let v = s.gate_with_worn(&boot, &worn0, &all_choice);
        let mut got = items(&v);
        got.sort_unstable();
        assert_eq!(got, vec![70, 80, 90, 500], "whole trunk outfit must not inherit old Wear eyewear or shorts");
        // Quick wheel removes Cap 90 -> game sends Top 70, Pants 80.
        let worn1 = vec![clo(70, TOP), clo(80, BOTTOM), clo(90, HAT)];
        let after_wheel = [per(9, BODY), clo(70, TOP), clo(80, BOTTOM)];
        let off = removed(&worn1, &after_wheel);
        assert_eq!(off, vec![clo(90, HAT)]);
        let rel = s.released_by(&off, &after_wheel);
        assert_eq!(rel, vec![300]);
        s.release_items(&rel);
        // Subsequent redress of the trunk outfit (e.g. checkpoint/cutscene) still keeps Wear eyewear/shorts off.
        let v2 = s.gate_with_worn(&after_wheel, &[clo(70, TOP), clo(80, BOTTOM)], &all_choice);
        let mut got2 = items(&v2);
        got2.sort_unstable();
        assert_eq!(got2, vec![70, 80, 500]);
    }

    #[test]
    fn shop_full_outfit_preview_restores_wear_on_cancel_and_single_buys_keep_other_wear_slots() {
        const HAT: u32 = 12;
        const SHOES: u32 = 14;
        let mut s = SetState::default();
        s.set(
            vec![per(500, BODY), clo(100, TOP), clo(200, BOTTOM), clo(300, HAT), clo(400, SHOES)],
            vec![clo(1, TOP), clo(2, BOTTOM), clo(4, SHOES)],
        );
        let worn0 = s.worn();
        // Shop full-outfit preview (3 new kinds at once) shows cleanly without old Wear hat.
        let preview = [per(9, BODY), clo(70, TOP), clo(80, BOTTOM), clo(90, SHOES)];
        let v = s.gate_with_worn(&preview, &worn0, &all_choice);
        let mut got = items(&v);
        got.sort_unstable();
        assert_eq!(got, vec![70, 80, 90, 500]);
        // Cancel back to base -> Wear outfit returns completely.
        let cancel = [per(9, BODY), clo(1, TOP), clo(2, BOTTOM), clo(4, SHOES)];
        let v_back = s.gate_with_worn(&cancel, &[clo(70, TOP), clo(80, BOTTOM), clo(90, SHOES)], &all_choice);
        let mut got_back = items(&v_back);
        got_back.sort_unstable();
        assert_eq!(got_back, vec![100, 200, 300, 400, 500]);
        // Consecutive single-item shop buys (buy Top 71, then buy Bottom 81) keep Wear Hat 300 and Shoes 400!
        let buy1 = [per(9, BODY), clo(71, TOP), clo(2, BOTTOM), clo(4, SHOES)];
        let v1 = s.gate_with_worn(&buy1, &worn0, &all_choice);
        let mut g1 = items(&v1);
        g1.sort_unstable();
        assert_eq!(g1, vec![71, 200, 300, 400, 500]);
        let worn1 = vec![clo(71, TOP), clo(200, BOTTOM), clo(300, HAT), clo(400, SHOES)];
        let buy2 = [per(9, BODY), clo(71, TOP), clo(81, BOTTOM), clo(4, SHOES)];
        let v2 = s.gate_with_worn(&buy2, &worn1, &all_choice);
        let mut g2 = items(&v2);
        g2.sort_unstable();
        assert_eq!(g2, vec![71, 81, 300, 400, 500]);
    }

    fn grm(item: u32, kind: u32) -> Piece {
        Piece { item, pack: 1, kind, role: Role::Grooming }
    }
    fn grm_var(item: u32, pack: u32, kind: u32) -> Piece {
        Piece { item, pack, kind, role: Role::Grooming }
    }

    #[test]
    fn salon_haircut_and_mirror_restyle_update_by_default_and_trunk_keeps_grooming() {
        const BROWS: u32 = 3;
        const TATTOO: u32 = 4;
        let mut s = SetState::default();
        s.set(
            vec![per(500, BODY), grm_var(501, 1, HAIR), grm(502, BROWS), grm(503, TATTOO), clo(100, TOP), clo(200, BOTTOM)],
            vec![grm_var(8, 1, HAIR), grm(9, BROWS), clo(1, TOP), clo(2, BOTTOM)],
        );
        let worn = s.worn();
        // Cutscene / routine redress sends stock hair 8, stock brows 9, stock clothes 1+2 -> all Wear items stay!
        let cutscene = [per(99, BODY), grm_var(8, 1, HAIR), grm(9, BROWS), clo(1, TOP), clo(2, BOTTOM)];
        let mut got = items(&s.gate_with_worn(&cutscene, &worn, &all_choice));
        got.sort_unstable();
        assert_eq!(got, vec![100, 200, 500, 501, 502, 503]);

        // Salon haircut: new hair 601 steps aside while Wear clothes, brows, tattoo and body stay.
        let salon = [per(99, BODY), grm_var(601, 1, HAIR), grm(9, BROWS), clo(1, TOP), clo(2, BOTTOM)];
        let mut got_salon = items(&s.gate_with_worn(&salon, &worn, &all_choice));
        got_salon.sort_unstable();
        assert_eq!(got_salon, vec![100, 200, 500, 502, 503, 601]);

        // Mirror restyle: same hair item 501 with new pack 2 steps aside cleanly!
        let mirror = [per(99, BODY), grm_var(501, 2, HAIR), grm(9, BROWS), clo(1, TOP), clo(2, BOTTOM)];
        let v_mirror = s.gate_with_worn(&mirror, &worn, &all_choice);
        let Verdict::Replace(pairs) = v_mirror else { panic!("expected Replace") };
        assert!(pairs.contains(&(501, 2)), "mirror restyle pack 2 must win: {pairs:?}");
        assert!(!pairs.contains(&(501, 1)));

        // Trunk / wardrobe outfit (>= 2 new clothing kinds) replaces clothes while keeping Wear hair, brows & tattoos!
        let trunk = [per(99, BODY), grm_var(8, 1, HAIR), grm(9, BROWS), clo(70, TOP), clo(80, BOTTOM)];
        let mut got_trunk = items(&s.gate_with_worn(&trunk, &worn, &all_choice));
        got_trunk.sort_unstable();
        assert_eq!(got_trunk, vec![70, 80, 500, 501, 502, 503]);
    }

    #[test]
    fn keep_wear_look_policy_locks_wear_through_salon_stores_and_trunk() {
        let mut s = SetState::default();
        s.set(
            vec![per(500, BODY), grm(501, HAIR), clo(100, TOP), clo(200, BOTTOM)],
            vec![grm(8, HAIR), clo(1, TOP), clo(2, BOTTOM)],
        );
        let worn = s.worn();
        let locked = GatePolicy { lock_wear: true };
        // Trunk/store/salon all overridden back to Wear look when lock_wear is enabled.
        let everything_new = [per(99, BODY), grm(601, HAIR), clo(70, TOP), clo(80, BOTTOM)];
        let mut got = items(&s.gate_with_policy(&everything_new, &worn, locked, &all_choice));
        got.sort_unstable();
        assert_eq!(got, vec![100, 200, 500, 501]);
    }

    #[test]
    fn consecutive_wear_and_same_item_variant_preserve_title_baseline_through_cutscenes() {
        const HAT: u32 = 30;
        let kind_of = |i: u32| match i {
            8 | 501 | 502 | 601 => HAIR,
            1 | 100 | 101 | 70 => TOP,
            2 | 200 => BOTTOM,
            300 | 301 => HAT,
            _ => i,
        };
        let is_grm = |k: u32| k == HAIR;

        // 1. Wear #1 (H_stock=8 -> H1=501, T_stock=1 -> T1=100, add Hat1=300 over hatless base),
        //    then Wear #2 (H1 -> H2=502, T1 -> T2=101, Hat1 -> Hat2=301).
        let base0 = vec![(8, 1), (1, 1), (2, 1)];
        let wear1 = vec![(501, 1), (100, 1), (2, 1), (300, 1)];
        let before2 = vec![(501, 1), (100, 1), (2, 1), (300, 1)];
        let merged = merge_before_pairs(&wear1, &base0, &before2, &kind_of, &is_grm);
        assert_eq!(merged, vec![(8, 1), (1, 1), (2, 1)], "title baseline preserved; Wear-added hat stays out of base");

        let mut s = SetState::default();
        s.set(
            vec![per(500, BODY), grm_var(502, 1, HAIR), clo(101, TOP), clo(2, BOTTOM), clo(301, HAT)],
            vec![grm_var(8, 1, HAIR), clo(1, TOP), clo(2, BOTTOM)],
        );
        let worn = s.worn();
        // Cutscene sends stock hair 8 + stock top 1 -> H2=502, T2=101 and Hat2=301 ALL survive!
        let cutscene = [per(99, BODY), grm_var(8, 1, HAIR), clo(1, TOP), clo(2, BOTTOM)];
        let mut got = items(&s.gate_with_worn(&cutscene, &worn, &all_choice));
        got.sort_unstable();
        assert_eq!(got, vec![2, 101, 301, 500, 502]);
        // Salon haircut 601 still updates cleanly.
        let salon = [per(99, BODY), grm_var(601, 1, HAIR), clo(1, TOP), clo(2, BOTTOM)];
        let mut got_salon = items(&s.gate_with_worn(&salon, &worn, &all_choice));
        got_salon.sort_unstable();
        assert_eq!(got_salon, vec![2, 101, 301, 500, 601]);

        // 2. Store buy (T_store=70) + salon haircut (H_salon=601) between Wear #1 and Wear #2 updates base!
        let before_after_shop = vec![(601, 1), (70, 1), (2, 1)];
        let merged_shop = merge_before_pairs(&wear1, &base0, &before_after_shop, &kind_of, &is_grm);
        assert_eq!(merged_shop, vec![(601, 1), (70, 1), (2, 1)]);

        // 3. Fur mask hid hair in Wear #1 -> Wear #2 unmasked carries stock hair 8 forward in base.
        let wear_mask = vec![(900, 1), (1, 1), (2, 1)];
        let merged_unmask = merge_before_pairs(&wear_mask, &base0, &wear_mask, &kind_of, &is_grm);
        assert!(merged_unmask.contains(&(8, 1)), "stock hair carried forward: {merged_unmask:?}");

        // 4. Same-item Wear variant (H_stock=8, pack 5) over title (H_stock=8, pack 1):
        //    cutscene passing (8, 1) keeps (8, 5), while mirror passing (8, 9) updates to (8, 9).
        let merged_var = merge_before_pairs(&[(8, 5), (1, 1)], &[(8, 1), (1, 1)], &[(8, 5), (1, 1)], &kind_of, &is_grm);
        assert_eq!(merged_var, vec![(8, 1), (1, 1)]);
        let mut sv = SetState::default();
        sv.set(
            vec![per(500, BODY), grm_var(8, 5, HAIR), clo(100, TOP)],
            vec![grm_var(8, 1, HAIR), clo(1, TOP)],
        );
        let wv = sv.worn();
        let Verdict::Replace(c_pairs) = sv.gate_with_worn(&[per(99, BODY), grm_var(8, 1, HAIR), clo(1, TOP)], &wv, &all_choice) else {
            panic!("cutscene should keep Wear hair variant 5");
        };
        assert!(c_pairs.contains(&(8, 5)) && !c_pairs.contains(&(8, 1)), "{c_pairs:?}");
        let Verdict::Replace(m_pairs) = sv.gate_with_worn(&[per(99, BODY), grm_var(8, 9, HAIR), clo(1, TOP)], &wv, &all_choice) else {
            panic!("mirror restyle should update hair variant to 9");
        };
        assert!(m_pairs.contains(&(8, 9)) && !m_pairs.contains(&(8, 5)), "{m_pairs:?}");
    }
}
