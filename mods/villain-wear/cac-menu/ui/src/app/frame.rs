use super::*;

impl App {
    // ---- frame

    /// Pixels per design unit and the design size for a canvas (theme::fit with this app's ui_scale or the auto one).
    pub fn fit(&self, px_w: u32, px_h: u32) -> (f32, f32, f32) {
        crate::theme::fit(px_w, px_h, if self.ui_scale_auto { crate::theme::auto_ui_scale(px_h) } else { self.ui_scale })
    }

    pub fn frame(&mut self, input: &Input, cv: &mut Canvas) {
        let (scale, w, h) = self.fit(cv.w, cv.h);
        self.scale = scale;
        self.update(input, w, h, scale);
        let mut tx = self.tx.take().expect("text engine");
        {
            let mut g = Gfx { cv, tx: &mut tx, s: scale };
            self.draw(&mut g);
        }
        self.tx = Some(tx);
    }

    /// Builds the base layer and fills `cv`'s shadow cache for the panel and the rail ahead of the first visible frame
    /// (both depend only on the canvas size and the scale). The picture left in `cv` is overdrawn by the next frame.
    pub fn prewarm_base(&mut self, cv: &mut Canvas) {
        let (scale, w, h) = self.fit(cv.w, cv.h);
        self.scale = scale;
        let Some(mut tx) = self.tx.take() else { return };
        self.compute_geo(&tx, w, h);
        {
            let mut g = Gfx { cv, tx: &mut tx, s: scale };
            self.draw_base(&mut g);
        }
        self.tx = Some(tx);
    }

    /// Draws something other than the studio (the animation wheel) into `cv` with the studio's text engine and scale;
    /// `f` gets the screen's size in design units. Nothing of the studio's state changes.
    pub fn paint_overlay(&mut self, cv: &mut Canvas, f: impl FnOnce(&mut Gfx, f32, f32)) {
        let (scale, w, h) = self.fit(cv.w, cv.h);
        let Some(mut tx) = self.tx.take() else { return };
        {
            let mut g = Gfx { cv, tx: &mut tx, s: scale };
            f(&mut g, w, h);
        }
        self.tx = Some(tx);
    }

    /// Everything except drawing, so tests can drive the interface without a canvas.
    pub fn update(&mut self, input: &Input, w: f32, h: f32, scale: f32) {
        self.scale = scale;
        let dt = input.dt_ms.min(250);
        self.now += dt as u64;
        if self.colourways_dirty && self.colourways != self.colourways_seen.0 {
            self.colourways_seen = (self.colourways.clone(), self.now);
        }
        self.sync_worn_suit_masks();
        self.random_dye_step();
        if self.random_queued && !self.mbrowser.borrow().pending(PendingOp::Apply) && !self.mbrowser.borrow().swap_busy() {
            self.random_character();
        }
        // captures installed or the body changed since the grid was built: the no-capture clothing filter is stale
        let ck = crate::capture_cache::state_key();
        if ck != self.capture_seen {
            self.capture_seen = ck;
            self.refresh();
        }
        // the panel's own clock (the discard confirm's click guard); never wall time
        self.panel.borrow_mut().advance(dt);
        self.backend.advance(dt);
        let prev = std::mem::replace(&mut self.view, self.backend.view());
        if self.view.committed != prev.committed {
            self.drop_equipped_cache();
        }
        self.controls = self.backend.controls();
        let nav = |k: &Key| matches!(k, Key::Up | Key::Down | Key::Left | Key::Right | Key::Accept | Key::Back | Key::CatNext | Key::CatPrev | Key::VarNext | Key::VarPrev);
        if input.pad || input.keys.iter().any(nav) {
            self.device = Device::Pad;
        }
        // the pointer reports a position every frame even when it is still: only a real move, click or wheel turn
        // hands the interface back to the mouse (otherwise the still pointer's hover steals the pad focus each frame)
        let pointer_used = input.click
            || input.right_click
            || input.wheel != 0.0
            || match (input.mouse, self.last_pointer) {
                (Some(m), Some(l)) => (m.0 - l.0).hypot(m.1 - l.1) >= 1.0,
                (Some(_), None) => true,
                _ => false,
            };
        self.last_pointer = input.mouse;
        if pointer_used && !input.pad {
            self.device = Device::Mouse;
        }
        // undo bookkeeping: a committed look the interface did not set itself is a new undo step
        if self.view.committed != self.last_committed {
            self.undo.push(std::mem::replace(&mut self.last_committed, self.view.committed.clone()));
            self.redo.clear();
            self.dirty = true;
        }
        if self.view.committed != self.rebuilt_for {
            self.dirty = true;
        }
        if self.note.as_ref().is_some_and(|n| n.2 <= self.now) {
            self.note = None;
        }
        if self.dirty {
            self.rebuild();
        }
        let tx = self.tx.take().expect("text engine");
        self.compute_geo(&tx, w, h);
        self.clamp_scroll();
        self.tx = Some(tx);
        self.mouse_px = input.mouse;
        // the hold ends with a real move (4 px), not a wobble, or when the pointer leaves
        if let Some(h) = self.hover_hold {
            if h == (-1.0, -1.0) {
                if let Some(m) = input.mouse {
                    self.hover_hold = Some(m);
                }
            } else if input.mouse.is_none_or(|m| (m.0 - h.0).hypot(m.1 - h.1) >= HOVER_HOLD_PX) {
                self.hover_hold = None;
            }
        }
        self.sync_selection();
        self.hit = input.mouse.map(|p| self.hit_test(p, scale)).unwrap_or(Hit::None);
        if self.wear_confirm.is_some() || self.target_confirm.is_some() {
            // the confirm card covers everything: nothing behind it is hovered (no try-on starts under it)
            self.hit = Hit::None;
        }
        let hovered = match self.hit {
            Hit::Wear(p) => Some(p.item),
            _ => None,
        };
        if hovered != self.wear_hover.0 {
            self.wear_hover = (hovered, true);
        }
        self.tooltip = None;
        if let Hit::Ctl(Ctl::PutOn) = self.hit {
            if self.controls.frame_work != crate::backend::FrameWork::On {
                self.tooltip = Some(("Needs the in-game thread test first".to_string(), (self.mouse_px.map_or(0.0, |p| p.0) / scale - 150.0).max(8.0), self.mouse_px.map_or(0.0, |p| p.1) / scale + 24.0));
            }
        }
        if let Hit::Tab(i) = self.hit {
            // the compact rail has no labels: name the tab beside it
            if self.rail_compact() {
                let r = self.geo.tabs[i];
                self.tooltip = Some((Self::tab_label(TABS[i].0, TABS[i].1), r.right() + 12.0, r.y + (r.h - 36.0) / 2.0));
            }
        }
        if let Hit::Btn(b) = self.hit {
            let why = match b {
                Btn::Undo if !self.can_undo() => Some("Nothing to undo"),
                Btn::Redo if !self.can_redo() => Some("Nothing to redo"),
                Btn::Reset if !self.can_reset() => Some("Nothing to reset"),
                Btn::Save if !self.can_save() => Some(if self.host_worn.is_some() {
                    "Nothing worn to save"
                } else {
                    match self.view.status {
                        TryOnStatus::Faulted => "Saving is off after an error",
                        TryOnStatus::Idle => "Checking your character against your look",
                        _ => "Finish or revert the try-on first",
                    }
                }),
                _ => None,
            };
            if let Some(r) = self.geo.btns.iter().find(|(x, _)| *x == b).map(|x| x.1) {
                // an icon-only button on a narrow screen is named by its tooltip
                let t = why.or((r.w <= ICON_BTN_W + 0.5).then(|| Self::btn_label(b)));
                if let Some(t) = t {
                    self.tooltip = Some((t.to_string(), (r.right() - 300.0).max(8.0), r.bottom() + 8.0));
                }
            }
        }
        self.handle_input(input, w, h);
        // layout may have changed (scroll, category): lay out again so what is drawn matches what was hit
        if self.dirty {
            self.rebuild();
        }
        let tx = self.tx.take().expect("text engine");
        self.compute_geo(&tx, w, h);
        self.clamp_scroll();
        self.apply_anchor(&tx, w, h);
        self.scroll_drawn = self.scroll;
        self.tx = Some(tx);
        self.follow_page_focus();
        self.step_try_on();
        self.animate(dt);
        self.camera_tick(input, dt, scale);
    }

    /// Keyboard / pad focus on a page screen (Character, Looks) scrolls the focused control, or the selected saved
    /// look, into view. Only a change of focus scrolls, so the wheel is never fought.
    pub(super) fn follow_page_focus(&mut self) {
        if !matches!(self.tab, Tab::Character | Tab::Looks) {
            return;
        }
        let key = (self.ctl_focus, self.look_sel, self.tab);
        if key == self.page_follow {
            return;
        }
        self.page_follow = key;
        let g = &self.geo;
        let rect = match self.ctl_focus {
            Some(c) => g.ctl.iter().find(|(x, _)| *x == c).map(|x| x.1),
            None if self.tab == Tab::Looks => g.looks.get(self.look_sel).copied(),
            None => None,
        };
        let Some(r) = rect else { return };
        // the rect in content coordinates (the scroll it was laid out with removed)
        let top = r.y + self.scroll - g.grid.y;
        let bottom = top + r.h;
        let margin = 8.0;
        if top - margin < self.scroll_target {
            self.scroll_target = top - margin;
        } else if bottom + margin > self.scroll_target + g.grid.h {
            self.scroll_target = bottom + margin - g.grid.h;
        }
        self.scroll_target = self.scroll_target.clamp(0.0, self.max_scroll());
    }

    pub(super) fn animate(&mut self, dt: u32) {
        let k = 1.0 - (-(dt as f32) / 90.0).exp();
        let hovered: Option<u64> = match self.hit {
            Hit::Card(i) | Hit::CardChip(i, _) | Hit::CardZones(i) => Some(i as u64),
            _ => None,
        };
        let focused = (self.device == Device::Pad && self.area().is_some()).then_some(self.focus as u64);
        let want = hovered.or(focused);
        if let Some(id) = want {
            self.anim.entry(id).or_insert(0.0);
        }
        self.anim.retain(|&id, v| {
            let target = if Some(id) == want { 1.0 } else { 0.0 };
            *v += (target - *v) * k;
            !(target == 0.0 && *v < 0.01)
        });
        // smooth scroll
        self.scroll += (self.scroll_target - self.scroll) * (1.0 - (-(dt as f32) / 70.0).exp());
        if (self.scroll - self.scroll_target).abs() < 0.3 {
            self.scroll = self.scroll_target;
        }
    }

    pub(crate) fn hover_t(&self, idx: usize) -> f32 {
        self.anim.get(&(idx as u64)).copied().unwrap_or(0.0)
    }

    /// A grid that shrank under a host-driven rebuild (see `refresh`) must not leave the scroll past its end.
    pub(super) fn clamp_scroll(&mut self) {
        let max = self.max_scroll().max(self.scroll_floor);
        if self.scroll > max {
            self.scroll = max;
        }
        if self.scroll_target > max {
            self.scroll_target = max;
        }
    }

    pub(super) fn max_scroll(&self) -> f32 {
        (self.geo.content_h - self.geo.grid.h).max(0.0)
    }

    pub(super) fn scroll_to_focus(&mut self) {
        let g = &self.geo;
        if g.cols == 0 {
            return;
        }
        let row = self.focus / g.cols;
        let style_r = self.style_focus.and_then(|k| g.styles.iter().find(|(i, _)| *i == k)).map(|x| x.1);
        let (top, bottom) = match (self.zone, style_r.or_else(|| g.swatches.iter().find(|(v, _)| *v == self.zone_idx).map(|x| x.1)).map(|r| ((), r))) {
            // a focused swatch (or style) in the strip: its own rect, in content coordinates
            (Zone::Variants, Some((_, r))) => {
                let t = r.y + self.scroll - g.grid.y;
                (t - 8.0, t + r.h + 8.0)
            }
            _ => {
                let t = row as f32 * (g.card_h + 16.0) + if g.strip_row.is_some_and(|s| row > s) { g.strip_extra } else { 0.0 };
                (t, t + g.card_h)
            }
        };
        if top < self.scroll_target {
            self.scroll_target = top;
        } else if bottom > self.scroll_target + g.grid.h {
            self.scroll_target = bottom - g.grid.h;
        }
        self.scroll_target = self.scroll_target.clamp(self.scroll_floor, self.max_scroll());
    }

    pub(super) fn set_look(&mut self, look: Appearance, push_undo: bool) {
        if push_undo {
            self.undo.push(self.view.committed.clone());
            self.redo.clear();
        }
        self.last_committed = look.clone();
        self.backend.set_committed(look);
        self.variant_sel.clear();
        self.style_sel.clear();
        self.dirty = true;
        // the look changed under the pointer: whatever it rests on is tried on again (a click there keeps it)
        self.sent = None;
    }

    /// Undo / Redo / Reset that went through (button, key, pad), for the host to mirror on the game's copy.
    /// The pieces chosen to keep since the last call (item ids, in order).
    pub fn take_kept(&mut self) -> Vec<u32> {
        self.take_kept_styled().into_iter().map(|k| k.0).collect()
    }

    /// As `take_kept`, with the wear style chosen for each (Some(variant): chosen in the Style row, the default
    /// variant included; None: the piece keeps its own).
    pub fn take_kept_styled(&mut self) -> Vec<(u32, Option<u32>)> {
        std::mem::take(&mut self.kept)
    }

    /// If `pos` (canvas pixels) is over a clothing/item target that supports hold-left-click to
    /// combine (a wearable item card, variation chip, strip swatch, or style pill), returns that
    /// `Hit`; returns `None` for every other control (tabs, buttons, sliders, colour wheels,
    /// scrollbars, stage, confirm dialogs, reset cards) so those respond immediately on press.
    pub fn combinable_hit_at(&self, pos: Option<(f32, f32)>) -> Option<Hit> {
        if self.wear_confirm.is_some()
            || self.target_confirm.is_some()
            || self.mb_confirm.is_some()
            || self.panel_open
            || self.mb_open
            || self.scale <= 0.0
        {
            return None;
        }
        let p = pos?;
        let hit = self.hit_test(p, self.scale);
        match hit {
            Hit::Card(i) => {
                let &m = self.results.get(i)?;
                let item = self.piece_for(m, Some(self.variant_of(m))).item;
                if cac_core::wardrobe_reset::is_card(item)
                    || cac_core::outfits::is_placeholder(item)
                    || models::is_unwearable_card(&self.models[m])
                {
                    return None;
                }
                Some(hit)
            }
            Hit::CardChip(i, _) if self.results.get(i).is_some() => Some(hit),
            Hit::Swatch(_) | Hit::Style(_) if self.strip_for.is_some() => Some(hit),
            _ => None,
        }
    }

    /// Commits the item targeted by a held left-click (for Combine). Works on single-variant
    /// cards, multi-variant cards (commits the displayed variation without toggling the strip),
    /// card variation chips, strip swatches, and strip style pills. Returns true when a commit
    /// was queued (`take_kept_styled` will carry the item).
    pub fn combine_hit(&mut self, hit: Hit) -> bool {
        let before = self.kept.len();
        self.device = Device::Mouse;
        self.search_focus = false;
        match hit {
            Hit::Card(i) => {
                if let Some(&m) = self.results.get(i) {
                    self.focus = i;
                    let v = self.variant_of(m);
                    let p = self.piece_for(m, Some(v));
                    self.request_commit(p, m);
                }
            }
            Hit::Swatch(v) => {
                if let Some(m) = self.strip_for {
                    let p = self.piece_for(m, Some(v));
                    self.variant_sel.insert(m, v);
                    self.request_commit(p, m);
                }
            }
            Hit::CardChip(i, v) => {
                if let Some(&m) = self.results.get(i) {
                    self.focus = i;
                    let p = self.piece_for(m, Some(v));
                    self.variant_sel.insert(m, v);
                    self.request_commit(p, m);
                }
            }
            Hit::Style(k) => {
                if let Some(m) = self.strip_for {
                    self.commit_style(m, k);
                }
            }
            _ => {}
        }
        self.kept.len() > before
    }

    /// None / Default changes since the last call, each (items off, (item, variant) on): one base change on the host's
    /// copy each, so that one Undo steps back over it as in the menu.
    pub fn take_kind_changes(&mut self) -> Vec<(Vec<u32>, Vec<(u32, u32)>)> {
        std::mem::take(&mut self.kind_changes)
    }

    /// The game's default outfit of the edited lead for the Default cards (None: not known, Default = their own start).
    pub fn set_default_outfit(&mut self, pieces: Option<Vec<Piece>>) {
        self.default_outfit = pieces;
    }

    /// Presses the None or Default card of the chosen chip (Del / Home); false when no chip with such a card is chosen.
    pub(super) fn press_reset_card(&mut self, card: cac_core::wardrobe_reset::Card) -> bool {
        let Some(chip) = self.category.clone().filter(|_| self.area().is_some()) else { return false };
        let m = self.models.iter().position(|m| {
            models::is_reset_card(m) && models::chip_of(&m.category, &m.name) == chip && cac_core::wardrobe_reset::decode(m.items[0]).is_some_and(|(_, c)| c == card)
        });
        match m {
            Some(m) => {
                self.reset_card(m);
                true
            }
            None if card == cac_core::wardrobe_reset::Card::None && self.models.iter().any(|m| models::is_reset_card(m) && models::chip_of(&m.category, &m.name) == chip) => {
                self.note(&format!("{chip}: a body always has one, there is no None"), Tone::Neutral);
                true
            }
            None => false,
        }
    }

    /// A None or Default card (Modmee cat_reset.inc): the kind's pieces off, or back to the default (the game's default
    /// outfit when the host knows it, else how the character started); one Undo step, mirrored on the host's copy.
    /// Random card: one of the cards the menu shows for `chip` that this body can wear and does not wear yet takes the
    /// place of the worn pieces of that kind (as Default does). One Undo step.
    pub(super) fn random_card(&mut self, chip: &str) {
        // one pick at a time: the last one draws, is refused, or times out first (no host: nothing to wait for)
        if let Some((item, until)) = self.random_wait {
            let done = self.host_worn.is_none() || self.now >= until || self.copy_drawn.contains(&item) || self.wear_failed.iter().any(|f| f.0 == item);
            if !done {
                self.random_card_queued = Some(chip.to_string());
                return;
            }
            self.random_wait = None;
        }
        let worn_ids = self.equipped_items();
        let pool: Vec<usize> = self
            .results
            .iter()
            .copied()
            .filter(|&m| models::chip_of(&self.models[m].category, &self.models[m].name) == chip && self.random_pick_ok(m, &worn_ids))
            .collect();
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
        let Some(m) = cac_core::wardrobe_reset::random_index(pool.len(), seed).map(|i| pool[i]) else {
            self.note(&format!("{chip}: nothing else to pick from"), Tone::Neutral);
            return;
        };
        let v = self.random_variant(m, seed.rotate_left(17));
        let p = self.piece_for(m, Some(v));
        let remove: Vec<Piece> = self
            .worn_with_host()
            .into_iter()
            .filter(|w| self.models.iter().find(|x| !models::is_reset_card(x) && x.items.contains(&w.item)).is_some_and(|x| models::chip_of(&x.category, &x.name) == chip))
            .collect();
        let name = self.models[m].name.clone();
        self.random_wait = Some((p.item, self.now + RANDOM_WAIT_MS));
        self.apply_kind_change(cac_core::wardrobe_reset::Change { remove, add: vec![p] });
        self.note(&format!("{chip}: {name}. Undo brings the old one back."), Tone::Good);
    }

    /// Random look's garment dyes: one piece per frame once the preview copy wears it (the host takes one dye at a time).
    pub(super) fn random_dye_step(&mut self) {
        use cac_body_pure::garment_rgb as gd;
        if self.random_dyes.0.is_empty() {
            return;
        }
        if self.now > self.random_dyes.1 {
            self.random_dyes.0.clear();
            return;
        }
        let mut g = gd::lock();
        if !g.enabled || g.pending.is_some() {
            return;
        }
        let Some((i, rgb)) = g.pieces.iter().enumerate().find_map(|(i, p)| {
            self.random_dyes.0.iter().find(|&&(id, _)| id == p.item).map(|&(_, rgb)| (i, rgb))
        }) else {
            return;
        };
        let item = g.pieces[i].item;
        g.selected = i;
        g.pieces[i].dyed_rgb = Some(rgb);
        g.pending = Some(gd::DyeAction::Try { slot: g.pieces[i].slot, item, rgb });
        g.rev += 1;
        drop(g);
        self.random_dyes.0.retain(|&(x, _)| x != item);
        self.garment_dye.reset_sync();
    }

    /// A None / Default / Random change: the look changes at once, the host's copy gets it as one change, one Undo step.
    pub(super) fn apply_kind_change(&mut self, change: cac_core::wardrobe_reset::Change) {
        self.wear_state_reset();
        if self.kind_changes.len() < 16 {
            self.kind_changes.push((change.remove.iter().map(|p| p.item).collect(), change.add.iter().map(|p| (p.item, p.pack)).collect()));
        }
        let look = change.apply(&self.view.committed);
        self.set_look(look, true);
    }

    /// The worn pieces: the look's, plus on the host's preview copy the takeover's base (`set_host_worn`), which holds
    /// pieces the menu's own look never had (r18g: None / Default found nothing to change); the look's piece keeps its
    /// variant.
    pub(super) fn worn_with_host(&self) -> Vec<Piece> {
        let mut worn = self.view.committed.outfit.pieces().to_vec();
        if let Some(h) = &self.host_worn {
            let mut extra: Vec<u32> = h.iter().copied().filter(|i| !worn.iter().any(|p| p.item == *i)).collect();
            extra.sort_unstable();
            worn.extend(extra.into_iter().map(Piece::new));
        }
        worn
    }

    /// A random variation of card `m` the game draws on this body (the lead when the card shows none).
    pub(super) fn random_variant(&self, m: usize, seed: u64) -> usize {
        let items = &self.models[m].items;
        // never a variation the title does not draw or load (or shows nudity without NSFWear)
        let drawn: Vec<usize> = (0..items.len()).filter(|&v| !self.bare_hidden(items[v]) && !self.hidden.contains(&items[v]) && !self.random_skip.contains(&items[v]) && !self.unavailable.contains(&items[v])).collect();
        cac_core::wardrobe_reset::random_index(drawn.len(), seed).map_or(0, |i| drawn[i])
    }

    /// Whether Random may pick card `m`: a piece this body can wear, listed by the menu, and not worn already.
    pub(super) fn random_pick_ok(&self, m: usize, worn: &HashSet<u32>) -> bool {
        let x = &self.models[m];
        !models::is_reset_card(x)
            && !models::is_unwearable_card(x)
            && x.note.is_none()
            && !x.unnamed
            && !models::auto_named(&x.name)
            && !self.is_hidden(x)
            && !self.unavailable_hidden(x)
            && !x.items.iter().any(|i| cac_core::outfits::is_placeholder(*i) || worn.contains(i))
            // a card with a hidden variation stays in play: only that variation is skipped (`random_variant`, owner 12-17)
            && x.items.iter().any(|i| !self.unavailable.contains(i) && !self.hidden.contains(i) && !self.random_skip.contains(i))
            // never a piece the card pictures caught showing nudity (owner 12-17), unless NSFWear is installed
            && (cac_core::addon::is_loaded() || !x.items.iter().any(|i| cac_core::bare::shows_nudity(*i)))
            && self.fits(m)
    }

    /// Whether Random Look may pick card `m` (same as `random_pick_ok`, excluding furry/mascot pieces).
    fn random_look_pick_ok(&self, m: usize, worn: &HashSet<u32>) -> bool {
        self.random_pick_ok(m, worn) && !self.models[m].items.iter().any(|i| self.fur.contains(i))
    }

    /// Random look: a complete coordinated outfit — separates, layered jacket + matching shirt + bottom, one-piece
    /// dress/jumpsuit (sometimes layered with a jacket), or standalone pullover — plus hair, shoes and random
    /// accessories. Respects per-group Settings rules and is one Undo step.
    pub(super) fn random_look(&mut self) {
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
        self.random_look_with_seed(seed);
    }

    /// Deterministic core of `random_look`, callable directly from unit tests with fixed seeds.
    pub fn random_look_with_seed(&mut self, seed: u64) {
        use cac_core::menu_settings::{self as ms, RandomRule};
        use cac_core::wardrobe_reset::{random_index, Change};
        if self.foreign_model {
            // a character that can't wear player clothing: one of its own outfits and a hair colour (owner 12-16)
            self.random_outfit_tried.clear();
            self.random_own_outfit();
            self.random_hair_colour();
            return;
        }
        const HAIR_CATS: [&str; 1] = ["Hairstyles"];
        const TOP_CATS: [&str; 4] = ["T-Shirts & Tops", "Shirts", "Sweatshirts", "Hoodies"];
        const INNER_TOP_CATS: [&str; 2] = ["T-Shirts & Tops", "Shirts"];
        const OUTER_CATS: [&str; 2] = ["Jackets & Coats", "Vests & Gilets"];
        const BOTTOM_CATS: [&str; 4] = ["Pants", "Shorts", "Skirts", "Leggings"];
        const FORMAL_BOTTOM_CATS: [&str; 2] = ["Pants", "Skirts"];
        const ONE_PIECE_CATS: [&str; 2] = ["Dresses & Jumpsuits", "Coveralls & Unitards"];
        const SHOE_CATS: [&str; 1] = ["Shoes"];
        const ACCESSORY_CATS: [&str; 9] = [
            "Glasses",
            "Piercings & Earrings",
            "Necklaces & Chains",
            "Bracelets",
            "Watches",
            "Rings",
            "Headphones & Earbuds",
            "Gloves",
            "Bags",
        ];
        const ACCESSORY_REMOVE: [&str; 10] = [
            "Glasses",
            "Piercings & Earrings",
            "Necklaces & Chains",
            "Bracelets",
            "Watches",
            "Rings",
            "Headphones & Earbuds",
            "Gloves",
            "Bags",
            "Grills",
        ];
        const COVERING: [&str; 11] = [
            "Jackets & Coats",
            "Vests & Gilets",
            "Dresses & Jumpsuits",
            "Outfits & Uniforms",
            "Full Suits",
            "Coveralls & Unitards",
            "Bodysuits & Swimsuits",
            "Animal Suits",
            "Hats & Caps",
            "Helmets",
            "Masks",
        ];

        let is_pullover = |name: &str| {
            let l = name.to_ascii_lowercase();
            l.contains("pullover") || l.contains("hoodie") || l.contains("sweater")
        };
        let is_formal_outer = |name: &str| {
            let l = name.to_ascii_lowercase();
            l.contains("suit") || l.contains("blazer") || l.contains("tuxedo") || l.contains("coat") || l.contains("trench") || l.contains("cardigan")
        };
        let is_dress_outer = |name: &str| {
            let l = name.to_ascii_lowercase();
            !is_pullover(&l)
                && !l.contains("hazmat")
                && !l.contains("track")
                && !l.contains("windbreaker")
                && !l.contains("puffer")
                && !l.contains("vest")
                && !l.contains("gilet")
        };
        let is_formal_inner = |m: &models::Model| {
            let l = m.name.to_ascii_lowercase();
            if m.category == "Shirts" {
                !l.contains("tactical")
            } else {
                m.category == "T-Shirts & Tops" && !l.contains("tank") && !l.contains("graphic") && !l.contains("jersey")
            }
        };

        let mut step_n = 0u64;
        let mut next_seed = || {
            step_n += 1;
            seed.wrapping_add(step_n.wrapping_mul(0x9e37_79b9_7f4a_7c15))
        };

        let worn_ids = self.equipped_items();
        let rules = ms::snapshot().0;
        let worn_all = self.worn_with_host();
        let worn_in = |cats: &[&str]| {
            worn_all
                .iter()
                .any(|p| self.models.iter().any(|x| !models::is_reset_card(x) && x.items.contains(&p.item) && cats.contains(&x.category.as_str())))
        };
        let hair_rule = rules.random_rule(ms::RANDOM_HAIR);
        let tops_rule = rules.random_rule(ms::RANDOM_TOPS);
        let bots_rule = rules.random_rule(ms::RANDOM_BOTTOMS);
        let shoes_rule = rules.random_rule(ms::RANDOM_SHOES);
        let cover_rule = rules.random_rule(ms::RANDOM_COVERING);
        let acc_rule = rules.random_rule(ms::RANDOM_ACCESSORIES);

        let mut add: Vec<Piece> = Vec::new();
        let mut picked_cats: Vec<&str> = Vec::new();
        let mut dye_candidates: Vec<(u32, bool)> = Vec::new(); // (item, is_accent_piece)

        let pool_matching = |cats: &[&str], pred: &dyn Fn(&models::Model) -> bool| -> Vec<usize> {
            (0..self.models.len())
                .filter(|&m| cats.contains(&self.models[m].category.as_str()) && self.random_look_pick_ok(m, &worn_ids) && pred(&self.models[m]))
                .collect()
        };

        // 1. Hair
        if hair_rule.picks(worn_in(&HAIR_CATS)) {
            let pool = pool_matching(&HAIR_CATS, &|_| true);
            let s = next_seed();
            if let Some(m) = random_index(pool.len(), s).map(|i| pool[i]) {
                let v = self.random_variant(m, s.rotate_left(17));
                add.push(self.piece_for(m, Some(v)));
                picked_cats.extend_from_slice(&HAIR_CATS);
            }
        }

        // 2. Outfit silhouette (tops, bottoms, jackets, dresses/jumpsuits)
        let covering_goes = cover_rule.may_remove();
        let worn_one_piece = worn_in(&ONE_PIECE_CATS);
        let want_top = tops_rule.picks(worn_in(&TOP_CATS) || (!covering_goes && worn_one_piece));
        let want_bot = bots_rule.picks(worn_in(&BOTTOM_CATS) || (!covering_goes && worn_one_piece));

        let tops_pool = pool_matching(&TOP_CATS, &|_| true);
        let inner_pool = pool_matching(&INNER_TOP_CATS, &|_| true);
        let bottoms_pool = pool_matching(&BOTTOM_CATS, &|_| true);
        let layer_jackets = pool_matching(&OUTER_CATS, &|m| !is_pullover(&m.name));
        let dress_jackets = pool_matching(&OUTER_CATS, &|m| is_dress_outer(&m.name));
        let pullovers = pool_matching(&["Jackets & Coats"], &|m| is_pullover(&m.name));
        let one_pieces = pool_matching(&ONE_PIECE_CATS, &|m| !m.name.to_ascii_lowercase().contains("hazmat"));

        if want_top && want_bot {
            #[derive(Clone, Copy)]
            enum Style {
                Separates,
                JacketShirt,
                OnePiece,
                Pullover,
            }
            let mut choices: Vec<(Style, usize)> = Vec::new();
            if !tops_pool.is_empty() && !bottoms_pool.is_empty() {
                choices.push((Style::Separates, 35));
            }
            if covering_goes && !layer_jackets.is_empty() && !inner_pool.is_empty() && !bottoms_pool.is_empty() {
                choices.push((Style::JacketShirt, 30));
            }
            if covering_goes && !one_pieces.is_empty() {
                choices.push((Style::OnePiece, 25));
            }
            if covering_goes && !pullovers.is_empty() && !bottoms_pool.is_empty() {
                choices.push((Style::Pullover, 10));
            }
            let total_w: usize = choices.iter().map(|(_, w)| *w).sum();
            let chosen = if total_w > 0 {
                let mut roll = random_index(total_w, next_seed()).unwrap_or(0);
                let mut pick = choices[0].0;
                for &(st, w) in &choices {
                    if roll < w {
                        pick = st;
                        break;
                    }
                    roll -= w;
                }
                Some(pick)
            } else {
                None
            };

            match chosen {
                Some(Style::Separates) => {
                    let s1 = next_seed();
                    if let Some(m) = random_index(tops_pool.len(), s1).map(|i| tops_pool[i]) {
                        let p = self.piece_for(m, Some(self.random_variant(m, s1.rotate_left(17))));
                        dye_candidates.push((p.item, true));
                        add.push(p);
                        picked_cats.extend_from_slice(&TOP_CATS);
                    }
                    let s2 = next_seed();
                    if let Some(m) = random_index(bottoms_pool.len(), s2).map(|i| bottoms_pool[i]) {
                        let p = self.piece_for(m, Some(self.random_variant(m, s2.rotate_left(17))));
                        dye_candidates.push((p.item, false));
                        add.push(p);
                        picked_cats.extend_from_slice(&BOTTOM_CATS);
                    }
                }
                Some(Style::JacketShirt) => {
                    let sj = next_seed();
                    let jm = layer_jackets[random_index(layer_jackets.len(), sj).unwrap_or(0)];
                    let formal = is_formal_outer(&self.models[jm].name);
                    let jp = self.piece_for(jm, Some(self.random_variant(jm, sj.rotate_left(17))));
                    dye_candidates.push((jp.item, false));
                    add.push(jp);
                    picked_cats.extend_from_slice(&OUTER_CATS);

                    let matched_inner: Vec<usize> = if formal {
                        let f: Vec<usize> = inner_pool.iter().copied().filter(|&m| is_formal_inner(&self.models[m])).collect();
                        if f.is_empty() { inner_pool.clone() } else { f }
                    } else {
                        inner_pool.clone()
                    };
                    let st = next_seed();
                    if let Some(m) = random_index(matched_inner.len(), st).map(|i| matched_inner[i]) {
                        let p = self.piece_for(m, Some(self.random_variant(m, st.rotate_left(17))));
                        dye_candidates.push((p.item, true));
                        add.push(p);
                        picked_cats.extend_from_slice(&TOP_CATS);
                    }

                    let matched_bot: Vec<usize> = if formal {
                        let f: Vec<usize> = bottoms_pool
                            .iter()
                            .copied()
                            .filter(|&m| FORMAL_BOTTOM_CATS.contains(&self.models[m].category.as_str()))
                            .collect();
                        if f.is_empty() { bottoms_pool.clone() } else { f }
                    } else {
                        bottoms_pool.clone()
                    };
                    let sb = next_seed();
                    if let Some(m) = random_index(matched_bot.len(), sb).map(|i| matched_bot[i]) {
                        let p = self.piece_for(m, Some(self.random_variant(m, sb.rotate_left(17))));
                        dye_candidates.push((p.item, false));
                        add.push(p);
                        picked_cats.extend_from_slice(&BOTTOM_CATS);
                    }
                }
                Some(Style::OnePiece) => {
                    let sd = next_seed();
                    let dm = one_pieces[random_index(one_pieces.len(), sd).unwrap_or(0)];
                    let is_dress = self.models[dm].name.to_ascii_lowercase().contains("dress");
                    let dp = self.piece_for(dm, Some(self.random_variant(dm, sd.rotate_left(17))));
                    dye_candidates.push((dp.item, true));
                    add.push(dp);
                    // One-piece replaces worn tops and bottoms cleanly.
                    picked_cats.extend_from_slice(&TOP_CATS);
                    picked_cats.extend_from_slice(&BOTTOM_CATS);
                    picked_cats.extend_from_slice(&ONE_PIECE_CATS);
                    // ~35% of dresses also get a complementary outer jacket.
                    let sj = next_seed();
                    if is_dress && !dress_jackets.is_empty() && random_index(100, sj).unwrap_or(99) < 35 {
                        let sj2 = next_seed();
                        let jm = dress_jackets[random_index(dress_jackets.len(), sj2).unwrap_or(0)];
                        let jp = self.piece_for(jm, Some(self.random_variant(jm, sj2.rotate_left(17))));
                        dye_candidates.push((jp.item, false));
                        add.push(jp);
                        picked_cats.extend_from_slice(&OUTER_CATS);
                    }
                }
                Some(Style::Pullover) => {
                    let sp = next_seed();
                    let pm = pullovers[random_index(pullovers.len(), sp).unwrap_or(0)];
                    let pp = self.piece_for(pm, Some(self.random_variant(pm, sp.rotate_left(17))));
                    dye_candidates.push((pp.item, true));
                    add.push(pp);
                    picked_cats.extend_from_slice(&TOP_CATS);
                    picked_cats.extend_from_slice(&OUTER_CATS);

                    let sb = next_seed();
                    if let Some(m) = random_index(bottoms_pool.len(), sb).map(|i| bottoms_pool[i]) {
                        let p = self.piece_for(m, Some(self.random_variant(m, sb.rotate_left(17))));
                        dye_candidates.push((p.item, false));
                        add.push(p);
                        picked_cats.extend_from_slice(&BOTTOM_CATS);
                    }
                }
                None => {
                    // Sparse catalog fallback (e.g. only tops or only bottoms available)
                    if !tops_pool.is_empty() {
                        let s = next_seed();
                        let m = tops_pool[random_index(tops_pool.len(), s).unwrap_or(0)];
                        let p = self.piece_for(m, Some(self.random_variant(m, s.rotate_left(17))));
                        dye_candidates.push((p.item, true));
                        add.push(p);
                        picked_cats.extend_from_slice(&TOP_CATS);
                    }
                    if !bottoms_pool.is_empty() {
                        let s = next_seed();
                        let m = bottoms_pool[random_index(bottoms_pool.len(), s).unwrap_or(0)];
                        let p = self.piece_for(m, Some(self.random_variant(m, s.rotate_left(17))));
                        dye_candidates.push((p.item, false));
                        add.push(p);
                        picked_cats.extend_from_slice(&BOTTOM_CATS);
                    }
                }
            }
        } else {
            if want_top && !tops_pool.is_empty() {
                let s = next_seed();
                let m = tops_pool[random_index(tops_pool.len(), s).unwrap_or(0)];
                let p = self.piece_for(m, Some(self.random_variant(m, s.rotate_left(17))));
                dye_candidates.push((p.item, true));
                add.push(p);
                picked_cats.extend_from_slice(&TOP_CATS);
            }
            if want_bot && !bottoms_pool.is_empty() {
                let s = next_seed();
                let m = bottoms_pool[random_index(bottoms_pool.len(), s).unwrap_or(0)];
                let p = self.piece_for(m, Some(self.random_variant(m, s.rotate_left(17))));
                dye_candidates.push((p.item, false));
                add.push(p);
                picked_cats.extend_from_slice(&BOTTOM_CATS);
            }
        }

        // 3. Shoes
        if shoes_rule.picks(worn_in(&SHOE_CATS)) {
            let pool = pool_matching(&SHOE_CATS, &|_| true);
            let s = next_seed();
            if let Some(m) = random_index(pool.len(), s).map(|i| pool[i]) {
                let p = self.piece_for(m, Some(self.random_variant(m, s.rotate_left(17))));
                dye_candidates.push((p.item, false));
                add.push(p);
                picked_cats.extend_from_slice(&SHOE_CATS);
            }
        }

        // 4. Random accessories (2-4 distinct slots so nothing collides; never masks or fur paws)
        let mut clear_accessories = false;
        if acc_rule.picks(worn_in(&ACCESSORY_REMOVE)) {
            let mut avail: Vec<(&str, Vec<usize>)> = ACCESSORY_CATS
                .iter()
                .filter_map(|&c| {
                    let p = pool_matching(&[c], &|_| true);
                    (!p.is_empty()).then_some((c, p))
                })
                .collect();
            if !avail.is_empty() {
                clear_accessories = acc_rule.may_remove();
                let target = if avail.len() <= 2 {
                    avail.len()
                } else {
                    (2 + random_index(3, next_seed()).unwrap_or(0)).min(avail.len())
                };
                for _ in 0..target {
                    let si = next_seed();
                    let idx = random_index(avail.len(), si).unwrap_or(0);
                    let (_, pool) = avail.swap_remove(idx);
                    let sm = next_seed();
                    if let Some(m) = random_index(pool.len(), sm).map(|i| pool[i]) {
                        let v = self.random_variant(m, sm.rotate_left(17));
                        add.push(self.piece_for(m, Some(v)));
                    }
                }
            }
        }

        if add.is_empty() && !(covering_goes && COVERING.iter().any(|c| worn_in(&[*c]))) {
            self.note("Nothing to pick a random look from", Tone::Neutral);
            return;
        }
        let replaced = |c: &str| {
            (covering_goes && COVERING.contains(&c))
                || (clear_accessories && ACCESSORY_REMOVE.contains(&c))
                || picked_cats.contains(&c)
        };
        let remove: Vec<Piece> = self
            .worn_with_host()
            .into_iter()
            .filter(|p| self.models.iter().find(|x| !models::is_reset_card(x) && x.items.contains(&p.item)).is_some_and(|x| replaced(&x.category)))
            .collect();

        // Coordinated colour palette for clothing dyes (~35% keep stock print/denim; hair & accessories stay stock).
        let base_h = random_index(360, next_seed()).unwrap_or(0) as f32;
        let scheme = random_index(3, next_seed()).unwrap_or(0);
        let mut dyed: Vec<(u32, [u8; 3])> = Vec::new();
        for (idx, (item, accent)) in dye_candidates.into_iter().enumerate() {
            let sd = next_seed();
            if random_index(100, sd).unwrap_or(0) < 35 {
                continue;
            }
            let h_shift = match scheme {
                0 => 0.0,
                1 => match idx % 3 {
                    0 => 0.0,
                    1 => 30.0,
                    _ => 330.0,
                },
                _ => match idx % 3 {
                    0 => 0.0,
                    1 => 150.0,
                    _ => 210.0,
                },
            };
            let h = (base_h + h_shift) % 360.0;
            let (s, v) = if accent {
                (
                    0.22 + random_index(54, sd.rotate_left(11)).unwrap_or(0) as f32 / 100.0,
                    0.48 + random_index(48, sd.rotate_left(23)).unwrap_or(0) as f32 / 100.0,
                )
            } else {
                (
                    0.10 + random_index(42, sd.rotate_left(11)).unwrap_or(0) as f32 / 100.0,
                    0.40 + random_index(45, sd.rotate_left(23)).unwrap_or(0) as f32 / 100.0,
                )
            };
            dyed.push((item, dye_hsv(h, s, v)));
        }

        let change = Change { remove, add };
        self.apply_kind_change(change);
        // colours: a random hair dye on the copy (kept with Keep like any hair colour) and coordinated garment dyes;
        // the hair colour only when the hairstyle rule leaves hair to the look
        if hair_rule == RandomRule::Random {
            self.random_hair_colour();
        }
        self.random_dyes = (dyed, self.now + 10_000);
        self.note("Random look. Undo brings the old one back.", Tone::Good);
    }

    /// Random character: becomes a random model the browser allows without a confirm; once the change is done the new
    /// character gets a random look (`set_foreign_model` runs it), unless it cannot wear player clothing.
    /// A random character; `look`: a random look on it once it stands there.
    pub(super) fn random_character(&mut self) {
        if self.mbrowser.borrow().pending(PendingOp::Apply) || self.mbrowser.borrow().swap_busy() {
            self.random_queued = true;
            self.note("Still changing character... the next one follows.", Tone::Neutral);
            return;
        }
        self.random_queued = false;
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
        let Some(apply) = self.mbrowser.borrow_mut().select_random(seed) else {
            self.note("No other character to pick", Tone::Neutral);
            return;
        };
        self.model_tried = true;
        self.mb_push(apply);
        self.note("Changing character...", Tone::Neutral);
    }

    pub(super) fn reset_card(&mut self, m: usize) {
        use cac_core::wardrobe_reset::{self as wr, Card};
        let Some((_, card)) = wr::decode(self.models[m].items[0]) else { return };
        let chip = models::chip_of(&self.models[m].category, &self.models[m].name);
        let kind_of = |item: u32| {
            self.models.iter().find(|x| !models::is_reset_card(x) && x.items.contains(&item)).map(|x| models::chip_of(&x.category, &x.name))
        };
        let worn = self.worn_with_host();
        let change = match card {
            Card::Random => {
                self.random_card(&chip);
                return;
            }
            Card::None => wr::none(&worn, kind_of, &chip),
            Card::Default => {
                let source = self.default_outfit.clone().unwrap_or_else(|| self.start.outfit.pieces().to_vec());
                wr::default(&worn, &source, kind_of, &chip)
            }
        };
        if change.is_empty() {
            self.note(&format!("{chip}: {} already", if card == Card::None { "none" } else { "the default" }), Tone::Neutral);
            return;
        }
        self.apply_kind_change(change);
        self.note(&format!("{chip}: {}. Undo brings it back.", if card == Card::None { "all off" } else { "back to the default" }), Tone::Neutral);
    }

    /// The worn chip hover when it changed since the last call: Some(Some(item)) previews the look without `item`,
    /// Some(None) ends that preview; None: unchanged.
    /// The host's hover dwell before a preview starts (the game: `HOVER_DWELL_MS`; 0 = at once).
    pub fn set_hover_dwell_ms(&mut self, ms: u64) {
        self.hover_dwell_ms = ms;
    }

    pub fn take_wear_hover(&mut self) -> Option<Option<u32>> {
        let (item, changed) = self.wear_hover;
        self.wear_hover.1 = false;
        changed.then_some(item)
    }

    pub fn take_removed(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.removed)
    }

    pub fn take_look_actions(&mut self) -> Vec<Btn> {
        std::mem::take(&mut self.look_actions)
    }

    /// True once per confirmed Wear (the card's Wear button, A or Enter on it). The host wears the look on the player.
    pub fn take_wear(&mut self) -> bool {
        std::mem::take(&mut self.wear_asked)
    }

    /// True once per Clean button press. The host washes blood, dirt, grime, and wetness off the player and preview copy.
    pub fn take_clean_request(&mut self) -> bool {
        std::mem::take(&mut self.pending_clean)
    }

    /// The Wear just taken changes the outfit (a kept card). `false`: only eyes, face, body or bounce changed, which Wear
    /// saves without dressing the player again (owner 12-13: an eye-colour-only Wear re-dressed the player and the
    /// title then rebuilt them from their inventory, nearly nude).
    pub fn wear_changes_outfit(&self) -> bool {
        self.wear_outfit
    }

    /// True once per Set photo spot press (Looks tab). The host saves the player's place as the photo spot.
    /// The edited body (the character file's `sex` line).
    pub fn edited_body(&self) -> Gender {
        self.body
    }

    /// The look to export as a shared character file, once per press of Export (name, look).
    pub fn take_export(&mut self) -> Option<(String, Appearance)> {
        self.export_asked.take()
    }

    /// True once per press of Import: the host lists the shared character files (`add_shared`).
    pub fn take_import(&mut self) -> bool {
        std::mem::take(&mut self.import_asked)
    }

    /// The saved look whose person the host spawns, once per press of Spawn (Kerosene's Saved NPCs: Spawn Them).
    pub fn take_spawn(&mut self) -> Option<Appearance> {
        self.spawn_asked.take()
    }

    /// The saved look the targeted person should wear, once per press of Dress target.
    pub fn take_dress_target(&mut self) -> Option<Appearance> {
        self.dress_asked.take()
    }

    /// True once per press of Copy bug report: the host puts the report on the clipboard and answers with `show_notice`.
    pub fn take_bug_report(&mut self) -> bool {
        std::mem::take(&mut self.bug_report_asked)
    }

    /// True once per press of To wardrobe: the host reads the title's wardrobe slots (`set_wardrobe_slots`).
    pub fn take_wardrobe_read(&mut self) -> bool {
        std::mem::take(&mut self.ward_read_asked)
    }

    /// The slots the host read (Err: why they cannot be used now). Also clears a pending confirmation.
    pub fn set_wardrobe_slots(&mut self, slots: Result<Vec<WardSlot>, String>) {
        self.ward_slots = Some(slots);
        self.ward_confirm = None;
    }

    /// The look to save into a wardrobe slot, once per confirmed press: (slot, name, look). The host answers with
    /// `show_notice` and a fresh `set_wardrobe_slots`.
    pub fn take_wardrobe_save(&mut self) -> Option<(usize, String, Appearance)> {
        self.ward_save_asked.take()
    }

    /// For the bug report: the lead being edited and every worn item with its card name (empty when no card lists it).
    pub fn report_worn(&self) -> (&'static str, Vec<(u32, String)>) {
        let mut ids: Vec<u32> = self.equipped_items().iter().copied().collect();
        ids.sort_unstable();
        let worn = ids
            .into_iter()
            .map(|id| {
                let name = self.models.iter().find(|m| m.items.contains(&id)).map(|m| m.name.clone()).unwrap_or_default();
                (id, name)
            })
            .collect();
        (self.who().0, worn)
    }

    /// The shared characters the host read, as saved looks ("Shared: <name>"), each in the book of the lead it was
    /// made for (`None`: not said, the open lead's). A name or look already in that book is not added twice, nor one
    /// past `MAX_LOOKS_PER_LEAD`. Returns how many were added. (12-19: every import went into the open lead's book, so
    /// a Lucia character imported while Jason was open became one of Jason's looks.)
    pub fn add_shared(&mut self, looks: Vec<(String, Appearance, Option<Gender>)>) -> usize {
        let mut n = 0;
        for (name, look, lead) in looks {
            let lead = lead.unwrap_or(self.body);
            let name = format!("Shared: {name}");
            let book = if lead == self.body {
                &mut self.saved
            } else {
                match self.lead_book.iter().position(|(g, _)| *g == lead) {
                    Some(i) => &mut self.lead_book[i].1.saved,
                    None => {
                        self.lead_book.push((lead, LeadState::default()));
                        &mut self.lead_book.last_mut().unwrap().1.saved
                    }
                }
            };
            if book.len() >= MAX_LOOKS_PER_LEAD || book.iter().any(|(s, l)| *s == name || *l == look) {
                continue;
            }
            book.push((name, look));
            self.mark_saved_dirty(lead);
            n += 1;
        }
        if n > 0 {
            self.dirty = true;
        }
        n
    }

    /// A look the host made (Saved NPCs) into the book of `lead` (`None`: the open lead's), under `name`, numbered when
    /// taken. Err: the book is full.
    pub fn add_named_look(&mut self, name: &str, look: Appearance, lead: Option<Gender>) -> Result<String, String> {
        let lead = lead.filter(|g| *g != Gender::Any).unwrap_or(self.body);
        let book = if lead == self.body {
            &mut self.saved
        } else {
            match self.lead_book.iter().position(|(g, _)| *g == lead) {
                Some(i) => &mut self.lead_book[i].1.saved,
                None => {
                    self.lead_book.push((lead, LeadState::default()));
                    &mut self.lead_book.last_mut().unwrap().1.saved
                }
            }
        };
        if book.len() >= MAX_LOOKS_PER_LEAD {
            return Err(format!("All {MAX_LOOKS_PER_LEAD} look slots are full: delete one in Looks"));
        }
        let name = unique_name(name, book);
        book.push((name.clone(), look));
        self.mark_saved_dirty(lead);
        self.dirty = true;
        Ok(name)
    }

    #[cfg(feature = "testkit")]
    pub fn take_photo_spot(&mut self) -> bool {
        std::mem::take(&mut self.photo_spot_asked)
    }

    /// The Wear confirm card is shown (the host takes the preview off the copy while it is, so the copy wears the base).
    pub fn wear_confirm_open(&self) -> bool {
        self.wear_confirm.is_some()
    }

    /// The confirm card's focused button while shown (`Apply` = Wear).
    pub fn wear_confirm_focus(&self) -> Option<ConfirmButton> {
        self.wear_confirm
    }

    /// Where the Wear confirm card lies (the middle of the canvas).
    pub(crate) fn wear_confirm_layout(&self) -> model_confirm::ConfirmLayout {
        let (w, h) = (self.geo.w.max(1.0), self.geo.h.max(1.0));
        let cw = (w - 48.0).clamp(40.0, 668.0);
        model_confirm::layout(Rect::new((w - cw) / 2.0, h * 0.22, cw, (h * 0.5).clamp(88.0, 368.0)))
    }

    /// Canvas-pixel centre of a Wear confirm button (for scripted drivers and tests).
    pub fn wear_confirm_pos(&self, b: ConfirmButton) -> Option<(f32, f32)> {
        self.wear_confirm?;
        let r = self.wear_confirm_layout().rect_of(b);
        Some(((r.x + r.w / 2.0) * self.scale, (r.y + r.h / 2.0) * self.scale))
    }

    /// The Hair tab's "Any colour" chip is selected: the colour wheel stands where the cards would.
    pub(crate) fn hair_colour_shown(&self) -> bool {
        self.tab == Tab::Hair && self.category.as_deref() == Some(crate::hair_colour_panel::CHIP)
    }

    pub(crate) fn garment_dye_shown(&self) -> bool {
        Self::dye_tab(self.tab) && self.garment_dye_open && crate::garment_dye_panel::enabled()
    }
}
