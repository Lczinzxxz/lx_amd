use super::*;
use std::cell::RefCell;

thread_local! {
    /// Cached `item_id -> first model index` tables keyed by `models.as_ptr() as usize` (up to 4 active `App`s),
    /// giving O(1) `model_of_piece` without changing `App` in `app/mod.rs`.
    static ITEM_TO_MODEL: RefCell<Vec<(usize, cac_core::fasthash::FastMap<u32, usize>)>> = const { RefCell::new(Vec::new()) };
}

impl App {
    pub(super) fn drop_item_index(models_ptr: usize) {
        ITEM_TO_MODEL.with(|c| {
            c.borrow_mut().retain(|(ptr, _)| *ptr != models_ptr);
        });
    }

    fn model_idx_of_item(&self, item: u32) -> Option<usize> {
        if self.models.is_empty() {
            return None;
        }
        let ptr = self.models.as_ptr() as usize;
        ITEM_TO_MODEL.with(|c| {
            let mut cache = c.borrow_mut();
            if let Some(pos) = cache.iter().position(|(p, _)| *p == ptr) {
                return cache[pos].1.get(&item).copied();
            }
            let mut map = cac_core::fasthash::FastMap::default();
            map.reserve(self.models.len() * 2);
            for (m, model) in self.models.iter().enumerate() {
                for &id in &model.items {
                    map.entry(id).or_insert(m);
                }
            }
            let hit = map.get(&item).copied();
            if cache.len() >= 4 {
                cache.remove(0);
            }
            cache.push((ptr, map));
            hit
        })
    }

    // ---- model and piece helpers

    pub(super) fn drop_equipped_cache(&self) {
        *self.equipped_cache.borrow_mut() = None;
    }

    pub(super) fn equipped_items(&self) -> Arc<HashSet<u32>> {
        if let Some(c) = self.equipped_cache.borrow().as_ref() {
            return c.clone();
        }
        let set = Arc::new(self.build_equipped_items());
        *self.equipped_cache.borrow_mut() = Some(set.clone());
        set
    }

    pub(super) fn build_equipped_items(&self) -> HashSet<u32> {
        let mut set: HashSet<u32> = match &self.host_worn {
            Some(w) => w.clone(),
            None => self.view.committed.outfit.pieces().iter().map(|p| p.item).collect(),
        };
        // a keep shows worn at once, before the host confirms it
        set.extend(self.wear_pending.iter().map(|w| w.0));
        // a fur piece is worn as its twin for the body's rig (owner 12-12: a second click did not take fur off, the
        // clicked card's id was not the worn twin's): either piece of a worn pair reads worn
        let twins: Vec<u32> = set.iter().filter_map(|&i| cac_core::fur::twin(i)).collect();
        set.extend(twins);
        set
    }

    /// The host says the game would not wear `item` (takeover_skip / takeover_misfit / takeover_preview_missing):
    /// the card goes back to not worn and says so.
    pub fn report_wear_refused(&mut self, item: u32) {
        if self.random_wait.is_some_and(|w| w.0 == item) {
            self.random_wait = None;
        }
        if self.wear_pending.iter().any(|w| w.0 == item) {
            self.fail_wear(item);
        }
    }

    pub(super) fn fail_wear(&mut self, item: u32) {
        // a random outfit the character refused: another of its own, up to 3 tries
        let reroll = self.random_outfit_tried.last() == Some(&item) && self.random_outfit_tried.len() < 3;
        self.wear_pending.retain(|w| w.0 != item);
        self.drop_equipped_cache();
        if self.wear_failed.len() < 16 {
            self.wear_failed.push((item, self.now + 4000));
        }
        if self.wear_pending.is_empty() {
            self.wearing = false;
            self.wearing_name = None;
        }
        self.dirty = true;
        if reroll {
            self.random_own_outfit();
        } else {
            let name = self.model_idx_of_item(item).map(|m| self.models[m].name.as_str());
            let (text, tone) = wear_toast(name, false);
            self.note(&text, tone);
        }
    }

    /// Confirms or times out the pending keeps. Called every frame.
    pub(super) fn resolve_wear(&mut self) {
        // a Random press held back by the last pick goes ahead once that one is done
        if let Some(chip) = self.random_card_queued.take() {
            self.random_card(&chip);
        }
        self.wear_failed.retain(|f| f.1 > self.now);
        if self.wear_pending.is_empty() {
            return;
        }
        let now = self.now;
        let hosted = self.host_worn.is_some();
        self.drop_equipped_cache();
        let pending = std::mem::take(&mut self.wear_pending);
        for (item, deadline) in pending {
            let confirmed = if hosted {
                let preset_worn = cac_core::mat_override::preset_of(item).is_some_and(|p| {
                    self.host_worn.as_ref().is_some_and(|w| w.contains(&p.mask) || p.zone_items.iter().any(|z| w.contains(z)))
                });
                preset_worn || self.host_worn.as_ref().is_some_and(|w| w.contains(&item)) || self.host_outfits.contains(&item)
            } else {
                self.view.committed.outfit.pieces().iter().any(|p| p.item == item)
            };
            let tried = matches!(&self.view.status, TryOnStatus::Failed(q) if q.item == item);
            if confirmed {
                self.dirty = true;
                if hosted {
                    let name = self.model_idx_of_item(item).map(|m| self.models[m].name.as_str());
                    let (text, tone) = wear_toast(name, true);
                    self.note(&text, tone);
                }
            } else if tried || now >= deadline {
                // no host (or a look the menu cannot see) never counts a timeout as a refusal
                if tried || hosted {
                    self.wear_pending.push((item, deadline));
                    self.fail_wear(item);
                } else {
                    self.dirty = true;
                }
            } else {
                self.wear_pending.push((item, deadline));
            }
        }
        self.drop_equipped_cache();
    }

    /// Any change that takes the look off the "just worn" states (undo, redo, reset, None / Default, take off).
    pub(super) fn wear_state_reset(&mut self) {
        self.unworn = true;
        self.wear_pending.clear();
        self.drop_equipped_cache();
        self.wearing = false;
        self.wearing_name = None;
        self.worn_mark = false;
    }

    pub(crate) fn equipped_items_has(&self, item: u32) -> bool {
        self.equipped_items().contains(&item)
    }

    /// The label state is on and `item` is worn (a previewed worn piece reads WEARING, not TRYING ON).
    pub(crate) fn wearing_item(&self, item: u32) -> bool {
        self.wearing && self.equipped_items().contains(&item)
    }

    /// The game shows a try-on of a piece that is not worn (a worn piece under the pointer is not a trial).
    pub(crate) fn trying_other(&self) -> bool {
        match &self.view.status {
            TryOnStatus::Previewing(p) | TryOnStatus::Loading(p) => !self.equipped_items().contains(&p.item),
            _ => false,
        }
    }

    /// The text under the character's name for the keep state: None when nothing was kept (or it is previewing).
    pub fn character_wear_label(&self) -> Option<String> {
        if !self.wearing || self.trying_other() {
            return None;
        }
        Some(match &self.wearing_name {
            Some((n, until)) if *until > self.now => format!("WEARING {n}"),
            _ => "WEARING".to_string(),
        })
    }

    /// The state pill beside the look name: Draft, Changed, Saved, Worn or Not saved.
    pub fn look_chip(&self) -> (&'static str, Tone) {
        if self.saved_unwritten.contains(&self.body) {
            ("Not saved", Tone::Bad)
        } else if self.worn_mark {
            ("Worn", Tone::Good)
        } else if self.baseline.is_none() && !self.changed() {
            ("Draft", Tone::Neutral)
        } else if self.changed() {
            ("Changed", Tone::Active)
        } else {
            ("Saved", Tone::Good)
        }
    }

    /// Result card `idx` shows the worn state (tests and the host).
    pub fn card_worn(&self, idx: usize) -> bool {
        self.results.get(idx).is_some_and(|&m| self.equipped_variant(m).is_some())
    }

    /// The short note of result card `idx` after the game would not wear it.
    pub fn card_wear_note(&self, idx: usize) -> Option<&'static str> {
        self.results.get(idx).and_then(|&m| self.wear_fail_note(m))
    }

    pub(crate) fn wear_fail_note(&self, m: usize) -> Option<&'static str> {
        self.wear_failed.iter().any(|f| self.models[m].items.contains(&f.0)).then_some("Couldn't wear this")
    }

    /// The host's own record of what the edited character wears (the takeover's base look: the player's outfit plus
    /// every keep). Cards show those as worn (owner 12-10 run 12: a kept mask "didn't stay highlighted").
    /// True when a catalog names `item` (the host names the rest with `set_worn_labels`).
    pub fn names_item(&self, item: u32) -> bool {
        self.backend.catalog().get(item).is_some_and(|i| !i.name.is_empty())
    }

    /// General names for uncatalogued worn pieces (item, name, the catalog category of their slot), replacing the
    /// last set. Only these uncatalogued pieces get a chip.
    pub fn set_worn_labels(&mut self, labels: Vec<(u32, String, String)>) {
        let map: HashMap<u32, (String, String)> = labels.into_iter().map(|(i, n, c)| (i, (n, c))).collect();
        if self.worn_labels != map {
            self.worn_labels = map;
            self.dirty = true;
        }
    }

    /// A worn chip's name: the catalog's, the host's general one, or the item id.
    pub(crate) fn worn_label(&self, item: u32) -> String {
        match self.backend.catalog().get(item).map(|i| i.name.clone()).filter(|n| !n.is_empty()) {
            Some(n) => n,
            None => self.worn_labels.get(&item).map(|l| l.0.clone()).unwrap_or_else(|| worn_name(self.backend.catalog(), item)),
        }
    }

    /// What the host's preview copy draws now: a Random card pick waits for its piece here.
    pub fn set_copy_drawn(&mut self, items: impl IntoIterator<Item = u32>) {
        self.copy_drawn = items.into_iter().collect();
    }

    pub fn set_host_worn(&mut self, items: Option<Vec<u32>>) {
        let set = items.map(|v| v.into_iter().collect::<HashSet<u32>>());
        if set.is_none() {
            self.host_pairs = None;
        }
        if set != self.host_worn {
            self.host_worn = set;
            self.drop_equipped_cache();
            self.dirty = true;
        }
    }

    /// Live worn `(item, pack)` pairs from the host: updates both `host_worn` and `host_pairs`.
    pub fn set_host_worn_pairs(&mut self, pairs: Option<Vec<Piece>>) {
        let items = pairs.as_ref().map(|v| v.iter().map(|p| p.item).collect());
        self.set_host_worn(items);
        if self.host_pairs != pairs {
            self.host_pairs = pairs;
            self.dirty = true;
        }
    }

    /// Populates saved looks for `lead` (either the active lead or its stored `LeadState` slot) without marking dirty.
    pub fn set_saved_looks(&mut self, lead: Gender, looks: Vec<(String, Appearance)>) {
        if lead == self.body {
            self.saved = looks;
            self.look_sel = self.look_sel.min(self.saved.len().min(LOOKS_SHOWN).saturating_sub(1));
            self.confirm_delete = None;
            if self.look_name.trim().is_empty()
                || (self.baseline.is_none() && self.saved.iter().any(|(n, _)| *n == self.look_name))
            {
                self.look_name = next_look_name(&self.saved);
            }
            self.dirty = true;
        } else {
            let st = match self.lead_book.iter_mut().find(|(g, _)| *g == lead) {
                Some((_, st)) => st,
                None => {
                    self.lead_book.push((lead, LeadState::default()));
                    &mut self.lead_book.last_mut().unwrap().1
                }
            };
            st.saved = looks;
            st.look_sel = st.look_sel.min(st.saved.len().min(LOOKS_SHOWN).saturating_sub(1));
            if st.look_name.trim().is_empty()
                || (st.baseline.is_none() && st.saved.iter().any(|(n, _)| *n == st.look_name))
            {
                st.look_name = next_look_name(&st.saved);
            }
        }
    }

    /// Host: whether the looks of `lead` reached the disk. The next change writes them all again.
    pub fn saved_written(&mut self, lead: Gender, ok: bool) {
        self.saved_unwritten.retain(|g| *g != lead);
        if !ok {
            self.saved_unwritten.push(lead);
            self.note("Couldn't save your looks. Check your disk space, then save again.", Tone::Bad);
        }
    }

    pub(super) fn mark_saved_dirty(&mut self, lead: Gender) {
        if !self.saved_dirty.contains(&lead) {
            self.saved_dirty.push(lead);
        }
    }

    /// Returns a lead and its full saved-looks list once after a save, delete or import so the host can persist it;
    /// one lead per call while more than one changed.
    pub fn take_saved_dirty(&mut self) -> Option<(Gender, Vec<(String, Appearance)>)> {
        if self.saved_dirty.is_empty() {
            return None;
        }
        let lead = self.saved_dirty.remove(0);
        let looks = if lead == self.body {
            self.saved.clone()
        } else {
            self.lead_book.iter().find(|(g, _)| *g == lead).map(|(_, st)| st.saved.clone()).unwrap_or_default()
        };
        Some((lead, looks))
    }

    /// The host's read of the look the loaded save gave the played character (None until read, or on another model);
    /// `read` changes once per load. A new load's look is where Reset goes back to until the next Wear: Reset went back
    /// to the last Wear of the session, and so put the look of the save played before on again (Discord 12-20).
    pub fn set_save_look(&mut self, pairs: Option<Vec<Piece>>, read: u32) {
        if let Some(p) = &pairs
            && self.save_read != read
        {
            self.save_read = read;
            self.start.outfit = cac_core::Outfit::from_pieces(p.clone());
        }
        if self.save_look != pairs {
            // another load, or another character edited: a Full reset not worn yet was of the old look
            self.full_reset &= pairs.is_some() && self.save_look.is_none();
            self.save_look = pairs;
            self.dirty = true;
        }
    }

    /// Whether Full reset can load a look.
    pub(crate) fn has_save_look(&self) -> bool {
        self.save_look.is_some()
    }

    /// Full reset's look is the draft (its preview dresses the outfit only: the rest changes on Wear).
    pub fn full_reset_pending(&self) -> bool {
        self.full_reset
    }

    /// The Wear just asked for put Full reset's look on: true once.
    pub fn take_full_reset(&mut self) -> bool {
        std::mem::take(&mut self.full_reset)
    }

    /// Returns a saved look applied from the Looks tab once so the host can dress it on the preview character.
    pub fn take_applied_look(&mut self) -> Option<Appearance> {
        self.applied_look.take()
    }

    /// The played model is not a player rig: wardrobe cards are greyed with a note (`foreign_note`).
    pub fn set_foreign_model(&mut self, on: bool) {
        if on != self.foreign_model {
            self.foreign_model = on;
            self.dirty = true;
        }
    }

    /// A random hair colour on the copy (kept with Keep like any hair colour).
    pub(super) fn random_hair_colour(&mut self) {
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
        let rnd = |k: u64, n: u64| cac_core::wardrobe_reset::random_index(n as usize, seed ^ k).unwrap_or(0) as i32;
        // one of the title's hair colours (the hair panel's deck); a free colour only when the palette is not loaded
        let deck: Vec<[u8; 3]> = self.fur_palettes.hair_deck().into_iter().flat_map(|(_, v)| v).map(|s| s.mid).collect();
        let hair = match deck.get(rnd(10, deck.len().max(1) as u64) as usize) {
            Some(c) => {
                let (h, s, v) = cac_body_pure::haircol::hsv(c[0], c[1], c[2]);
                cac_body_pure::haircol::HairCol { h, s, v, ..Default::default() }
            }
            None => cac_body_pure::haircol::HairCol { h: rnd(11, 360), s: 25 + rnd(12, 70), v: 20 + rnd(13, 75), ..Default::default() },
        };
        let _ = cac_body_pure::haircol::ui_try(0, hair);
    }

    /// One of the character's own outfits at random (never a fur suit preset, never one the game refused this time).
    pub(super) fn random_own_outfit(&mut self) {
        let pool: Vec<usize> = (0..self.models.len())
            .filter(|&m| {
                let x = &self.models[m];
                models::is_outfit_category(&x.category)
                    && x.items.first().is_some_and(|&i| i != cac_core::outfits::PLACEHOLDER && cac_core::mat_override::preset_of(i).is_none())
                    && !self.random_outfit_tried.contains(&x.items[0])
            })
            .collect();
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
        match cac_core::wardrobe_reset::random_index(pool.len(), seed).map(|i| pool[i]) {
            Some(m) => {
                let p = self.piece_for(m, None);
                self.random_outfit_tried.push(p.item);
                self.request_commit(p, m);
            }
            None if self.random_outfit_tried.is_empty() => self.note("This character can't wear player clothing", Tone::Neutral),
            None => self.note("This character refused its outfits", Tone::Neutral),
        }
    }

    /// The note of a wardrobe card the played (non-player) model cannot wear; None for outfit cards (the model's own
    /// looks), model cards and every card while a player rig is played.
    pub fn foreign_note(&self, m: usize) -> Option<&'static str> {
        let model = &self.models[m];
        (self.foreign_model && model.note.is_none() && !models::is_outfit_category(&model.category) && !models::is_reset_card(model)).then_some("This character can't wear player clothing")
    }

    /// The outfit cards (ids) whose look is the host's base now: they show as worn like item cards.
    pub fn set_host_outfits(&mut self, ids: Vec<u32>) {
        let set: HashSet<u32> = ids.into_iter().collect();
        if set != self.host_outfits {
            self.host_outfits = set;
            self.dirty = true;
        }
    }

    /// A worn whole-suit set (mask and suit body both worn) puts its mask on the suit body's colours where the player set
    /// none on the mask: one colour source, so the Cat mask never wears its own brown beside a tan suit (owner 12-19).
    /// They are the mask's suit colours, not the player's, so a mask Reset stays reset.
    pub(super) fn sync_worn_suit_masks(&mut self) {
        let Some(lead) = self.colourway_lead else { return };
        if self.fur_palettes.garment_palettes().next().is_none() {
            return;
        }
        let set = self.equipped_items();
        let mut changed = false;
        for p in cac_core::mat_override::SUIT_PRESETS.iter().filter(|p| p.id == cac_core::mat_override::PRESET_CAT) {
            if set.contains(&p.mask) && p.zone_items.first().is_some_and(|z| set.contains(z)) {
                changed |= cac_core::mat_override::sync_mask_to_suit(&self.fur_palettes, &self.colourways, &mut self.mat_overrides, lead, p);
            }
        }
        if changed {
            self.mat_overrides_dirty = true;
            self.dirty = true;
        }
    }

    pub(crate) fn equipped_variant(&self, m: usize) -> Option<usize> {
        let set = self.equipped_items();
        // a Fur full-set card (synthetic preset id) is worn when its mask and its suit are (owner 12-18)
        let preset_worn = |i: &u32| {
            cac_core::mat_override::preset_of(*i)
                .is_some_and(|p| set.contains(&p.mask) && p.zone_items.first().is_some_and(|z| set.contains(z)))
        };
        self.models[m].items.iter().position(|i| set.contains(i) || self.host_outfits.contains(i) || preset_worn(i))
    }

    /// The card's selected variation: the one chosen (chip, keys, a search that matched it), else the worn one, else the
    /// first visible variation. Hover, try-on and keep all use the exact item id of this variation.
    pub(crate) fn variant_of(&self, m: usize) -> usize {
        let items = &self.models[m].items;
        let worn = self.equipped_variant(m);
        // with nothing chosen, the first variation the title draws and loads (skipping hidden/unavailable/bare)
        let first = || items.iter().position(|&i| !self.variant_hidden(i)).unwrap_or(0);
        self.variant_sel
            .get(&m)
            .copied()
            .filter(|&v| v < items.len() && (Some(v) == worn || !self.variant_hidden(items[v])))
            .or(worn)
            .unwrap_or_else(first)
            .min(items.len() - 1)
    }

    /// The selected variation of result card `idx` (tests and the host).
    pub fn selected_variant(&self, idx: usize) -> Option<(usize, u32, String)> {
        let &m = self.results.get(idx)?;
        let v = self.variant_of(m);
        Some((v, self.models[m].items[v], self.models[m].variants[v].clone()))
    }

    /// The item ids of result card `idx`, one per variation, in order.
    pub fn card_items(&self, idx: usize) -> Option<&[u32]> {
        self.results.get(idx).map(|&m| self.models[m].items.as_slice())
    }

    /// The small note of result card `idx` ("Not loaded in this game", "Won\'t show on this body", ...), as `fur_note`.
    pub fn card_note(&self, idx: usize) -> Option<&'static str> {
        self.results.get(idx).and_then(|&m| self.fur_note(m))
    }

    /// Switch the chip row to All, the last chip (tests and scripted drivers: a tab opens on its first chip).
    pub fn choose_all_chip(&mut self) {
        self.set_category(None);
    }

    /// The chips in display order: the categories, then "All" last (tests).
    pub fn chip_names(&self) -> Vec<String> {
        self.cats.iter().map(|c| c.0.clone()).chain(std::iter::once("All".to_string())).collect()
    }

    /// Canvas-pixel centre of variation chip `v` on result card `idx`, when it is laid out.
    /// The category filter in force (`None` = all).
    pub fn current_category(&self) -> Option<&str> {
        self.category.as_deref()
    }

    /// A visible card's rectangle in canvas pixels (tests: where its picture and chips are drawn).
    /// The rail shows icons only (see `compute_geo`).
    pub fn rail_compact(&self) -> bool {
        self.geo.rail.w < RAIL_W - 0.5
    }

    pub fn card_rect(&self, idx: usize) -> Option<Rect> {
        self.geo.cards.iter().find(|(i, _)| *i == idx).map(|(_, r)| Rect::new(r.x * self.scale, r.y * self.scale, r.w * self.scale, r.h * self.scale))
    }

    /// The square a card's picture fills, in canvas pixels (the centre of the plate).
    pub fn card_picture_rect(&self, idx: usize) -> Option<Rect> {
        self.geo.cards.iter().find(|(i, _)| *i == idx).map(|(_, r)| {
            let p = card_plate(*r);
            let (s, d) = (self.scale, thumb_d(p));
            Rect::new((p.x + (p.w - d) / 2.0) * s, (p.y + (p.h - d) / 2.0) * s, d * s, d * s)
        })
    }

    pub fn card_chip_pos(&self, idx: usize, v: usize) -> Option<(f32, f32)> {
        self.geo.card_chips.iter().find(|(i, w, _)| *i == idx && *w == v).map(|(_, _, r)| ((r.x + r.w / 2.0) * self.scale, (r.y + r.h / 2.0) * self.scale))
    }

    /// Canvas-pixel centre of the "Zones" button on result card `idx`, when laid out.
    pub fn card_zones_pos(&self, idx: usize) -> Option<(f32, f32)> {
        self.geo.card_zones.iter().find(|(i, _)| *i == idx).map(|(_, r)| ((r.x + r.w / 2.0) * self.scale, (r.y + r.h / 2.0) * self.scale))
    }

    /// Current canvas pixels per design unit (tests and scripted drivers).
    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn zone_now(&self) -> Zone {
        self.zone
    }

    /// Typed text owns the keys: the search box, a saved look's new name (Rename) or a body preset's. The overlay holds its own hotkeys
    /// and bound keys back while this is true.
    pub fn search_focused(&self) -> bool {
        self.search_focus || self.rename.is_some() || self.body_sliders.typing()
    }

    pub(crate) fn piece_for(&self, m: usize, variant: Option<usize>) -> Piece {
        let v = variant.unwrap_or_else(|| self.variant_of(m));
        let item = self.models[m].items[v.min(self.models[m].items.len() - 1)];
        Piece { item, pack: self.style_var_of(m, item) }
    }

    // ---- wear styles (findings/CS-wear-styles.md)

    /// The wear styles of an item (two or more, else empty): `villain-wear-styles.tsv` through the catalog.
    pub(crate) fn styles_ref(&self, item: u32) -> &[cac_core::Style] {
        self.backend.catalog().styles().styles(item)
    }

    /// The wear styles of an item (two or more, else empty): `villain-wear-styles.tsv` through the catalog.
    pub fn styles_of(&self, item: u32) -> Vec<cac_core::Style> {
        self.styles_ref(item).to_vec()
    }

    pub(super) fn has_styles(&self, item: u32) -> bool {
        !self.backend.catalog().styles().styles(item).is_empty()
    }

    /// A card opens a strip: it has variations, wear styles, or (on the Fur tab) colour zones.
    pub(crate) fn opens_strip(&self, m: usize) -> bool {
        let model = &self.models[m];
        model.items.len() > 1
            || model.items.iter().any(|&i| self.has_styles(i))
            || (self.tab == Tab::Fur && self.results.iter().position(|&x| x == m).and_then(|i| self.card_zone_item(i)).is_some())
    }

    /// The style chosen on card `m` for `item`, when the item offers it.
    pub fn chosen_style(&self, m: usize, item: u32) -> Option<u32> {
        self.style_sel.get(&m).copied().filter(|&v| self.backend.catalog().styles().offers(item, v))
    }

    /// The style chosen for an item on its card (the host passes it to the game with the pick).
    pub fn chosen_style_of_item(&self, item: u32) -> Option<u32> {
        let m = self.model_idx_of_item(item)?;
        self.chosen_style(m, item)
    }

    /// The variant `item` is tried on and kept with: the style chosen on its card, else the one the look wears it in,
    /// else the default.
    pub(crate) fn style_var_of(&self, m: usize, item: u32) -> u32 {
        self.chosen_style(m, item)
            .or_else(|| self.view.committed.outfit.pieces().iter().find(|p| p.item == item).map(|p| p.pack).filter(|&v| v != 0))
            .unwrap_or(cac_core::DEFAULT_PACK)
    }

    /// The item the open strip's Style row is for: the card's selected variation (the pad's walk selects as it goes;
    /// a hovered swatch does not move the row under the pointer), only when it has styles.
    pub(crate) fn style_row_item(&self, m: usize) -> Option<u32> {
        let model = &self.models[m];
        let item = model.items[self.variant_of(m).min(model.items.len() - 1)];
        self.has_styles(item).then_some(item)
    }

    /// The style index shown as current in the Style row for `item` on card `m` (chosen, else worn, else the first).
    pub fn current_style(&self, m: usize, item: u32) -> Option<usize> {
        self.backend.catalog().styles().style_index(item, self.style_var_of(m, item)).or(Some(0)).filter(|_| self.has_styles(item))
    }

    /// The strip's Style row of result card `idx` (tests and the host): (item, labels, current style index).
    pub fn style_row(&self, idx: usize) -> Option<(u32, Vec<String>, usize)> {
        let &m = self.results.get(idx)?;
        if self.strip_for != Some(m) {
            return None;
        }
        let item = self.style_row_item(m)?;
        let labels = self.styles_ref(item).iter().map(|s| s.label.clone()).collect();
        Some((item, labels, self.current_style(m, item).unwrap_or(0)))
    }

    /// Canvas-pixel centre of Style pill `k` in the open strip, when it is laid out.
    pub fn style_pill_pos(&self, k: usize) -> Option<(f32, f32)> {
        self.geo.styles.iter().find(|(i, _)| *i == k).map(|(_, r)| ((r.x + r.w / 2.0) * self.scale, (r.y + r.h / 2.0) * self.scale))
    }

    /// The piece of card `m`'s shown style-row item in style `k`.
    pub(super) fn style_piece(&self, m: usize, k: usize) -> Option<Piece> {
        let item = self.style_row_item(m)?;
        let st = self.styles_ref(item);
        st.get(k).map(|s| Piece { item, pack: s.var })
    }

    /// A Style pill was clicked or A was pressed on it: the style is chosen for the card and the piece kept in it.
    pub(super) fn commit_style(&mut self, m: usize, k: usize) {
        let Some(p) = self.style_piece(m, k) else { return };
        self.style_sel.insert(m, p.pack);
        if let Some(v) = self.models[m].items.iter().position(|&i| i == p.item) {
            self.variant_sel.insert(m, v);
        }
        self.request_commit_styled(p, m, true);
    }

    pub(crate) fn fits(&self, m: usize) -> bool {
        let model = &self.models[m];
        // the body worn now: the played model's when the lead plays another one
        let body = self.played_body.unwrap_or(self.body);
        // a twin made for this body fits it (a twin for the other body does not)
        if model.items.iter().any(|i| self.cross_fit[usize::from(body == Gender::Female)].contains(i)) {
            return true;
        }
        // fur fits both bodies through its female versions (owner 12-11), except:
        // - female-only fur items (e.g. native fr1 Rabbit masks) only show on female bodies;
        // - male Rabbit masks (which have native female twin cards) only show on male bodies;
        // - male fur items with no female copy yet stay hidden on female bodies (owner 12-19).
        if model.items.iter().any(|i| self.fur.contains(i)) {
            if model.gender == Gender::Female {
                return body == Gender::Female;
            }
            const MALE_RABBIT_MASKS: [u32; 5] = [0x0491_2531, 0x54a6_0902, 0x5255_520e, 0x6926_7fb0, 0xa044_6deb];
            if model.items.iter().all(|i| MALE_RABBIT_MASKS.contains(i)) {
                return body == Gender::Male;
            }
            return body != Gender::Female || model.gender != Gender::Male || !model.items.iter().all(|i| self.fur_no_female.contains(i));
        }
        let hair = matches!(model.category.as_str(), "Hairstyles" | "Facial Hair");
        if self.cross_body_hair && hair {
            return true;
        }
        // External add-on presets are synthetic ids, not game items: they fit both bodies.
        if model.items.iter().all(|i| cac_core::addon::is_preset(*i)) {
            return true;
        }
        // the catalog knows each hairstyle's body; the game's own answer is asked once a session, so one early no hid a
        // good hairstyle until the next start (dexter, Frosty 12-23)
        model.gender.fits(body) && (hair || !model.items.iter().all(|i| self.refused.contains(i)))
    }

    /// The items the game refused for the loaded body (replaces the previous set; the grid rebuilds).
    pub fn set_refused(&mut self, items: impl IntoIterator<Item = u32>) {
        let next = items.into_iter().collect();
        // the fit table answers in slices and reports each one: the same set again is no rebuild
        if next != self.refused {
            self.refused = next;
            self.refresh();
        }
    }

    /// A made garment's Wear button (Garment Studio page): puts its wardrobe card on through the ordinary wear path, which
    /// refuses a card that does not fit the body on screen.
    pub(crate) fn wear_made_garment(&mut self) {
        let Some(id) = cac_core::garment_studio::lock().wear.take() else { return };
        match self.model_of_piece(Piece::new(id)) {
            Some(m) => self.request_commit(Piece::new(id), m),
            None => self.note("This garment is not in the wardrobe yet.", Tone::Warn),
        }
    }

    pub(crate) fn model_of_piece(&self, p: Piece) -> Option<usize> {
        self.model_idx_of_item(p.item)
    }

    /// Puts every card's taken-out variations back (`prune_hidden_variations`).
    pub(super) fn restore_pruned(&mut self) {
        if self.pruned.is_empty() {
            return;
        }
        Self::drop_item_index(self.models.as_ptr() as usize);
        for (i, m) in std::mem::take(&mut self.pruned) {
            if i < self.models.len() {
                self.models[i] = m;
                self.variant_sel.remove(&i);
            }
        }
    }

    /// Variations the host hides on this body (not drawn per the card capture, dropped, left off) leave their cards
    /// entirely: no swatch, no hover, no strip, no Random (owner 12-17: "they should be ENTIRELY hidden"). A worn one
    /// stays so it can be taken off; "Show unnamed" puts them all back. A card with every variation hidden is hidden
    /// whole (`is_hidden`).
    pub(super) fn prune_hidden_variations(&mut self) {
        self.restore_pruned();
        let hide_bare = !cac_core::addon::is_loaded();
        let hide_dropped = !self.show_unnamed && !self.hidden.is_empty();
        if !hide_bare && !hide_dropped {
            return;
        }
        let worn = self.equipped_items();
        let is_pruned = |x: u32| (hide_bare && cac_core::bare::shows_nudity(x)) || (hide_dropped && self.hidden.contains(&x));
        let mut pruned_any = false;
        for i in 0..self.models.len() {
            let m = &self.models[i];
            if models::is_reset_card(m) || !m.items.iter().any(|&x| is_pruned(x)) {
                continue;
            }
            let keep: Vec<usize> = (0..m.items.len()).filter(|&v| !is_pruned(m.items[v]) || worn.contains(&m.items[v])).collect();
            if keep.is_empty() || keep.len() == m.items.len() {
                continue;
            }
            let mut n = m.clone();
            n.items = keep.iter().map(|&v| m.items[v]).collect();
            n.variants = keep.iter().map(|&v| m.variants[v].clone()).collect();
            n.kinds = keep.iter().map(|&v| m.kinds[v]).collect();
            n.hay = keep.iter().map(|&v| m.hay[v].clone()).collect();
            let old = std::mem::replace(&mut self.models[i], n);
            self.pruned.insert(i, old);
            self.variant_sel.remove(&i);
            pruned_any = true;
        }
        if pruned_any {
            Self::drop_item_index(self.models.as_ptr() as usize);
        }
    }

    pub(super) fn rebuild(&mut self) {
        let Some(area) = self.area() else {
            self.results.clear();
            self.dirty = false;
            return;
        };
        self.prune_hidden_variations();
        let words: Vec<String> = self.search.split_whitespace().map(|w| w.to_lowercase()).collect();
        let exact_id = exact_item_id(&self.search);
        self.rebuilt_for = self.view.committed.clone();
        let fresh_search = self.search != self.preselected_for;
        self.preselected_for = self.search.clone();
        let set = self.equipped_items();
        // chips (owner 2026-12-10): counted on the tab as filtered (body, unnamed), before the look and search filters
        // so they hold still while typing; one with fewer than MIN_CHIP_CARDS cards is listed under "Other" (not on the
        // Fur tab: its Shoes chip has 3 cards, owner 12-18)
        let base_ok: Vec<bool> = self
            .models
            .iter()
            .enumerate()
            .map(|(i, m)| self.in_area(m, area) && !(self.fits_body && !self.fits(i)) && !(m.unnamed && !self.show_unnamed) && !self.is_hidden(m) && !self.unavailable_hidden(m))
            .collect();
        let mut chip_names: Vec<String> = Vec::new();
        let mut chip_n: Vec<usize> = Vec::new();
        let mut chip_id: Vec<u16> = vec![0; self.models.len()];
        for (i, m) in self.models.iter().enumerate() {
            if base_ok[i] && !models::is_reset_card(m) {
                let c = models::area_chip(area, &m.category, &m.name);
                let id = chip_names.iter().position(|n| *n == c).unwrap_or_else(|| {
                    chip_names.push(c);
                    chip_n.push(0);
                    chip_names.len() - 1
                });
                chip_n[id] += 1;
                chip_id[i] = id as u16;
            }
        }
        let chip = |i: usize| -> &str {
            let id = chip_id[i] as usize;
            let c = chip_names[id].as_str();
            if area != Area::Addon && area != Area::Makeup && area != Area::Fur && !models::is_outfit_category(c) && chip_n[id] < models::MIN_CHIP_CARDS { models::OTHER_CHIP } else { c }
        };
        let mut counts: HashMap<String, usize> = HashMap::new();
        let mut reset_candidates: Vec<usize> = Vec::new();
        let mut matched: Vec<usize> = Vec::new();
        let mut preselect: Vec<(usize, usize)> = Vec::new();
        for (i, m) in self.models.iter().enumerate() {
            if !base_ok[i] {
                continue;
            }
            // None / Default (Modmee ui2): the first two cards of their own chip, never under All, in a search or the look
            if models::is_reset_card(m) {
                if words.is_empty() && !self.in_look {
                    reset_candidates.push(i);
                }
                continue;
            }
            // Add-on tab: only the edited body's own items (or unisex items), when the add-on gate allows it.
            if area == Area::Addon && ((m.gender != self.addon_body.unwrap_or(self.body) && m.gender != Gender::Any) || !self.addon_visible()) {
                continue;
            }
            if self.in_look && !m.items.iter().any(|x| set.contains(x) || self.host_outfits.contains(x)) {
                continue;
            }
            if let Some(id) = exact_id {
                // Modmee 0.31.16 (wear_ui.inc WdSearch, GPL-3.0-or-later): a full eight-digit item ID ("9d40f390",
                // "0x9d40f390") finds that item itself, its variation preselected; shorter text stays a name search
                let Some(v) = m.items.iter().position(|x| *x == id) else { continue };
                if fresh_search && v != 0 {
                    preselect.push((i, v));
                }
            } else if !words.is_empty() {
                // a card matches when every word is in its name, category or any of its variations' labels ("red
                // blue" finds a card with a Red and a Blue variation); when one variation holds every word, it is
                // preselected ("leopard" shows the Leopard Print variation)
                if !words.iter().all(|w| m.hay.iter().any(|h| h.contains(w.as_str()))) {
                    continue;
                }
                if let Some(v) = m.variant_matching(&words).filter(|_| fresh_search) {
                    let cur = self.variant_sel.get(&i).copied().or_else(|| m.items.iter().position(|x| set.contains(x))).unwrap_or(0);
                    if !m.hay.get(cur).is_some_and(|h| words.iter().all(|w| h.contains(w.as_str()))) {
                        preselect.push((i, v));
                    }
                }
            }
            let c = chip(i);
            matched.push(i);
            match counts.get_mut(c) {
                Some(n) => *n += 1,
                None => {
                    counts.insert(c.to_string(), 1);
                }
            }
        }
        // Hair: the "Any colour" chip (a colour wheel instead of cards; Modmee, KLVS and Z-ROX)
        if area == Area::Hair && words.is_empty() && crate::hair_colour_panel::enabled() {
            counts.entry(crate::hair_colour_panel::CHIP.to_string()).or_insert(0);
        }
        // Add-on tab: customizer panels registered by loaded add-ons
        if area == Area::Addon && words.is_empty() {
            for st in cac_body_pure::addon_panel::lock().iter() {
                if st.visible && st.enabled && st.character.is_some() {
                    counts.entry(st.spec.chip.clone()).or_insert(0);
                }
            }
        }
        // searching "leopard" shows the card with its Leopard Print variation selected
        for (m, v) in preselect {
            self.variant_sel.insert(m, v);
        }
        // Add-on tab: order cards and chips in the add-on's registered category order
        let addon_cats = cac_core::addon::categories();
        let addon_rank = |c: &str| addon_cats.iter().position(|(cat, chip)| cat == c || chip == c).unwrap_or(99);
        let mut cats: Vec<(String, usize)> = counts.into_iter().collect();
        // Group like-items together logically (head-to-toe / tops -> full-body -> bottoms -> intimates -> footwear)
        // rather than sorting purely by item count; "Other" always last.
        let group_rank = |c: &str| -> usize {
            if c == models::OTHER_CHIP {
                return usize::MAX;
            }
            let list: &[&str] = match area {
                Area::Clothing => &[
                    "Outfits",
                    "T-Shirts & Tops",
                    "Shirts",
                    "Hoodies",
                    "Sweatshirts",
                    "Sweaters",
                    "Jackets & Coats",
                    "Dresses & Jumpsuits",
                    "Bodysuits & Swimsuits",
                    "Coveralls & Unitards",
                    "Pants",
                    "Shorts",
                    "Skirts",
                    "Leggings",
                    "Bras & Bikinis",
                    "Bras & Bikini Tops",
                    "Underwear",
                    "Shoes",
                    "Socks",
                ],
                Area::Makeup => &[
                    "Makeup",
                    "Blush",
                    "Brows",
                    "Eyebrows",
                    "Lashes",
                    "Eyeliner",
                    "Eyeshadow",
                    "Lipstick",
                    "Fingernails",
                    "Nails",
                    "Toenails",
                ],
                Area::Accessories => &[
                    "Glasses",
                    "Masks",
                    "Headphones & Earbuds",
                    "Grills",
                    "Piercings & Earrings",
                    "Necklaces & Chains",
                    "Watches",
                    "Bracelets",
                    "Rings",
                    "Gloves",
                    "Bags & Backpacks",
                    "Belts",
                ],
                Area::Hair => &[
                    "Hairstyles",
                    "Facial Hair",
                ],
                Area::Tattoos => &[
                    "Face",
                    "Head",
                    "Neck",
                    "Chest",
                    "Back",
                    "Torso",
                    "Left Arm",
                    "Right Arm",
                    "Arms",
                    "Left Leg",
                    "Right Leg",
                    "Legs",
                ],
                _ => &[],
            };
            list.iter().position(|&k| k == c).unwrap_or(1000)
        };
        cats.sort_by(|a, b| {
            group_rank(&a.0)
                .cmp(&group_rank(&b.0))
                .then(b.1.cmp(&a.1))
                .then(a.0.cmp(&b.0))
        });
        if area == Area::Addon {
            cats.sort_by_key(|c| addon_rank(&c.0));
        }
        // the Outfits chip leads its tab
        cats.sort_by_key(|c| !models::is_outfit_category(&c.0));
        // a freshly opened tab starts on its first chip, not All (owner 12-11); Hair on Hairstyles — resolved before
        // building `res` so opening a tab never builds and sorts twice
        if self.default_chip && !cats.is_empty() {
            self.default_chip = false;
            if self.category.is_none() {
                let pick = if area == Area::Hair { cats.iter().find(|c| c.0 == "Hairstyles") } else { None }.unwrap_or(&cats[0]);
                self.category = Some(pick.0.clone());
                self.focus = 0;
                if self.cam_key() != self.cam_frame_key {
                    self.frame_for_screen();
                }
            }
        }
        // a selected category with nothing left falls back to All, so the grid is never empty for a stale chip
        // (this pass only: the chosen category stays, so clearing the search brings its cards back)
        let stale_cat = self.category.as_deref().is_some_and(|c| !cats.is_empty() && !cats.iter().any(|k| k.0 == c));
        let active_cat = if stale_cat { None } else { self.category.as_deref() };
        let mut res: Vec<usize> = Vec::with_capacity(matched.len() + reset_candidates.len());
        if let Some(sel) = active_cat {
            for i in reset_candidates {
                let m = &self.models[i];
                if models::chip_of(&m.category, &m.name) == sel {
                    res.push(i);
                }
            }
        }
        for i in matched {
            let m = &self.models[i];
            let keep = match active_cat {
                Some(sel) => chip(i) == sel,
                // outfit cards: under their own chip, or in a search; All lists pieces
                None => !models::is_outfit_category(&m.category) || !words.is_empty(),
            };
            if keep {
                res.push(i);
            }
        }
        // by lower-cased name; plain ASCII names (nearly all) compare in place, with no copy per card
        res.sort_by(|&a, &b| {
            let (x, y) = (self.models[a].name.as_str(), self.models[b].name.as_str());
            if x.is_ascii() && y.is_ascii() {
                x.bytes().map(|c| c.to_ascii_lowercase()).cmp(y.bytes().map(|c| c.to_ascii_lowercase()))
            } else {
                x.to_lowercase().cmp(&y.to_lowercase())
            }
        });
        // colour categories by palette (owner 12-10: "organize them by palette"): family, then light to dark
        if res.iter().all(|&i| models::is_swatch_category(&self.models[i].category)) {
            res.sort_by_key(|&i| models::palette_key(&self.models[i].name));
        }
        // tattoos stood together by place-group id, which read as no order at all (owner 12-12): alphabetical now,
        // the place chips still filter by place; other tabs keep their groups. None and Default lead
        if area != Area::Tattoos {
            res.sort_by_key(|&i| self.models[i].group.as_ref().map_or(u32::MAX, |g| g.0));
        }
        // the Bras & Bikinis page (owner 12-13): tops first, the bikini bottoms after them
        if !res.is_empty() && res.iter().all(|&i| models::chip_of(&self.models[i].category, &self.models[i].name) == models::BRAS_BIKINIS) {
            res.sort_by_key(|&i| self.models[i].category.starts_with("Bikini Bottoms"));
        }
        // Random first, then None and Default, then the pieces
        res.sort_by_key(|&i| {
            use cac_core::wardrobe_reset::{decode, Card};
            decode(self.models[i].items[0]).map_or(3, |(_, c)| match c {
                Card::Random => 0,
                Card::None => 1,
                Card::Default => 2,
            })
        });
        // outfits first, in the game's order (their ids follow it: looks, then the story outfit)
        res.sort_by_key(|&i| {
            let m = &self.models[i];
            if models::is_outfit_category(&m.category) { (0, m.items[0]) } else { (1, 0) }
        });
        if area == Area::Addon {
            res.sort_by_key(|&i| addon_rank(&self.models[i].category));
        }
        self.cats = cats;
        self.results = res;
        self.focus = self.focus.min(self.results.len().saturating_sub(1));
        self.dirty = false;
    }
}

/// The status-line toast for a piece the game confirmed worn (`ok`) or refused: its card name when known.
pub(super) fn wear_toast(name: Option<&str>, ok: bool) -> (String, Tone) {
    let name = name.map(str::trim).filter(|n| !n.is_empty());
    match (ok, name) {
        (true, Some(n)) => (format!("Wearing {n}"), Tone::Good),
        (true, None) => ("Wearing it".to_string(), Tone::Good),
        (false, Some(n)) => (format!("Couldn't wear {n}"), Tone::Warn),
        (false, None) => ("Couldn't wear this piece".to_string(), Tone::Warn),
    }
}

#[cfg(test)]
mod wear_toast_tests {
    use super::*;

    #[test]
    fn toast_names_the_card_and_the_outcome() {
        assert_eq!(wear_toast(Some("Bomber"), true), ("Wearing Bomber".to_string(), Tone::Good));
        assert_eq!(wear_toast(Some("Bomber"), false), ("Couldn't wear Bomber".to_string(), Tone::Warn));
        assert_eq!(wear_toast(Some("  "), false).0, "Couldn't wear this piece");
        assert_eq!(wear_toast(None, true).0, "Wearing it");
    }
}
