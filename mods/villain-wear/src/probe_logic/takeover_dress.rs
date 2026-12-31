use super::*;

/// The full animal suits' category.
const SUIT_CAT: &str = "Animal Suits";
/// Clothes a full animal suit covers: off while it is worn.
const UNDER_SUIT: [&str; 13] = [
    "T-Shirts & Tops",
    "Shirts",
    "Bras & Bikini Tops",
    "Sweatshirts",
    "Hoodies",
    "Jackets & Coats",
    "Dresses & Jumpsuits",
    "Bodysuits & Swimsuits",
    "Underwear",
    "Pants",
    "Shorts",
    "Skirts",
    "Bikini Bottoms & Leggings",
];

impl Takeover {
    /// An applied preview whose item the worn list did not hold: counted once per preview; DROPPED_AFTER separate
    /// previews make it dropped (`takeover_dropped`: logged and marked, its card stays in the menu).
    pub(super) fn preview_missed(&mut self, item: u32, no: u32, body: u8, log: &mut dyn FnMut(&str, &[(&str, String)])) {
        let key = u64::from(item) | (u64::from(body) << 32);
        if self.dropped_all.contains(&key) {
            return;
        }
        // Protected external add-on layers are never auto-hidden/dropped from the menu on transient readback misses.
        if cac_core::addon::is_protected_item(item) {
            log("takeover_addon_unshown", &[("item", format!("{item:08x}")), ("body", body.to_string())]);
            return;
        }
        // a fur item (or one put on through a crossfit) is never dropped: it only does not show on this body; marked
        if is_fur_or_crossfit(item) {
            if !self.unshown_new.contains(&(item, body)) {
                self.unshown_new.push((item, body));
                log("takeover_fur_unshown", &[("item", format!("{item:08x}")), ("body", body.to_string())]);
            }
            return;
        }
        let n = match self.misses.iter_mut().find(|(k, _, _)| *k == key) {
            Some((_, last, n)) => {
                if *last != no {
                    *last = no;
                    *n = n.saturating_add(1);
                }
                *n
            }
            None => {
                if self.misses.len() >= 1024 {
                    self.misses.remove(0);
                }
                self.misses.push((key, no, 1));
                1
            }
        };
        log("takeover_preview_missing", &[("item", format!("{item:08x}")), ("previews", n.to_string())]);
        if n >= DROPPED_AFTER {
            note_wear_refused(item);
            self.dropped_all.push(key);
            log("takeover_dropped", &[("item", format!("{item:08x}")), ("previews", n.to_string()), ("body", body.to_string())]);
        }
    }

    /// Another worn piece in the tail place (`fur:tail`: tails and animal suits) when `item` is in it: the game drops
    /// one of two clashing pieces itself, which is no preview miss.
    pub(super) fn tail_clash(&self, item: u32, worn: &[u32]) -> Option<u32> {
        let place = |i: u32| self.known_cat(i).filter(|c| slot_group(c) == Some("fur:tail"));
        place(item)?;
        worn.iter().copied().find(|&w| w != item && place(w).is_some())
    }

    /// Whole-outfit dressing is in use for the current stand-in.
    pub fn collection(&self) -> bool {
        self.coll
    }

    /// How one change is dressed (`coll_post`, `takeover_dress_mode`): Ok = piece by piece with this plan and the new
    /// dressed pairs, Err = one whole outfit, for this reason.
    pub(super) fn dress_mode(&mut self, how: Post, item: Option<u32>, look: &[u32], vars: &[(u32, u32)], s: &StandIn, dress: &mut dyn DressLink) -> Result<(SinglePlan, Vec<(u32, u32)>), String> {
        if let Post::Whole(why) = how {
            return Err(why.into());
        }
        if !self.coll_dressed {
            return Err("first_dress".into());
        }
        // a Refresh or settle re-apply changes no piece of the look: only the pieces whose dressed pair
        // changed (or the renewed ones) go on, whatever the shown item is, so the item's own whole-outfit
        // reasons do not apply
        let refresh = matches!(how, Post::Refresh | Post::Renew);
        if !refresh {
            self.change_mode(item, look)?;
        }
        if !SINGLE_DRESS.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("config_off".into());
        }
        if self.parlor_target {
            // Mandy's own pieces must stay off on every capture: the parlor copy keeps whole outfits
            return Err("parlor_copy".into());
        }
        if let Some(why) = self.single_off.as_ref() {
            return Err(format!("single_off_{why}"));
        }
        let Some(prev) = self.coll_pairs.clone() else { return Err("worn_unknown".into()) };
        let Some(next) = dress.dress_pairs(look, vars) else { return Err("no_pairs".into()) };
        let mut force: Vec<u32> = match (how, item) {
            (Post::Again, Some(i)) => vec![i],
            (Post::Renew, _) => self.renew.clone(),
            _ => Vec::new(),
        };
        // Back to the base (`item == None`): a base piece a previewed piece pushed out of another slot (DirectEquipItem
        // can displace a top or bottom of another catalog category) is missing from the worn list read back, and goes
        // on again with the change, piece by piece. Without that list the whole base look goes on.
        if !refresh && item.is_none() {
            match s.worn.as_ref() {
                Some(w) => {
                    let worn = |i: u32| w.contains(&i) || crate::add_items_logic::worn_has_skin_child(w, i) || crate::add_items_logic::worn_has_added_child(w, i);
                    force.extend(next.iter().map(|p| p.0).filter(|&i| !worn(i) && prev.iter().any(|p| p.0 == i)));
                }
                None if prev.iter().any(|p| !next.iter().any(|n| n.0 == p.0)) => return Err("revert_to_base".into()),
                None => {}
            }
        }
        let mtype = s.mtype;
        let plan = single_plan(&prev, &next, &force, &mut |i| dress.category(mtype, cac_core::addon::fit_anchor(i))).map_err(str::to_string)?;
        if plan.add.iter().any(|(i, _)| crate::add_items_logic::is_skin_child(*i) || cac_core::addon::is_protected_item(*i))
            || plan.remove.iter().any(|i| crate::add_items_logic::is_skin_child(*i) || cac_core::addon::is_protected_item(*i))
        {
            return Err("addon_diff".into());
        }
        // a female fur item put on alone is drawn but missing from the worn list, so the readback reverted the Wear
        // (run 12-19 13:00: fffb400c added single, takeover_fur_unshown): fur goes on with the whole outfit.
        if plan.add.iter().any(|(i, _)| crate::add_items_logic::is_fur_child(*i)) {
            return Err("fur_item".into());
        }
        Ok((plan, next))
    }

    /// The pieces the whole outfit just applied put on that the copy did not wear `before` and that are fur or
    /// black-prone: the only ones its settle re-apply re-equips. Not the shown pick: its own colour re-apply
    /// (`colour_due`) re-equips it.
    fn renew_pieces(&self, before: &[u32], pick: Option<u32>) -> Vec<u32> {
        let fur = FUR_ITEMS.get();
        self.coll_pairs
            .iter()
            .flatten()
            .map(|p| p.0)
            .filter(|i| !before.contains(i) && Some(*i) != pick)
            .filter(|i| {
                let card = crate::add_items_logic::fur_card_of(*i);
                fur.is_some_and(|f| f.binary_search(&card).is_ok()) || cac_core::fur::BLACK_PRONE.binary_search(&card).is_ok()
            })
            .collect()
    }

    /// A Refresh settled for the look shown (`item`): dressed again as `Post::Refresh`. One for another look is dropped
    /// (that look is dressed with the new colours anyway).
    fn refresh_now(&mut self, item: Option<u32>, now: u64, log: &mut dyn FnMut(&str, &[(&str, String)])) -> Option<Post> {
        let (due, i, no) = self.refresh_due?;
        if i != item || no != self.preview_no {
            self.refresh_due = None;
            return None;
        }
        if self.coll_job.is_some() || now < due {
            return None;
        }
        self.refresh_due = None;
        log("takeover_refresh", &[("item", item.map_or("-".into(), |i| format!("{i:08x}")))]);
        Some(Post::Refresh)
    }

    /// The shown item's own reasons a change goes on as one whole outfit (`dress_mode`).
    fn change_mode(&mut self, item: Option<u32>, look: &[u32]) -> Result<(), String> {
        if item.is_some_and(is_whole_look) {
            self.whole_next = Some("after_whole_look");
            return Err("whole_look".into());
        }
        // Protected extension layers & synthetic skin children: DirectEquipItem (`single`) ignores some body layers,
        // whereas whole-outfit `collection` equips them cleanly.
        if item.is_some_and(|i| cac_core::addon::is_protected_item(i) || crate::add_items_logic::is_skin_child(i)) {
            return Err("addon_layer".into());
        }
        // Lower-body / underwear / one-piece picks go on piece by piece too (owner 12-20: one item at a time; the
        // whole outfit showed the bare body): what they replace in other slots stays on until the readback shows them
        // worn (`single_step`), and a pick the title does not draw leaves it on (`step_coll`)
        // a piece that shows nudity (cac_core::bare) needs the modesty guard's underwear, which only the whole
        // `collection` post adds (coll_dress::covered): a single swap would show it bare (owner 12-17)
        if !cac_core::addon::is_loaded() && look.iter().any(|i| cac_core::bare::shows_nudity(*i)) {
            return Err("bare_cover".into());
        }
        if let Some(why) = self.whole_next.take() {
            return Err(why.into());
        }
        Ok(())
    }

    /// Full-head fur/mascot masks: strip hair that has no HAT_HAIR_VAR (e.g. NPC hair like Mandy's 0x4f8b73eb)
    /// plus eyelashes and eyebrows so none of them poke through Cat/Fox/Wolf/GS masks.
    /// Hair with HAT_HAIR_VAR stays and gets tucked.
    /// Must be applied identically in both `coll_post` and `TPhase::Idle`'s base comparison so `coll_applied` matches.
    pub(super) fn strip_mask_hair(&self, look: &mut Vec<u32>, mtype: u8, dress: &mut dyn DressLink) {
        if look.iter().any(|i| cac_core::styles::HAIR_HIDING_ITEMS.contains(&crate::add_items_logic::fur_card_of(*i))) {
            let has_hat = |i: u32| self.hat_hair.as_ref().is_some_and(|f| f(i));
            look.retain(|&i| {
                let is_lash_or_brow = BASE_LASH_KITS.contains(&i)
                    || BASE_BROW_KITS.contains(&i)
                    || matches!(dress.category(mtype, i), Some(0xde72_533b | 0x9fa9_b61d | 0xdd78_6bf7 | 0x7c50_ad43))
                    || matches!(
                        self.catalog.as_ref().and_then(|f| f(i)).as_deref(),
                        Some("Lashes" | "Eyebrows" | "Brows")
                    )
                    || matches!(worn_piece_category(i).as_deref(), Some("Lashes" | "Eyebrows" | "Brows"));
                if is_lash_or_brow {
                    return false;
                }
                if has_hat(i) {
                    return true;
                }
                let is_hair = dress.category(mtype, i) == Some(0x864b_03ae)
                    || self.catalog.as_ref().and_then(|f| f(i)).as_deref() == Some("Hairstyles")
                    || worn_piece_category(i).as_deref() == Some("Hairstyles");
                !is_hair
            });
        }
    }

    /// A full animal suit takes the body's clothes off: under the suit fitted to her, a bra or top pokes through the
    /// chest (owner 12-19: "Some random top showing through the fox suit", an Eris cross strap bra under it). Applied
    /// with `strip_mask_hair`, at the same two places.
    pub(super) fn strip_under_suit(&self, look: &mut Vec<u32>) {
        let suits: Vec<u32> = look.iter().copied().filter(|i| self.known_cat(*i).as_deref() == Some(SUIT_CAT)).collect();
        if suits.is_empty() {
            return;
        }
        // the fur fallback bra and briefs stay under a male fit (owner 12-19: nipples flashed through the suit while it
        // moved; their low hashes never out-rank a suit piece), but not under her own fitted copy, which they poke
        // through (owner 12-20 run: bra at the chest, waistband at the back)
        let fitted = suits.iter().any(|&i| crate::add_items_logic::has_female_fur_copy(i));
        look.retain(|i| {
            (!fitted && matches!(*i, FUR_FALLBACK_BRA_F | FUR_FALLBACK_BRIEF_F)) || !self.known_cat(*i).is_some_and(|c| UNDER_SUIT.contains(&c.as_str()))
        });
    }

    /// Whatever was taken off, the body stays: a look without any of Lucia's body parts (every chip removed, a look
    /// saved without them) is an invisible body, so the parts the copy was dressed with come back (owner 12-19). Applied
    /// with `strip_under_suit`, at the same two places.
    pub(super) fn keep_body_parts(&self, look: &mut Vec<u32>) {
        keep_body(look, &cac_core::outfits::LUCIA_BODY, &[&self.own_worn, &self.start, &self.baseline]);
        // a torso without legs or the other way round, on any character
        if let Some(half) = crate::story_body::other_half(look, &known_slot, &[&self.own_worn, &self.start, &self.baseline]) {
            look.push(half);
            look.sort_unstable();
        }
    }

    /// Builds the postable look for `item` (or the base look when `None`), applying `preview_off` hover removal +
    /// modesty cover, mask hair stripping, under-suit stripping, and body-part retention in one shared place.
    fn prepare_look(&mut self, item: Option<u32>, s: &StandIn, dress: &mut dyn DressLink) -> Composed {
        let mut comp = self.compose(item, true, s.mtype, dress);
        if let (None, Some(off)) = (item, self.preview_off) {
            comp.look.retain(|i| *i != off); // a hovered worn chip (PreviewOff)
            if !addon_tab_on() && !cac_core::addon::is_loaded() {
                let off_covered = self
                    .known_cat(off)
                    .as_deref()
                    .is_some_and(|k| UPPER_COVER.contains(&k) || LOWER_COVER.contains(&k));
                if off_covered {
                    cover_bare_pieces(&mut comp.look, edited_body(), &mut |i| self.known_cat(i));
                }
            }
        }
        self.strip_mask_hair(&mut comp.look, s.mtype, dress);
        self.strip_under_suit(&mut comp.look);
        self.keep_body_parts(&mut comp.look);
        comp
    }

    /// Posts one look: the base, or the base with `item` in its slot. Never while another is unanswered. A change
    /// after the first dress is dressed piece by piece when it can be (`dress_mode`), else posted whole to the script.
    pub(super) fn coll_post(&mut self, now: u64, item: Option<u32>, how: Post, s: &StandIn, dress: &mut dyn DressLink, log: &mut dyn FnMut(&str, &[(&str, String)])) {
        let comp = self.prepare_look(item, s, dress);
        self.coll_post_prepared(now, item, how, comp, s, dress, log);
    }

    fn coll_post_prepared(&mut self, now: u64, item: Option<u32>, how: Post, comp: Composed, s: &StandIn, dress: &mut dyn DressLink, log: &mut dyn FnMut(&str, &[(&str, String)])) {
        // the check of the last look is over: once this one is applied the copy wears it, and the old look's pieces
        // would read as missing (owner 12-17 video: a Fox preview made the Cat body "missing" from the base look)
        self.coll_check = None;
        self.hair_waits = 0;
        self.parlor_shown = parlor_on();
        self.addon_tab_shown = addon_tab_on();
        self.mask_hide_tab_shown = mask_hide_tab_on();
        self.capture_updo_shown = capture_updo_on();
        self.capture_shirtless_shown = capture_shirtless_on();
        let Composed { mut look, replaced, stripped } = comp;
        // the newest piece takes its game slot from older ones before the dress (owner 12-17: a Random jacket over
        // coveralls left her bare): the modesty guard then sees what will really be worn and covers it in the same dress
        if !cac_core::addon::is_loaded() && !crate::capture::is_on() && !crate::model_swap::foreign_catalog() {
            let mtype = s.mtype;
            let newest = std::mem::take(&mut self.newest_on);
            if !newest.is_empty() {
                self.checked_new = newest.clone();
            }
            let lost = slot_losers(&look, &newest, &mut |i| dress.category(mtype, i), &|i| self.known_cat(i));
            if !lost.is_empty() {
                // a kind change's losers leave the base: Wear and every later look go without them
                look.retain(|i| !lost.contains(i));
                self.baseline.retain(|i| !lost.contains(i));
                self.base_vars.retain(|(i, _)| !lost.contains(i));
                log("takeover_slot_taken", &[("by", item_list(&newest)), ("items", item_list(&lost))]);
            }
            let shown: Vec<u32> = item.filter(|p| !cac_core::outfits::is_outfit(*p) && !cac_core::addon::is_preset(*p)).into_iter().collect();
            let lost = slot_losers(&look, &shown, &mut |i| dress.category(mtype, i), &|i| self.known_cat(i));
            if !lost.is_empty() {
                look.retain(|i| !lost.contains(i));
                log("takeover_slot_taken", &[("by", item_list(&shown)), ("items", item_list(&lost))]);
            }
        }
        self.coll_seq = self.coll_seq.wrapping_add(1).max(1);
        let seq = self.coll_seq;
        if !self.coll_dressed && item.is_none() {
            log("takeover_dressing", &[("base", self.baseline.len().to_string()), ("own", self.own_worn.len().to_string()), ("mode", "collection".into())]);
        }
        log(
            "takeover_coll_post",
            &[
                ("seq", seq.to_string()),
                ("item", item.map_or("-".into(), |i| format!("{i:08x}"))),
                ("pieces", look.len().to_string()),
                ("replaced", if replaced.is_empty() { "-".into() } else { item_list(&replaced) }),
                ("stripped", if stripped.is_empty() { "-".into() } else { item_list(&stripped) }),
            ],
        );
        let vars = self.post_vars_for(&look, item);
        if let Some((i, v)) = self.pick_style.filter(|(i, v)| Some(*i) == item && *v != 0) {
            log("takeover_style", &[("seq", seq.to_string()), ("item", format!("{i:08x}")), ("var", format!("{v:08x}"))]);
        }
        if let Some(o) = item.filter(|i| cac_core::outfits::is_outfit(*i)) {
            log("outfit_preview", &[("seq", seq.to_string()), ("outfit", format!("{o:08x}")), ("pieces", look.len().to_string()), ("vars", vars.len().to_string()), ("replaced", replaced.len().to_string())]);
        }
        // the look the copy already wears, asked again (`bump_takeover_pick` re-picks a kept piece after a colour child
        // was made): a Refresh, only changed pairs go on, never the whole outfit its item would otherwise ask for
        let how = if how == Post::Change && self.coll_applied.as_ref().is_some_and(|(l, v)| *l == look && *v == vars) { Post::Refresh } else { how };
        let refresh = matches!(how, Post::Refresh | Post::Renew);
        let single = match self.dress_mode(how, item, &look, &vars, s, dress) {
            Ok((plan, _)) if refresh && plan.add.is_empty() && plan.remove.is_empty() => {
                // nothing the copy wears changed: nothing is applied (owner 12-20)
                log("takeover_refresh_unchanged", &[("seq", seq.to_string()), ("item", item.map_or("-".into(), |i| format!("{i:08x}"))), ("how", format!("{how:?}"))]);
                return;
            }
            Ok((plan, pairs)) => {
                log(
                    "takeover_dress_mode",
                    &[
                        ("seq", seq.to_string()),
                        ("item", item.map_or("-".into(), |i| format!("{i:08x}"))),
                        ("dress_mode", "single".into()),
                        ("reason", match how { Post::Again => "reequip", Post::Refresh => "refresh", Post::Renew => "renew", _ => "change" }.into()),
                        ("add", if plan.add.is_empty() { "-".into() } else { plan.add.iter().map(|(i, v)| format!("{i:08x}:{v:08x}")).collect::<Vec<_>>().join(",") }),
                        ("remove", if plan.remove.is_empty() { "-".into() } else { item_list(&plan.remove) }),
                        ("swap", if plan.swap.is_empty() { "-".into() } else { item_list(&plan.swap) }),
                    ],
                );
                Some(SingleWork { ped: s.ped, plan, pairs, requested: false, ahead: 0, layers: false })
            }
            // a settle re-apply that single equips cannot make is not made whole: only while single dressing is off for
            // this copy (config, the parlor copy, refused equips) does it stay the whole re-dress it was
            Err(why) if how == Post::Renew && !(why == "config_off" || why == "parlor_copy" || why.starts_with("single_off")) => {
                log("takeover_renew_skipped", &[("seq", seq.to_string()), ("reason", clean(&why)), ("items", item_list(&self.renew))]);
                return;
            }
            Err(why) => {
                log("takeover_dress_mode", &[("seq", seq.to_string()), ("item", item.map_or("-".into(), |i| format!("{i:08x}"))), ("dress_mode", "collection".into()), ("reason", clean(&why)), ("pieces", look.len().to_string())]);
                dress.post_vars(seq, s.ped, &look, &vars);
                None
            }
        };
        let redress = how == Post::Renew;
        self.coll_job = Some(CollJob { seq, item, look, vars, since: now, single, redress });
    }

    /// One tick of a change dressed piece by piece (`SingleWork`): the added pieces' assets are asked for, and once all
    /// are resident the lacking pieces come off and the added ones go on, one DirectEquipItem each. The answer is the
    /// script's would be: Applied when done, Failed (the change then goes whole-outfit) when a piece is refused or does
    /// not load in SINGLE_LOAD_MS. Err(()) = a game call faulted (the takeover stops).
    pub(super) fn single_step(&mut self, now: u64, game: &mut dyn Game, dress: &mut dyn DressLink, log: &mut dyn FnMut(&str, &[(&str, String)])) -> Result<DressAnswer, ()> {
        let Some(job) = self.coll_job.as_mut() else { return Ok(DressAnswer::Pending) };
        let since = job.since;
        let Some(w) = job.single.as_mut() else { return Ok(DressAnswer::Pending) };
        if !w.requested {
            for &p in &w.plan.add {
                match game.request(pair_piece(p)) {
                    Ok(()) => {}
                    Err(GameError::Fault(_)) => return Err(()),
                    Err(GameError::NotReady) if now.saturating_sub(since) <= SINGLE_LOAD_MS => return Ok(DressAnswer::Pending),
                    Err(e) => return Ok(DressAnswer::Failed(format!("request {:08x}: {e:?}", p.0))),
                }
            }
            w.requested = true;
            // the pieces' own outfit request too: they go on with their colour layers loaded, the rest of the look
            // is not asked again (owner 12-20: one item at a time)
            w.ahead = dress.load_pieces(w.ped, &w.plan.add);
            w.layers = w.ahead == 0;
            return Ok(DressAnswer::Pending);
        }
        for &p in &w.plan.add {
            match game.resident(pair_piece(p)) {
                Ok(true) => {}
                Ok(false) | Err(GameError::NotReady) => {
                    if now.saturating_sub(since) > SINGLE_LOAD_MS {
                        return Ok(DressAnswer::Failed(format!("not_resident {:08x}", p.0)));
                    }
                    return Ok(DressAnswer::Pending);
                }
                Err(GameError::Fault(_)) => return Err(()),
                Err(e) => return Ok(DressAnswer::Failed(format!("resident {:08x}: {e:?}", p.0))),
            }
        }
        if !w.layers {
            match dress.pieces_loaded(w.ahead) {
                Some(false) if now.saturating_sub(since) <= SINGLE_LOAD_MS => return Ok(DressAnswer::Pending),
                // late: the pieces go on as they are (never the whole outfit for it)
                Some(false) => log("takeover_single_layers_late", &[("items", w.plan.add.iter().map(|(i, _)| format!("{i:08x}")).collect::<Vec<_>>().join(","))]),
                _ => {}
            }
            w.layers = true;
        }
        let plan = w.plan.clone();
        // a change that puts something on leaves what it replaces in other slots on until the readback shows it worn
        // (`step_coll`): no frame between the calls without either (ExtendedShops keeps the old pieces until the new
        // look applies). Only a change that puts nothing on takes pieces off here.
        let off: &[u32] = if plan.add.is_empty() { &plan.remove } else { &[] };
        for &r in off {
            match game.unequip(r) {
                Ok(()) => {}
                Err(GameError::Fault(_)) => return Err(()),
                Err(e) => {
                    log("takeover_single_off_failed", &[("item", format!("{r:08x}")), ("why", clean(&format!("{e:?}")))]);
                    return Ok(DressAnswer::Failed(format!("unequip {r:08x}: {e:?}")));
                }
            }
        }
        for &p in &plan.add {
            match game.equip(pair_piece(p)) {
                Ok(()) => {}
                Err(GameError::Fault(_)) => return Err(()),
                Err(e) => {
                    log("takeover_single_refused", &[("item", format!("{:08x}", p.0)), ("var", format!("{:08x}", p.1)), ("why", clean(&format!("{e:?}"))), ("worn_pairs", self.coll_pairs.as_ref().map_or(0, |v| v.len()).to_string())]);
                    // run 10: a copy that refused one equip refused every later one; whole outfits from now on
                    if matches!(e, GameError::Refused(_)) {
                        self.single_off = Some("refused".into());
                    }
                    return Ok(DressAnswer::Failed(format!("equip {:08x}: {e:?}", p.0)));
                }
            }
        }
        Ok(DressAnswer::Applied { asked: plan.add.len() as u32, refused: 0 })
    }

    /// Back to piece by piece for this stand-in (logged); the per-piece path dresses it as before.
    pub(super) fn coll_fallback(&mut self, why: &str, log: &mut dyn FnMut(&str, &[(&str, String)])) {
        if self.parlor_target && self.parlor_refused.is_none() {
            // piece by piece would put Lucia's base pieces back on Mandy: the parlor copy is given up instead
            self.parlor_refused = Some(format!("whole-outfit dressing stopped: {why}"));
            log("parlor_refused", &[("why", clean(&format!("collection_fallback_{why}")))]);
        }
        self.coll = false;
        self.coll_job = None;
        self.coll_check = None;
        self.phase = TPhase::Idle;
        self.not_ready = 0;
        log("takeover_coll_fallback", &[("reason", clean(why))]);
        self.dressing = if !self.coll_dressed && self.baseline != self.own_worn { DRESS_TICKS } else { 0 };
        if self.dressing > 0 {
            log("takeover_dressing", &[("base", self.baseline.len().to_string()), ("own", self.own_worn.len().to_string()), ("mode", "per_piece".into())]);
        }
    }

    /// One takeover tick in whole-outfit mode: never an equip or unequip; every change is one look posted to the copy's
    /// script, which builds an outfit collection, waits for it to load and applies it in one call. The base look goes
    /// on first, previews only after it. An equip queue that refuses piece number 57 (run 10) is not involved: every look
    /// replaces the whole outfit, so the copy never wears more than base + 1 pieces (UNVERIFIED in game: that an applied
    /// collection replaces rather than adds; Modmee's Naked strips clothes this way).
    pub(super) fn step_coll(&mut self, now: u64, s: &StandIn, who: (usize, u32), fit: &mut dyn FnMut(u8, u32) -> FitAnswer, game: &mut dyn Game, dress: &mut dyn DressLink, log: &mut dyn FnMut(&str, &[(&str, String)])) {
        if std::mem::take(&mut self.refresh_wanted) {
            let shown = match self.phase {
                TPhase::Requesting { item, .. } | TPhase::Showing { item, .. } => Some(item),
                _ => None,
            };
            self.refresh_due = Some((now + REFRESH_SETTLE_MS, shown, self.preview_no));
        }
        // what the game made of the last applied look, said once
        if let (Some((at, shown, look)), Some(w)) = (self.coll_check.clone(), s.worn.as_ref()) {
            if now >= at {
                let missing: Vec<u32> = look
                    .iter()
                    .copied()
                    .filter(|i| !w.contains(i) && !crate::add_items_logic::worn_has_skin_child(w, *i))
                    // a piece in custom colours is worn as its colourway child: not missing (owner 12-17: the Cat
                    // body left the base look after a colour pick and the suit vanished on the next Back)
                    .filter(|i| !crate::add_items_logic::worn_has_added_child(w, *i))
                    .collect();
                let extra: Vec<u32> = w.iter().copied().filter(|i| !look.contains(i)).collect();
                let first6 = |v: &[u32]| if v.is_empty() { "-".to_string() } else { item_list(&v[..v.len().min(6)]) };
                log(
                    "takeover_coll_worn",
                    &[
                        ("look", look.len().to_string()),
                        ("worn", w.len().to_string()),
                        ("missing", missing.len().to_string()),
                        ("extra", extra.len().to_string()),
                        ("missing_ids", first6(&missing)),
                        ("extra_ids", first6(&extra)),
                    ],
                );
                self.coll_check = None;
                // a character's own outfit the title left pieces off: their underwear from now on, so never bare (owner 12-16)
                if !missing.is_empty() && crate::model_swap::foreign_catalog() && !cac_core::addon::is_loaded() && !crate::capture::is_on() && crate::coll_dress::under_npc(true) {
                    log("takeover_npc_underwear", &[("missing", item_list(&missing[..missing.len().min(6)]))]);
                    return self.coll_post(now, shown.map(|(i, _)| i), Post::Whole("npc_underwear"), s, dress, log);
                }
                // a piece just put on (a Random look, a card's kind change) that the title left off is known bad on this
                // body: Random leaves it out until it is picked again; its card is never hidden (owner 12-23) (owner 12-17: "remove known bad items from random").
                // Older base pieces never are (owner 12-17: banned shorts stayed off after the menu reopened); pieces that
                // lost their slot to a newer one already left the look before the dress (`slot_losers`)
                if !cac_core::addon::is_loaded() && !crate::capture::is_on() && !crate::model_swap::foreign_catalog() {
                    let bad: Vec<u32> = missing.iter().copied().filter(|i| self.checked_new.contains(i) && self.known_cat(*i).is_some_and(|c| covers_body(&c))).collect();
                    if note_undrawn_cover(&bad) {
                        log("takeover_new_undrawn", &[("items", item_list(&bad))]);
                    }
                }
                // base clothes the title left off (slot unknown before the dress, or refused) leave the base and the look
                // goes on again, so the underwear covers what they left bare. Never a session ban: the same piece is
                // worn again whenever it is picked (owner 12-17: banned shorts stayed off after the menu reopened)
                if !cac_core::addon::is_loaded() && !crate::capture::is_on() && !crate::model_swap::foreign_catalog() {
                    let bare: Vec<u32> = missing.iter().copied().filter(|i| self.baseline.contains(i) && self.known_cat(*i).is_some_and(|c| covers_body(&c))).collect();
                    if !bare.is_empty() {
                        self.baseline.retain(|i| !bare.contains(i));
                        self.base_vars.retain(|(i, _)| !bare.contains(i));
                        log("takeover_cover_missing", &[("items", item_list(&bare))]);
                        return self.coll_post(now, shown.map(|(i, _)| i), Post::Whole("cover_missing"), s, dress, log);
                    }
                }
                // a hairstyle the readback lacks. The worn list can be late, so it is read again first. One that never
                // showed on this body gives way to the lead's own hair until it is picked again (owner 12-16: Random
                // character gave bald NPC looks). One worn earlier stays the choice: the look goes on again once (dexter
                // 12-23: hair reset when changing clothes). A picked one is left to the revert below, which takes only
                // the pick off. A hairstyle under a hat or mask is hidden by the slot clash: nothing to do.
                if !crate::capture::is_on() && !crate::model_swap::foreign_catalog() {
                    let is_hair = |i: u32| self.known_cat(i).as_deref() == Some("Hairstyles");
                    let gone: Vec<u32> = missing.iter().copied().filter(|&i| is_hair(i)).collect();
                    if let Some(own) = self.own_worn.iter().copied().find(|&i| is_hair(i) && !gone.contains(&i)) {
                        LEAD_HAIR.store(own, std::sync::atomic::Ordering::Relaxed);
                    }
                    let worn_hair: Vec<u32> = look.iter().copied().filter(|&i| is_hair(i) && !gone.contains(&i)).collect();
                    for i in worn_hair {
                        self.hair_seen.retain(|h| h.0 != i);
                        self.hair_seen.push((i, false));
                    }
                    let headwear = look.iter().any(|i| self.known_cat(*i).is_some_and(|c| is_headwear_cat(&c)));
                    let known = undrawn_items();
                    let gone: Vec<u32> = gone.into_iter().filter(|i| !headwear && !known.contains(i)).collect();
                    if !gone.is_empty() && self.hair_waits < HAIR_WAITS {
                        self.hair_waits += 1;
                        self.coll_check = Some((now + COLL_CHECK_MS, shown, look));
                        return;
                    }
                    let kept = gone.into_iter().filter(|i| shown.map(|s| s.0) != Some(*i));
                    let (seen, never): (Vec<u32>, Vec<u32>) = kept.partition(|i| self.own_worn.contains(i) || self.hair_seen.iter().any(|h| h.0 == *i));
                    let again: Vec<u32> = seen.into_iter().filter(|i| !self.hair_seen.contains(&(*i, true))).collect();
                    let learned = note_undrawn_cover(&never);
                    if learned || !again.is_empty() {
                        for &i in &again {
                            self.hair_seen.retain(|h| h.0 != i);
                            self.hair_seen.push((i, true));
                        }
                        log("takeover_hair_missing", &[("never_shown", item_list(&never)), ("dressed_again", item_list(&again))]);
                        return self.coll_post(now, shown.map(|(i, _)| i), Post::Whole("hair_missing"), s, dress, log);
                    }
                }
                // a single change's replaced pieces (same slot: the game did not swap them itself; other slots: left on
                // until now) come off once the pick shows. A pick the title did not draw leaves them on: the copy never
                // stands without them, and the revert below takes only the pick off.
                let left = std::mem::take(&mut self.single_swap);
                let undrawn = shown.is_some_and(|(i, _)| missing.contains(&i) && !is_whole_look(i));
                let left: Vec<u32> = if undrawn {
                    Vec::new()
                } else {
                    if let Some(p) = self.coll_pairs.as_mut() {
                        p.retain(|x| !left.contains(&x.0));
                    }
                    left.into_iter().filter(|i| w.contains(i)).collect()
                };
                if !left.is_empty() {
                    log("takeover_single_swap_left", &[("items", item_list(&left))]);
                    for x in left {
                        match game.unequip(x) {
                            Ok(()) => {}
                            Err(GameError::Fault(_)) => return self.stop("fault", log),
                            Err(e) => log("takeover_single_off_failed", &[("item", format!("{x:08x}")), ("why", clean(&format!("{e:?}")))]),
                        }
                    }
                }
                // the parlor copy: none of Mandy's own tattoos may be left after an apply (owner: "remove Mandy's own
                // tattoos before each capture")
                if let Some(p) = self.parlor.as_ref().filter(|_| self.parlor_target) {
                    let left: Vec<u32> = p.own_tattoos.iter().copied().filter(|i| w.contains(i)).collect();
                    log("parlor_worn", &[("own_tattoos_left", left.len().to_string()), ("left_ids", first6(&left)), ("item", shown.map_or("-".into(), |(i, _)| format!("{i:08x}")))]);
                }
                if let Some((item, no)) = shown {
                    if !missing.contains(&item) || is_whole_look(item) {
                        self.miss_pending = None;
                    } else if let Some(other) = self.tail_clash(item, w) {
                        // a suit / tail clash the game settled itself: not a preview miss
                        self.miss_pending = None;
                        log("takeover_clash_not_missed", &[("item", format!("{item:08x}")), ("with", format!("{other:08x}"))]);
                    } else {
                        // owner 12-13: the first lacking readback (a second after the title applied it) counts; the
                        // copy must not stand bare while a second look is waited for
                        self.miss_pending = None;
                        self.preview_missed(item, no, body_byte(), log);
                        // owner 12-13: a try-on the title does not draw never leaves the copy bare; it goes back to
                        // the base (what is worn plus the last kept choices): the pieces it would have replaced are
                        // still on, so only the pick comes off, and a base piece it pushed out goes on again
                        // (`dress_mode`), piece by piece (owner 12-20). The same pick is never adopted again
                        // (`pick_seq`), so this does not loop.
                        // (only while that readback is still about the preview on the copy: a newer pick, or a look in
                        // flight for the same item in another style, is not undone by the older readback)
                        if not_drawn_revert(self.pinned, item, no, self.preview_no, self.coll_job.is_some()) {
                            self.pinned = None;
                            self.pending_keep = None;
                            self.not_ready = 0;
                            self.idx = self.items.len();
                            self.phase = TPhase::Idle;
                            self.coll_applied = None;
                            log("takeover_not_drawn_reverted", &[("item", format!("{item:08x}")), ("base", self.baseline.len().to_string())]);
                        }
                    }
                }
            }
        }
        // the answer to the look in flight
        if let Some(job) = self.coll_job.clone() {
            let answer = if job.single.is_some() {
                let a = self.single_step(now, game, dress, log);
                let ahead = self.coll_job.as_ref().and_then(|j| j.single.as_ref()).map_or(0, |w| w.ahead);
                if !matches!(a, Ok(DressAnswer::Pending)) {
                    dress.release_pieces(ahead);
                }
                match a {
                    Err(()) => return self.stop("fault", log),
                    Ok(a) => a,
                }
            } else {
                dress.poll(job.seq)
            };
            match answer {
                DressAnswer::Pending => {
                    if now.saturating_sub(job.since) > COLL_ANSWER_MS {
                        self.coll_stalled = true;
                        self.coll_fallback("no_answer_from_the_copy_script", log);
                    }
                    return;
                }
                DressAnswer::Applied { asked, refused } => {
                    self.coll_job = None;
                    let mode = if job.single.is_some() { "single" } else { "collection" };
                    log(
                        "takeover_coll_applied",
                        &[
                            ("seq", job.seq.to_string()),
                            ("item", job.item.map_or("-".into(), |i| format!("{i:08x}"))),
                            ("pieces", asked.to_string()),
                            ("refused", refused.to_string()),
                            ("wait_ms", now.saturating_sub(job.since).to_string()),
                            ("dress_mode", mode.into()),
                        ],
                    );
                    // what the copy wore before this look, for the settle re-apply's new pieces
                    let before: Vec<u32> = self.coll_pairs.as_ref().map(|p| p.iter().map(|x| x.0).collect()).unwrap_or_default();
                    // what the copy wears now, for the next change's diff
                    match job.single.as_ref() {
                        Some(w) => {
                            // a change that put something on left what it replaces in other slots on (`single_step`):
                            // still worn until the readback takes it off
                            let mut pairs = w.pairs.clone();
                            let mut left = w.plan.swap.clone();
                            if !w.plan.add.is_empty() {
                                pairs.extend(self.coll_pairs.iter().flatten().filter(|p| w.plan.remove.contains(&p.0)).copied());
                                left.extend(&w.plan.remove);
                            }
                            self.coll_pairs = Some(pairs);
                            self.single_swap = left;
                        }
                        None => {
                            self.coll_pairs = dress.dress_pairs(&job.look, &job.vars);
                            self.single_swap.clear();
                        }
                    }
                    // a whole outfit, once settled: its new fur or black-prone pieces go on again, each alone (some go on
                    // black the first time, owner 12-16; DK s5 fix 2). Never after a change dressed piece by piece (its
                    // pieces went on with their layers loaded, `load_pieces`) and never the whole outfit again (owner
                    // 12-20: the flash of the bare body). Whole only while single dressing is off for this copy. Not a
                    // character's own outfits: rebuilt from the list, the title refuses some of their pieces (owner 12-16
                    // video: a police officer dressed whole, then bare after the second dress)
                    // (a change piece by piece leaves an earlier whole outfit's pending re-apply as it is)
                    if job.single.is_none() {
                        let whole = !job.redress && !crate::model_swap::foreign_catalog();
                        self.renew = if whole { self.renew_pieces(&before, job.item) } else { Vec::new() };
                        let single_off = !SINGLE_DRESS.load(std::sync::atomic::Ordering::Relaxed) || self.parlor_target || self.single_off.is_some();
                        self.recolour = (whole && (single_off || !self.renew.is_empty())).then_some((now + RECOLOUR_MS, job.item, self.preview_no));
                    }
                    if self.miss_pending.map(|p| p.0) != job.item {
                        self.miss_pending = None;
                    }
                    if !(job.redress && job.single.is_some()) {
                        self.coll_check = Some((now + COLL_CHECK_MS, job.item.map(|i| (i, self.preview_no)), job.look.clone()));
                    }
                    self.coll_applied = Some((job.look, job.vars));
                    match job.item {
                        None => {
                            self.worn_by_us = None;
                            if !self.coll_dressed {
                                self.coll_dressed = true;
                                log("takeover_dressed", &[("mode", "collection".into()), ("pieces", asked.to_string()), ("refused", refused.to_string())]);
                            }
                        }
                        Some(item) => {
                            // Only restore base outfit if ALL pieces of a whole-look preview were refused.
                            if asked > 0 && refused >= asked && is_whole_look(item) && !addon_tab_on() {
                                log("takeover_preview_refused_restore", &[("item", format!("{item:08x}")), ("refused", refused.to_string())]);
                                self.failed(item, "collection", GameError::Refused("preview_all_refused"), log);
                                return self.coll_post(now, None, Post::Whole("preview_refused"), s, dress, log);
                            }
                            self.worn_by_us = Some((item, who));
                            if !self.ours.contains(&item) {
                                self.ours.push(item);
                            }
                            if let TPhase::Requesting { item: i, since } = self.phase {
                                if i == item {
                                    self.not_ready = 0;
                                    self.phase = TPhase::Showing { item, since: now, equipped: now, reequips: 0 };
                                    log("takeover_shown", &[("item", format!("{item:08x}")), ("ped", format!("0x{:x}", s.ped)), ("wait_ms", now.saturating_sub(since).to_string()), ("mode", mode.into())]);
                                }
                            }
                            // else: a pick replaced while it loaded; the next look follows below
                        }
                    }
                    return; // the next tick reads the dressed list
                }
                DressAnswer::Failed(why) if job.single.is_some() => {
                    // the same look whole: nothing of a half-done change is left (the collection replaces the outfit)
                    self.coll_job = None;
                    log("takeover_single_failed", &[("seq", job.seq.to_string()), ("item", job.item.map_or("-".into(), |i| format!("{i:08x}"))), ("why", clean(&why)), ("wait_ms", now.saturating_sub(job.since).to_string())]);
                    self.coll_pairs = None;
                    return self.coll_post(now, job.item, Post::Whole("single_failed"), s, dress, log);
                }
                DressAnswer::Failed(why) => {
                    self.coll_job = None;
                    log("takeover_coll_failed", &[("seq", job.seq.to_string()), ("item", job.item.map_or("-".into(), |i| format!("{i:08x}"))), ("why", clean(&why))]);
                    match job.item {
                        None => {
                            self.coll_base_fails += 1;
                            if self.coll_base_fails >= COLL_BASE_FAILS {
                                self.coll_fallback("base_look_failed", log);
                            }
                        }
                        Some(item) => {
                            let on_it = matches!(self.phase, TPhase::Requesting { item: i, .. } | TPhase::Showing { item: i, .. } if i == item);
                            if on_it {
                                self.failed(item, "collection", GameError::Refused("collection_apply_failed"), log);
                            }
                        }
                    }
                    return;
                }
                DressAnswer::Unavailable(why) => {
                    self.coll_off = Some(why.clone());
                    return self.coll_fallback(&why, log);
                }
            }
        }
        // the player's outfit first, whole, before any preview
        if !self.coll_dressed {
            return self.coll_post(now, None, Post::Whole("first_dress"), s, dress, log);
        }
        match self.phase.clone() {
            TPhase::Stopped(_) => {}
            TPhase::Requesting { .. } => {
                // its look was dropped (the copy was out of sight): asked again from Idle
                self.phase = TPhase::Idle;
            }
            TPhase::Showing { item, since, equipped, reequips } => {
                if self.pinned.is_none() && now.saturating_sub(since) >= self.cycle_ms {
                    self.idx += 1;
                    self.phase = TPhase::Idle;
                    return;
                }
                // parlor mode, add-on tab strip, or a re-post asked for (`MAT_OVERRIDE_DIRTY`): re-show current pick once
                let mat_dirty = self.coll_job.is_none() && MAT_OVERRIDE_DIRTY.swap(false, std::sync::atomic::Ordering::AcqRel);
                let shirtless_flip = capture_shirtless_on() != self.capture_shirtless_shown;
                if (parlor_on() != self.parlor_shown || addon_tab_on() != self.addon_tab_shown || mask_hide_tab_on() != self.mask_hide_tab_shown || capture_updo_on() != self.capture_updo_shown || shirtless_flip || mat_dirty) && self.coll_job.is_none() {
                    log("takeover_parlor", &[("on", parlor_on().to_string()), ("addon_tab", addon_tab_on().to_string()), ("updo", capture_updo_on().to_string()), ("shirtless", capture_shirtless_on().to_string()), ("mat_dirty", mat_dirty.to_string()), ("item", format!("{item:08x}"))]);
                    return self.coll_post(now, Some(item), if mat_dirty { Post::Whole("repost") } else if shirtless_flip { Post::Whole("shirtless") } else { Post::Change }, s, dress, log);
                }
                // a whole outfit settled: its new fur or black-prone pieces again, each alone (the base look's too: its
                // pieces stay on under the pick, and only those still in the look shown are put on)
                if self.coll_job.is_none() && self.recolour.is_some_and(|(due, i, no)| ((i == Some(item) && no == self.preview_no) || i.is_none()) && now >= due) {
                    self.recolour = None;
                    log("takeover_recolour", &[("item", format!("{item:08x}")), ("items", item_list(&self.renew))]);
                    return self.coll_post(now, Some(item), Post::Renew, s, dress, log);
                }
                if let Some(how) = self.refresh_now(Some(item), now, log) {
                    return self.coll_post(now, Some(item), how, s, dress, log);
                }
                // the card capture's next item: prefetch its whole collection only when whole-outfit mode is active
                // (when single-item dressing is on, DirectEquipItem equips the piece directly and avoids whole-collection slot collisions)
                let next = TAKEOVER_PREFETCH.load(std::sync::atomic::Ordering::Relaxed);
                if (!SINGLE_DRESS.load(std::sync::atomic::Ordering::Relaxed) || self.parlor_target)
                    && next != 0
                    && next != item
                    && self.pinned == Some(item)
                    && self.prefetched != Some(next)
                    && !is_whole_look(next)
                    && !cac_core::outfits::is_outfit(next)
                {
                    self.prefetched = Some(next);
                    let look = self.compose(Some(next), true, s.mtype, dress).look;
                    let vars = self.post_vars_for(&look, Some(next));
                    log("takeover_prefetch", &[("item", format!("{next:08x}")), ("pieces", look.len().to_string())]);
                    dress.prefetch(s.ped, &look, &vars);
                }
                let gone = !is_whole_look(item)
                    && s.worn
                        .as_ref()
                        .is_some_and(|w| !w.contains(&item) && !crate::add_items_logic::worn_has_skin_child(w, item) && !crate::add_items_logic::worn_has_added_child(w, item));
                let grillz_rev = crate::grillz_logic::tint_revision();
                if self.coll_job.is_none()
                    && !is_whole_look(item)
                    && crate::grillz_logic::is_recolorable_grill(item)
                    && grillz_rev != self.last_grillz_rev
                    && now.saturating_sub(self.last_grillz_reapply_ms) >= 120
                {
                    self.last_grillz_rev = grillz_rev;
                    self.last_grillz_reapply_ms = now;
                    log("takeover_grillz_tint_reapply", &[("item", format!("{item:08x}")), ("rev", grillz_rev.to_string())]);
                    self.whole_next = Some("grillz_tint");
                    self.phase = TPhase::Showing { item, since, equipped: now, reequips };
                    return self.coll_post(now, Some(item), Post::Again, s, dress, log);
                }
                if self.coll_job.is_none() && !is_whole_look(item) && self.colour_due(item, gone, now.saturating_sub(equipped)) {
                    self.colour_redone = Some((item, self.preview_no));
                    // owner 12-12 ("only apply the current item, not recreate the entire model"): the one colour
                    // re-apply re-equips the pick alone (dress_mode falls back to a whole outfit when single equips are off)
                    log("takeover_colour_reapply", &[("item", format!("{item:08x}")), ("after_ms", now.saturating_sub(equipped).to_string()), ("mode", "single".into())]);
                    self.phase = TPhase::Showing { item, since, equipped: now, reequips };
                    return self.coll_post(now, Some(item), Post::Again, s, dress, log);
                }
                if !gone || now.saturating_sub(equipped) < TAKEOVER_REEQUIP_MS {
                    return;
                }
                if reequips >= TAKEOVER_MAX_REEQUIP_COLL {
                    return self.failed(item, "reequip", GameError::Refused("not_worn_after_reapply"), log);
                }
                self.phase = TPhase::Showing { item, since, equipped: now, reequips: reequips + 1 };
                log("takeover_reequip", &[("item", format!("{item:08x}")), ("n", (reequips + 1).to_string()), ("mode", "collection".into())]);
                self.coll_post(now, Some(item), Post::Again, s, dress, log);
            }
            TPhase::Idle => {
                let grillz_rev = crate::grillz_logic::tint_revision();
                if grillz_rev != self.last_grillz_rev
                    && self.coll_job.is_none()
                    && now.saturating_sub(self.last_grillz_reapply_ms) >= 120
                {
                    self.last_grillz_rev = grillz_rev;
                    if let Some(&g_item) = s
                        .worn
                        .as_ref()
                        .and_then(|w| w.iter().find(|&&it| crate::grillz_logic::is_recolorable_grill(it)))
                    {
                        self.last_grillz_reapply_ms = now;
                        log("takeover_grillz_tint_reapply", &[("item", format!("{g_item:08x}")), ("rev", grillz_rev.to_string())]);
                        self.whole_next = Some("grillz_tint");
                        return self.coll_post(now, Some(g_item), Post::Again, s, dress, log);
                    }
                }
                if self.pinned.is_none() && (capture_updo_on() != self.capture_updo_shown || capture_shirtless_on() != self.capture_shirtless_shown) && self.coll_job.is_none() {
                    let shirtless_flip = capture_shirtless_on() != self.capture_shirtless_shown;
                    log("takeover_updo", &[("on", capture_updo_on().to_string()), ("shirtless", capture_shirtless_on().to_string())]);
                    return self.coll_post(now, None, if shirtless_flip { Post::Whole("shirtless") } else { Post::Change }, s, dress, log);
                }
                if let Some(item) = self.pinned {
                    // an outfit that is not in the table (the placeholder card, a table read again since): nothing shown
                    if cac_core::outfits::is_outfit(item) && crate::outfits_logic::outfit_pairs(item).is_none() {
                        log("outfit_skip", &[("outfit", format!("{item:08x}")), ("why", "not_in_table".into())]);
                        self.pinned = None;
                        return;
                    }
                    // an add-on preset or an outfit is no item: nothing for the game's fit lookup; virtual add-on cards check their anchor
                    let mut item = if is_whole_look(item) { item } else { hair_rig(fur_rig(item, log), log) };
                    let fit_id = cac_core::addon::fit_anchor(item);
                    let bypass_fit = is_whole_look(item)
                        || self.known_cat(item).is_some_and(|c| {
                            matches!(
                                c.as_str(),
                                "Lipstick" | "Eyeshadow" | "Eyeliner" | "Blush" | "Brows" | "Lashes" | "Makeup" | "Fingernails" | "Toenails" | "Nails" | "Grills"
                            )
                        });
                    match if bypass_fit { Ok(None) } else { fit(s.mtype, fit_id) } {
                        Err(()) => return self.stop("fault", log),
                        Ok(Some(false)) => match fur_misfit(item, s.mtype, fit, log) {
                            Some(use_item) => item = use_item,
                            None => {
                                log("takeover_misfit", &[("item", format!("{item:08x}")), ("mtype", s.mtype.to_string())]);
                                note_wear_refused(item);
                                self.pinned = None;
                                return;
                            }
                        },
                        Ok(_) => {}
                    }
                    self.not_ready = 0;
                    self.phase = TPhase::Requesting { item, since: now };
                    self.preview_no = self.preview_no.wrapping_add(1);
                    return self.coll_post(now, Some(item), Post::Change, s, dress, log);
                }
                let n = self.items.len();
                if self.pick_seq == 0 && self.idx < n {
                    let first = self.idx;
                    let mut chosen = None;
                    while self.idx < n {
                        let it = self.items[self.idx];
                        match fit(s.mtype, it) {
                            Err(()) => return self.stop("fault", log),
                            Ok(Some(false)) => self.idx += 1,
                            Ok(_) => {
                                chosen = Some(it);
                                break;
                            }
                        }
                    }
                    let Some(item) = chosen else {
                        if first == 0 {
                            return self.stop("no_item_fits", log);
                        }
                        return; // the rest of the round did not fit: the base look below on the next tick
                    };
                    self.not_ready = 0;
                    self.phase = TPhase::Requesting { item, since: now };
                    self.preview_no = self.preview_no.wrapping_add(1);
                    return self.coll_post(now, Some(item), Post::Change, s, dress, log);
                }
                // nothing previewed: the copy wears its base (after a clear, an undo, a reset, a keep)
                // (a style change of a base piece, an undo of one, changes the variants only: posted too)
                let mat_dirty = self.coll_job.is_none() && MAT_OVERRIDE_DIRTY.swap(false, std::sync::atomic::Ordering::AcqRel);
                if mat_dirty {
                    self.coll_post(now, None, Post::Whole("repost"), s, dress, log);
                    return;
                }
                let prepared = self.prepare_look(None, s, dress);
                let vars = self.post_vars_for(&prepared.look, None);
                if self.coll_applied.as_ref().is_none_or(|(l, v)| *l != prepared.look || *v != vars) {
                    self.coll_post_prepared(now, None, Post::Change, prepared, s, dress, log);
                } else if self.coll_job.is_none() && matches!(self.whole_next, Some("reset" | "saved_look")) {
                    // a Reset or a saved look that left the base as it is dresses nothing: its whole dress is not kept
                    // for the next change (run 12-20: a later single remove went whole)
                    log("takeover_whole_dropped", &[("why", self.whole_next.take().unwrap_or_default().into())]);
                } else if self.coll_job.is_none() && self.recolour.is_some_and(|(due, i, no)| i.is_none() && no == self.preview_no && now >= due) {
                    self.recolour = None;
                    log("takeover_recolour", &[("item", "-".into()), ("items", item_list(&self.renew))]);
                    self.coll_post_prepared(now, None, Post::Renew, prepared, s, dress, log);
                } else if let Some(how) = self.refresh_now(None, now, log) {
                    self.coll_post_prepared(now, None, how, prepared, s, dress, log);
                }
            }
        }
    }
}
