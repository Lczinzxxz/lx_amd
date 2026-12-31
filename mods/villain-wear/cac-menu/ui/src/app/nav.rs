use super::*;

impl App {
    /// Opens the strip of result `i` under its row (closing it when it is already open, switching from another card's).
    /// The card stays where it is on screen, and nothing under the still pointer is tried on until it moves.
    pub(super) fn open_strip(&mut self, i: usize, toggle: bool) {
        let Some(&m) = self.results.get(i) else { return };
        if !self.opens_strip(m) {
            return;
        }
        self.style_focus = None;
        self.zones_focus = false;
        // where the card was DRAWN when it was clicked (a glide may have moved the grid since that frame's layout)
        let top = self.geo.cards.iter().find(|(x, _)| *x == i).map(|(_, r)| r.y + (self.scroll - self.scroll_drawn));
        // a glide in progress stops: the clicked card stays where it was clicked
        self.scroll_target = self.scroll;
        self.strip_for = if toggle && self.strip_for == Some(m) { None } else { Some(m) };
        self.focus = i;
        self.anchor = top.map(|y| (i, y));
        self.hold_hover();
    }

    /// Closes the open strip (Back, Escape, right click), keeping whatever is being tried on.
    pub(super) fn close_strip(&mut self) {
        if let Some(m) = self.strip_for.take() {
            // the variation being tried on becomes the card's selection, so the card (which keeps the focus) goes on
            // showing it: closing is not reverting
            if let Some(v) = self.sent.and_then(|p| self.models[m].items.iter().position(|&it| it == p.item)) {
                self.variant_sel.insert(m, v);
                self.pad_grid_armed = true;
            }
            if let Some(i) = self.results.iter().position(|&x| x == m) {
                let top = self.geo.cards.iter().find(|(x, _)| *x == i).map(|(_, r)| r.y + (self.scroll - self.scroll_drawn));
                self.scroll_target = self.scroll;
                self.anchor = top.map(|y| (i, y));
                self.focus = i;
            }
            if self.zone == Zone::Variants {
                self.zone = Zone::Grid;
            }
            self.style_focus = None;
            self.zones_focus = false;
            self.hold_hover();
        }
    }

    pub(super) fn hold_hover(&mut self) {
        if self.device == Device::Mouse {
            self.hover_hold = self.mouse_px;
        }
    }

    /// After a layout change asked for by `open_strip` / `close_strip`: put the anchored card back where it was, then
    /// bring the open strip into view without pushing its card off the top.
    pub(super) fn apply_anchor(&mut self, tx: &Text, w: f32, h: f32) {
        let Some((i, y0)) = self.anchor.take() else { return };
        if let Some(r) = self.geo.cards.iter().find(|(x, _)| *x == i).map(|x| x.1) {
            let d = r.y - y0;
            if d.abs() > 0.01 {
                let max = self.max_scroll();
                // at the top of the grid the card can only stay put by resting above the top: allow exactly that
                self.scroll_floor = self.scroll_floor.min(self.scroll + d).min(0.0);
                self.scroll = (self.scroll + d).clamp(self.scroll_floor, max.max(self.scroll_floor));
                self.scroll_target = (self.scroll_target + d).clamp(self.scroll_floor, max.max(self.scroll_floor));
                self.compute_geo(tx, w, h);
            }
        }
        if let (Some(s), Some(r)) = (self.geo.strip, self.geo.cards.iter().find(|(x, _)| *x == i).map(|x| x.1)) {
            // the whole strip when there is room for it, never pushing its card out of view (at most to the grid's top)
            let over = s.bottom() - self.geo.grid.bottom();
            let room = r.y - self.geo.grid.y;
            if over > 0.0 && room > 0.0 {
                self.scroll_target = (self.scroll_target + over.min(room)).clamp(self.scroll_floor, self.max_scroll().max(self.scroll_floor));
            }
        }
    }

    /// Keyboard and pad inside the variation strip: left and right walk the variations, up and down move to the
    /// nearest swatch of the row above or below; up from the top row returns to the card, down from the bottom row
    /// goes on to the card under it.
    pub(super) fn nav_variants(&mut self, k: Key) {
        let Some(&m) = self.results.get(self.focus) else {
            self.zone = Zone::Grid;
            return;
        };
        let n = self.models[m].items.len();
        let i = self.zone_idx.min(n - 1);
        // the Style row under the variations (findings/CS-wear-styles.md): left / right walk the styles (each tried on),
        // up returns to the variations, down goes on to the card below
        let styles = self.style_row_item(m).map_or(0, |it| self.styles_ref(it).len());
        let has_zones = self.geo.strip_zones.is_some();
        if self.zones_focus {
            match k {
                Key::Up => {
                    self.zones_focus = false;
                    if styles > 0 {
                        let item = self.style_row_item(m).unwrap_or(0);
                        self.style_focus = Some(self.current_style(m, item).unwrap_or(0).min(styles - 1));
                    } else if n <= 1 {
                        self.zone = Zone::Grid;
                    }
                }
                Key::Down => {
                    self.zones_focus = false;
                    self.zone = Zone::Grid;
                    let below = self.focus + self.geo.cols.max(1);
                    if below < self.results.len() {
                        self.focus = below;
                    }
                }
                _ => {}
            }
            self.scroll_to_focus();
            return;
        }
        if let Some(sk) = self.style_focus {
            match k {
                Key::Left => self.style_focus = Some(sk.saturating_sub(1)),
                Key::Right => self.style_focus = Some((sk + 1).min(styles.saturating_sub(1))),
                Key::Up => self.style_focus = None,
                Key::Down if has_zones => {
                    self.style_focus = None;
                    self.zones_focus = true;
                }
                Key::Down => {
                    self.style_focus = None;
                    self.zone = Zone::Grid;
                    let below = self.focus + self.geo.cols.max(1);
                    if below < self.results.len() {
                        self.focus = below;
                    }
                }
                _ => {}
            }
            self.scroll_to_focus();
            return;
        }
        let next = match k {
            Key::Left => Some(i.saturating_sub(1)),
            Key::Right => Some((i + 1).min(n - 1)),
            Key::Up | Key::Down => {
                let sw = &self.geo.swatches;
                let Some(cur) = sw.iter().find(|(v, _)| *v == i).map(|x| x.1) else { return };
                let (cx, cy) = (cur.x + cur.w / 2.0, cur.y + cur.h / 2.0);
                let down = k == Key::Down;
                // the nearest swatch on the next row in that direction
                let row_y = sw.iter().map(|(_, r)| r.y + r.h / 2.0).filter(|&y| if down { y > cy + 1.0 } else { y < cy - 1.0 }).fold(None, |a: Option<f32>, y| Some(match a {
                    None => y,
                    Some(b) if down => b.min(y),
                    Some(b) => b.max(y),
                }));
                row_y.and_then(|ry| sw.iter().filter(|(_, r)| (r.y + r.h / 2.0 - ry).abs() < 1.0).min_by(|a, b| (a.1.x + a.1.w / 2.0 - cx).abs().total_cmp(&(b.1.x + b.1.w / 2.0 - cx).abs())).map(|x| x.0))
            }
            _ => Some(i),
        };
        match next {
            Some(v) => {
                self.zone_idx = v;
                self.variant_sel.insert(m, v);
                self.scroll_to_focus();
            }
            None if k == Key::Up => {
                self.zone = Zone::Grid;
                self.scroll_to_focus();
            }
            None if k == Key::Down && styles > 0 => {
                // into the Style row, on the style worn or chosen now
                let item = self.style_row_item(m).unwrap_or(0);
                self.style_focus = Some(self.current_style(m, item).unwrap_or(0).min(styles - 1));
                self.scroll_to_focus();
            }
            None if k == Key::Down && has_zones => {
                self.zones_focus = true;
                self.scroll_to_focus();
            }
            None if k == Key::Down => {
                self.zone = Zone::Grid;
                let below = self.focus + self.geo.cols.max(1);
                if below < self.results.len() {
                    self.focus = below;
                }
                self.scroll_to_focus();
            }
            None => {}
        }
    }

    pub(super) fn chip_index(&self) -> usize {
        self.category.as_ref().and_then(|c| self.cats.iter().position(|x| &x.0 == c)).unwrap_or(self.cats.len())
    }

    /// Arrow keys and the D-pad: between and inside the browser's zones (search, categories, filters,
    /// worn pieces, grid), or down the saved looks.
    pub(super) fn nav(&mut self, k: Key) {
        self.device = Device::Pad;
        if self.area().is_none() {
            match self.tab {
                Tab::Character => {
                    // Left / Right on an option row step its value (a switch flips) instead of moving the focus
                    if let (Some(Ctl::Option(i)), Key::Left | Key::Right) = (self.ctl_focus, k) {
                        cac_core::menu_settings::ui_step(i, if k == Key::Left { -1 } else { 1 });
                        self.dirty = true;
                        return;
                    }
                    if let (Some(Ctl::Walk), Key::Left | Key::Right) = (self.ctl_focus, k) {
                        cac_body_pure::walk::ui_step(if k == Key::Left { -1 } else { 1 });
                        self.dirty = true;
                        return;
                    }
                    if let (Some(Ctl::LookStepper), Key::Left | Key::Right) = (self.ctl_focus, k) {
                        let n = self.controls.look_count;
                        if n > 0 {
                            let cur = self.controls.look.min(n - 1);
                            let next = if k == Key::Left { (cur + n - 1) % n } else { (cur + 1) % n };
                            self.ctl_activate(Ctl::LookPick(next));
                        }
                        return;
                    }
                    self.ctl_nav(k);
                }
                Tab::Looks => {
                    let on_top = matches!(self.ctl_focus, Some(Ctl::SaveOutfit | Ctl::PutOn | Ctl::ClearOutfit));
                    let on_bottom = matches!(self.ctl_focus, Some(Ctl::LookBtn(_)));
                    let last_look = self.saved.len().min(LOOKS_SHOWN).saturating_sub(1);
                    if on_top {
                        if k == Key::Down {
                            if !self.saved.is_empty() {
                                self.ctl_focus = None;
                                self.look_sel = 0;
                            } else {
                                self.ctl_focus = self.geo.look_btns.first().map(|(a, _)| Ctl::LookBtn(*a));
                            }
                        } else {
                            let _ = self.ctl_nav(k);
                        }
                    } else if on_bottom {
                        let on_first_btn_row = matches!(
                            self.ctl_focus,
                            Some(Ctl::LookBtn(LookAct::Apply | LookAct::Overwrite | LookAct::Delete | LookAct::New))
                        );
                        if k == Key::Up && on_first_btn_row {
                            if !self.saved.is_empty() {
                                self.ctl_focus = None;
                                self.look_sel = last_look;
                            } else {
                                self.ctl_focus = Some(Ctl::SaveOutfit);
                            }
                        } else {
                            let _ = self.ctl_nav(k);
                        }
                    } else if !self.saved.is_empty() {
                        self.confirm_delete = None;
                        match k {
                            Key::Up if self.look_sel == 0 => self.ctl_focus = Some(Ctl::SaveOutfit),
                            Key::Up => self.look_sel = self.look_sel.saturating_sub(1),
                            Key::Down if self.look_sel >= last_look => {
                                self.ctl_focus = self.geo.look_btns.first().map(|(a, _)| Ctl::LookBtn(*a));
                            }
                            Key::Down => self.look_sel = (self.look_sel + 1).min(last_look),
                            _ => {}
                        }
                    } else if k == Key::Up {
                        self.ctl_focus = Some(Ctl::SaveOutfit);
                    } else if k == Key::Down {
                        self.ctl_focus = self.geo.look_btns.first().map(|(a, _)| Ctl::LookBtn(*a));
                    }
                }
                _ => {}
            }
            return;
        }
        let in_row = |me: &Self, n: usize| match k {
            Key::Left => me.zone_idx.saturating_sub(1),
            Key::Right => (me.zone_idx + 1).min(n.saturating_sub(1)),
            _ => me.zone_idx,
        };
        match self.zone {
            Zone::Variants => self.nav_variants(k),
            Zone::Grid => {
                let cols = self.geo.cols.max(1);
                let open = self.strip_for.and_then(|m| self.results.iter().position(|&x| x == m));
                let row = self.focus / cols;
                if let (Some(o), Some(sr)) = (open, self.geo.strip_row) {
                    // the open strip sits between its row and the next: down from its row, or up from the next, enters it
                    let enter_from_above = k == Key::Down && row == sr;
                    let enter_from_below = k == Key::Up && row == sr + 1;
                    if enter_from_above || enter_from_below {
                        let m = self.results[o];
                        self.focus = o;
                        self.zone = Zone::Variants;
                        self.style_focus = None;
                        self.zone_idx = if enter_from_below {
                            self.geo.swatches.last().map_or(self.variant_of(m), |x| x.0)
                        } else {
                            self.variant_of(m)
                        };
                        // from below, the Style row is the strip's bottom row
                        if enter_from_below && !self.geo.styles.is_empty() {
                            let item = self.style_row_item(m).unwrap_or(0);
                            self.style_focus = Some(self.current_style(m, item).unwrap_or(0).min(self.geo.styles.len() - 1));
                        }
                        self.scroll_to_focus();
                        return;
                    }
                }
                if k == Key::Up && self.focus < cols {
                    self.zone = if self.geo.wear.is_empty() { Zone::Toggles } else { Zone::Wear };
                    self.zone_idx = 0;
                } else {
                    self.move_focus(k);
                }
            }
            Zone::Wear => match k {
                Key::Up => (self.zone, self.zone_idx) = (Zone::Toggles, 0),
                Key::Down => self.zone = Zone::Grid,
                _ => self.zone_idx = in_row(self, self.geo.wear.len()),
            },
            Zone::Toggles => match k {
                Key::Up => (self.zone, self.zone_idx) = (Zone::Chips, self.chip_index()),
                Key::Down => (self.zone, self.zone_idx) = if self.geo.wear.is_empty() { (Zone::Grid, 0) } else { (Zone::Wear, 0) },
                _ => self.zone_idx = in_row(self, self.geo.toggles.len().max(1)),
            },
            Zone::Chips => match k {
                // the chips wrap onto rows: Up / Down go to the nearest chip on the row above / below, then leave
                Key::Up | Key::Down => {
                    let dir = if k == Key::Up { -1.0 } else { 1.0 };
                    let cur = self.geo.chips.iter().find(|(i, _)| *i == self.zone_idx).map(|(_, r)| *r);
                    let next = cur.and_then(|c| {
                        let row_y = self.geo.chips.iter().map(|(_, r)| r.y).filter(|y| (y - c.y) * dir > 1.0).min_by(|a, b| ((a - c.y) * dir).total_cmp(&((b - c.y) * dir)))?;
                        let cx = c.x + c.w / 2.0;
                        self.geo.chips.iter().filter(|(_, r)| (r.y - row_y).abs() < 1.0).min_by(|a, b| (a.1.x + a.1.w / 2.0 - cx).abs().total_cmp(&(b.1.x + b.1.w / 2.0 - cx).abs())).map(|(i, _)| *i)
                    });
                    match next {
                        Some(i) => self.zone_idx = i,
                        None if k == Key::Up => self.zone = Zone::Search,
                        None => (self.zone, self.zone_idx) = (Zone::Toggles, 0),
                    }
                }
                _ => {
                    self.zone_idx = in_row(self, self.cats.len() + 1);
                    self.reveal_chip_at(self.zone_idx);
                }
            },
            Zone::Search => match k {
                Key::Down => (self.zone, self.zone_idx) = (Zone::Chips, self.chip_index()),
                Key::Up => (self.zone, self.zone_idx) = (Zone::TopBar, 0),
                _ => {}
            },
            Zone::TopBar => match k {
                // `geo.btns` runs right to left
                Key::Left => self.zone_idx = (self.zone_idx + 1).min(self.geo.btns.len().saturating_sub(1)),
                Key::Right => self.zone_idx = self.zone_idx.saturating_sub(1),
                Key::Down => self.zone = Zone::Search,
                _ => {}
            },
        }
    }

    pub(super) fn reveal_chip_at(&mut self, _i: usize) {
        self.reveal_chip = true;
    }

    pub(super) fn top_bar_press(&mut self) {
        if let Some(b) = self.geo.btns.get(self.zone_idx).map(|b| b.0) {
            self.press_btn(b);
        }
    }

    /// A top bar button pressed (click or pad): it flashes, then does its action.
    pub(super) fn press_btn(&mut self, b: Btn) {
        self.btn_flash = Some((b, self.now));
        match b {
            Btn::Undo => self.do_undo(),
            Btn::Redo => self.do_redo(),
            Btn::Reset => self.do_reset(),
            Btn::Clean => self.do_clean(),
            Btn::Save => self.do_save(),
            Btn::Wear => self.do_wear(),
            Btn::RandomLook => self.random_look(),
            Btn::RandomCharacter => self.random_character(),
        }
    }

    pub(super) fn accept_focus(&mut self) {
        if self.area().is_some() {
            match self.zone {
                Zone::Grid => {
                    if let Some(&m) = self.results.get(self.focus) {
                        let single_no_styles = self.models[m].items.len() <= 1
                            && self.style_row_item(m).map_or(0, |it| self.styles_ref(it).len()) == 0;
                        // Unworn 1-version card (e.g. a Full Fursuit preset): A wears it directly instead of dumping
                        // controller users into the Zones / Colour picker. Once worn, A opens its Zones / Colour strip.
                        if single_no_styles && self.equipped_variant(m).is_none() {
                            let p = self.piece_for(m, None);
                            self.request_commit(p, m);
                        } else if self.opens_strip(m) {
                            // Open the variation / style strip without forcing wear of variation 0 so users can
                            // inspect or Combine any pattern variation without wiping out what they're wearing.
                            let v = self.variant_of(m);
                            self.open_strip(self.focus, false);
                            self.zone = Zone::Variants;
                            self.style_focus = None;
                            self.zones_focus = single_no_styles && self.card_zone_item(self.focus).is_some();
                            self.zone_idx = v;
                        } else if self.card_zone_item(self.focus).is_some() && self.equipped_variant(m).is_some() {
                            self.open_fur_colour_picker(self.focus);
                        } else {
                            let p = self.piece_for(m, None);
                            self.request_commit(p, m);
                        }
                    }
                }
                Zone::Variants if self.zones_focus => {
                    self.zones_focus = false;
                    self.zone = Zone::Grid;
                    self.open_fur_colour_picker(self.focus);
                }
                Zone::Variants if self.style_focus.is_some() => {
                    if let Some(&m) = self.results.get(self.focus) {
                        let k = self.style_focus.take().unwrap_or(0);
                        self.zone = Zone::Grid;
                        self.commit_style(m, k);
                    }
                }
                Zone::Variants => {
                    if let Some(&m) = self.results.get(self.focus) {
                        let v = self.zone_idx.min(self.models[m].items.len() - 1);
                        self.variant_sel.insert(m, v);
                        // A on the variation already worn opens its colour zones: the pad's way to the card's Zones
                        // button when the piece has several variations (owner 12-12: "Can't click zones with gamepad")
                        if self.equipped_variant(m) == Some(v) && self.card_zone_item(self.focus).is_some() {
                            self.zone = Zone::Grid;
                            self.open_fur_colour_picker(self.focus);
                            return;
                        }
                        let p = self.piece_for(m, Some(v));
                        self.zone = Zone::Grid;
                        self.request_commit(p, m);
                    }
                }
                Zone::Search => self.search_focus = true,
                Zone::TopBar => self.top_bar_press(),
                Zone::Chips => {
                    let i = self.zone_idx;
                    self.set_category(self.cats.get(i).map(|c| c.0.clone()));
                    // owner 12-10 (run 11): choosing a category goes straight to its first card, at the top
                    self.zone = Zone::Grid;
                    self.focus = 0;
                    self.scroll_target = 0.0;
                }
                Zone::Toggles => match self.zone_idx {
                    0 => {
                        self.fits_body = !self.fits_body;
                        self.invalidate();
                    }
                    1 => {
                        self.in_look = !self.in_look;
                        self.invalidate();
                    }
                    3 => {
                        self.show_unavailable = !self.show_unavailable;
                        self.invalidate();
                    }
                    _ => {
                        self.show_unnamed = !self.show_unnamed;
                        self.invalidate();
                    }
                },
                Zone::Wear => {
                    if let Some((p, _)) = self.geo.wear.get(self.zone_idx).copied() {
                        self.take_off(p);
                        self.zone_idx = self.zone_idx.saturating_sub(1);
                    }
                }
            }
        } else if self.tab == Tab::Character {
            self.ctl_activate(self.ctl_focus.unwrap_or(Ctl::ModToggle));
        } else if self.tab == Tab::Looks {
            match self.ctl_focus {
                Some(c) => self.ctl_activate(c),
                None => self.look_action(LookAct::Apply),
            }
        }
    }

    /// A click or A on a piece: keep it. If it is not yet shown the commit waits for it (a short while).
    pub(super) fn request_commit(&mut self, p: Piece, m: usize) {
        self.request_commit_styled(p, m, false)
    }

    /// As `request_commit`; `restyle`: a Style pill was chosen, so a piece already worn is kept in the new style
    /// instead of taken off.
    pub(super) fn request_commit_styled(&mut self, p: Piece, m: usize, restyle: bool) {
        if cac_core::wardrobe_reset::is_card(p.item) {
            self.reset_card(m);
            return;
        }
        if cac_core::outfits::is_placeholder(p.item) || models::is_unwearable_card(&self.models[m]) {
            let why = self.models[m].note.clone().unwrap_or_default();
            self.note(&format!("{}: {why}", self.models[m].name), Tone::Warn);
            return;
        }
        if self.unavailable.contains(&p.item) {
            self.note(cac_core::unavailable::NOTE, Tone::Warn);
            return;
        }
        if !self.fits(m) {
            self.note("Not compatible with this body", Tone::Warn);
            return;
        }
        if self.equipped_items().contains(&p.item) && !restyle {
            // keeping a piece you already wear takes it off (the way to remove what the strip has no room for)
            self.take_off(p);
            self.note("Taken off. Undo brings it back.", Tone::Neutral);
            return;
        }
        if Self::dye_tab(self.tab) {
            self.last_clothing_item = Some(p.item);
        }
        if self.kept.len() < 64 {
            self.kept.push((p.item, self.chosen_style(m, p.item)));
        }
        // worn at once on the card and the character; the host's base confirms it, a refusal reverts it
        self.wear_failed.retain(|f| f.0 != p.item);
        self.wear_pending.retain(|w| w.0 != p.item);
        self.wear_pending.push((p.item, self.now + 12000));
        self.drop_equipped_cache();
        self.wearing = true;
        self.worn_mark = false;
        self.unworn = true;
        self.wearing_name = Some((self.models[m].name.clone(), self.now + 2000));
        self.dirty = true;
        match &self.view.status {
            TryOnStatus::Previewing(q) if *q == p => {
                self.backend.send(TryOnInput::Commit);
            }
            _ => self.pending_click = Some((p, self.now + 8000)),
        }
    }

    /// A look control was used (click, or A on the focused one).
    pub(super) fn ctl_activate(&mut self, c: Ctl) {
        let on_now = self.controls.frame_work == crate::backend::FrameWork::On;
        if !matches!(c, Ctl::ClearOutfit) {
            self.confirm_clear_until = 0;
        }
        match c {
            Ctl::ModToggle => {
                let on = !self.controls.mod_on;
                self.backend.controls_mut().set_mod_on(on);
                let when = if on_now { "now" } else { "at the next load" };
                self.note(if on { format!("Wearing the chosen look, {when}") } else { format!("{} as the game has {}, {when}", self.who().0, self.who().2) }.as_str(), Tone::Good);
            }
            Ctl::LookPick(i) => {
                // a look shown on the menu's copy only is an unworn change: close asks Wear, and Wear puts it on
                if self.backend.controls_mut().set_look(i) {
                    self.unworn = true;
                    self.worn_mark = false;
                }
                self.note(&format!("Look {i} chosen{}", if on_now { "" } else { ", shown at the next load" }), Tone::Good);
            }
            Ctl::LookStepper => {
                let count = self.controls.look_count;
                if count > 0 {
                    let next = (self.controls.look + 1) % count;
                    if self.backend.controls_mut().set_look(next) {
                        self.unworn = true;
                        self.worn_mark = false;
                    }
                    self.note(&format!("Look {next} chosen{}", if on_now { "" } else { ", shown at the next load" }), Tone::Good);
                }
            }
            Ctl::Wardrobe(m) => {
                self.backend.controls_mut().set_wardrobe(m);
                let text = match m {
                    WardrobeMode::Off => "Swapped model: always keep chosen look".to_string(),
                    WardrobeMode::Auto => "Swapped model: keep through cutscenes, follow game changes".to_string(),
                    WardrobeMode::On => "Swapped model: game's clothes always win".to_string(),
                };
                self.note(&text, Tone::Good);
            }
            Ctl::SaveOutfit => match self.backend.controls_mut().save_outfit() {
                Ok(n) => self.note(&format!("Outfit saved ({n} pieces)"), Tone::Good),
                Err(e) => self.note(&e, Tone::Warn),
            },
            Ctl::PutOn => match self.backend.controls_mut().put_on_now() {
                Ok(()) => self.note("Putting your saved outfit on", Tone::Good),
                Err(e) => self.note(&e, Tone::Warn),
            },
            Ctl::Models => {
                self.set_model_browser_open(true);
            }
            Ctl::Studio => {
                self.set_studio_panel_open(true);
            }
            // A on a switch flips it; a value steps with Left / Right or its - and + buttons
            // A on the walking style goes back to the character's own walk
            Ctl::Walk => {
                cac_body_pure::walk::ui_own();
            }
            Ctl::Option(i) => {
                if matches!(cac_core::menu_settings::DEFS[i].kind, cac_core::menu_settings::Kind::Toggle) {
                    cac_core::menu_settings::ui_step(i, 1);
                }
            }
            Ctl::LookBtn(a) => {
                self.look_action(a);
            }
            Ctl::Target(c) => self.target_choose(c),
            Ctl::TargetAction(a) => self.target_action(a),
            Ctl::ClearOutfit => {
                if self.controls.saved_pieces == 0 {
                    self.note("No outfit is saved", Tone::Neutral);
                } else if self.now >= self.confirm_clear_until {
                    self.confirm_clear_until = self.now + 4000;
                    self.note("Press Clear outfit again to remove the saved outfit", Tone::Warn);
                } else {
                    self.confirm_clear_until = 0;
                    self.backend.controls_mut().clear_outfit();
                    self.note("Saved outfit cleared", Tone::Neutral);
                }
            }
        }
        self.controls = self.backend.controls();
    }

    pub(crate) fn confirming_clear(&self) -> bool {
        self.now < self.confirm_clear_until
    }

    /// Moves the controller focus between the look controls by their places on the screen.
    pub(super) fn ctl_nav(&mut self, k: Key) -> bool {
        if self.geo.ctl.is_empty() {
            return false;
        }
        let cur = self.ctl_focus.unwrap_or(self.geo.ctl[0].0);
        let Some(&(_, from)) = self.geo.ctl.iter().find(|(c, _)| *c == cur) else {
            self.ctl_focus = Some(self.geo.ctl[0].0);
            return true;
        };
        if self.ctl_focus.is_none() {
            self.ctl_focus = Some(cur);
            return true;
        }
        let (fx, fy) = (from.x + from.w / 2.0, from.y + from.h / 2.0);
        let mut best: Option<(f32, Ctl)> = None;
        for (c, r) in &self.geo.ctl {
            if *c == cur {
                continue;
            }
            let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
            // across: how far apart the two are sideways (0 when they overlap, so a full-width row under a narrow
            // button is straight below it), plus a tenth of the centre offset to break ties
            let gap = |a0: f32, a1: f32, b0: f32, b1: f32| (b0 - a1).max(a0 - b1).max(0.0);
            let side_x = gap(from.x, from.right(), r.x, r.right()) + (cx - fx).abs() * 0.1;
            let side_y = gap(from.y, from.bottom(), r.y, r.bottom()) + (cy - fy).abs() * 0.1;
            let (along, across) = match k {
                Key::Left => (fx - cx, side_y),
                Key::Right => (cx - fx, side_y),
                Key::Up => (fy - cy, side_x),
                Key::Down => (cy - fy, side_x),
                _ => continue,
            };
            if along <= 4.0 {
                continue;
            }
            let score = along + across * 2.0;
            if best.is_none_or(|b| score < b.0) {
                best = Some((score, *c));
            }
        }
        if let Some((_, c)) = best {
            self.ctl_focus = Some(c);
            true
        } else {
            false
        }
    }

    /// A wardrobe slot pressed: a free one asks to be pressed again, the second press asks the host to save the chosen
    /// saved look (else what is worn now) there. A slot in use is never written.
    fn ward_slot_press(&mut self, i: usize) {
        let state = match &self.ward_slots {
            Some(Ok(v)) => v.get(i).copied(),
            _ => None,
        };
        match state {
            Some(WardSlot::Free) => {}
            Some(WardSlot::Used(_)) => return self.note("That slot is not empty.", Tone::Warn),
            Some(WardSlot::Locked) => return self.note("The title is using that slot.", Tone::Warn),
            None => return,
        }
        if self.ward_confirm != Some(i) {
            self.ward_confirm = Some(i);
            self.note(&format!("Press slot {} again to save here", i + 1), Tone::Warn);
            return;
        }
        self.ward_confirm = None;
        let (name, look) = self.saved.get(self.look_sel).cloned().unwrap_or_else(|| {
            let look = self.capture_live_appearance().unwrap_or_else(|| self.view.committed.clone());
            (String::new(), look)
        });
        self.ward_save_asked = Some((i, name, look));
        self.note("Saving to the wardrobe", Tone::Neutral);
    }

    pub(super) fn look_action(&mut self, a: LookAct) {
        #[cfg(feature = "testkit")]
        if a == LookAct::PhotoSpot {
            self.photo_spot_asked = true;
            self.note("Saving this spot as the photo spot", Tone::Neutral);
            return;
        }
        if a == LookAct::Export {
            // the chosen saved look, else what is worn now
            let pick = self.saved.get(self.look_sel).cloned().unwrap_or_else(|| {
                let name = if self.look_name.trim().is_empty() { next_look_name(&self.saved) } else { self.look_name.clone() };
                let look = self.capture_live_appearance().unwrap_or_else(|| self.view.committed.clone());
                (name, look)
            });
            self.note(&format!("Exporting {}", pick.0), Tone::Neutral);
            self.export_asked = Some(pick);
            return;
        }
        if a == LookAct::BugReport {
            self.bug_report_asked = true;
            return;
        }
        if matches!(a, LookAct::MoveUp | LookAct::MoveDown) {
            self.confirm_delete = None;
            if let Some(j) = super::helpers::move_entry(&mut self.saved, self.look_sel, a == LookAct::MoveUp) {
                self.look_sel = j;
                self.mark_saved_dirty(self.body);
                self.dirty = true;
            }
            return;
        }
        if a == LookAct::Spawn {
            self.confirm_delete = None;
            match self.saved.get(self.look_sel) {
                Some((_, look)) if look.model.is_some() => self.spawn_asked = Some(look.clone()),
                Some(_) => self.note("This look has no person to spawn", Tone::Warn),
                None => {}
            }
            return;
        }
        if a == LookAct::Rename {
            self.confirm_delete = None;
            match self.saved.get(self.look_sel) {
                Some((name, _)) => self.rename = Some(name.clone()),
                None => {}
            }
            self.dirty = true;
            return;
        }
        if a == LookAct::DressTarget {
            self.confirm_delete = None;
            match self.saved.get(self.look_sel) {
                Some((_, look)) if !look.outfit.pieces().is_empty() => self.dress_asked = Some(look.clone()),
                Some(_) => self.note("This look has no outfit", Tone::Warn),
                None => {}
            }
            return;
        }
        if a == LookAct::Wardrobe {
            self.ward_open = !self.ward_open;
            self.ward_confirm = None;
            if self.ward_open {
                self.ward_slots = None;
                self.ward_read_asked = true;
            }
            return;
        }
        if let LookAct::WardSlot(i) = a {
            self.ward_slot_press(i);
            return;
        }
        if a == LookAct::Import {
            self.import_asked = true;
            self.note("Reading the shared characters", Tone::Neutral);
            return;
        }
        if a == LookAct::New {
            self.confirm_delete = None;
            self.do_save_new();
            return;
        }
        if a == LookAct::FullReset {
            self.confirm_delete = None;
            self.full_reset_look();
            return;
        }
        if a == LookAct::Overwrite {
            self.confirm_delete = None;
            self.do_overwrite_selected();
            return;
        }
        let Some((name, look)) = self.saved.get(self.look_sel).cloned() else { return };
        match a {
            LookAct::Apply => {
                // a saved NPC's person is for Spawn; wearing the look never changes the lead's model
                let mut look = look;
                look.model = None;
                self.full_reset = false;
                self.set_look(look.clone(), true);
                self.wear_state_reset();
                self.unworn = true;
                self.wearing = true;
                self.worn_mark = false;
                self.applied_look = Some(look.clone());
                self.saved_host_baseline = Some(look.outfit.pieces().to_vec());
                self.baseline = Some(look);
                self.look_name = name;
                self.dirty = true;
                self.note("Look applied", Tone::Good);
            }
            LookAct::Delete => {
                if self.confirm_delete != Some(self.look_sel) {
                    self.confirm_delete = Some(self.look_sel);
                    self.note("Press Delete again to remove this look", Tone::Warn);
                } else {
                    self.confirm_delete = None;
                    let (gone, _) = self.saved.remove(self.look_sel);
                    if gone == self.look_name {
                        // the worn look no longer has a saved copy: the "Saved" chip must not say it has
                        self.baseline = None;
                        self.saved_host_baseline = None;
                    }
                    self.look_sel = self.look_sel.min(self.saved.len().saturating_sub(1));
                    self.mark_saved_dirty(self.body);
                    self.dirty = true;
                    self.note("Look deleted", Tone::Neutral);
                }
            }
            #[cfg(feature = "testkit")]
            LookAct::PhotoSpot => {}
            LookAct::New | LookAct::Overwrite | LookAct::Export | LookAct::Import | LookAct::BugReport | LookAct::MoveUp | LookAct::MoveDown | LookAct::Spawn | LookAct::Rename | LookAct::DressTarget | LookAct::Wardrobe | LookAct::WardSlot(_) | LookAct::FullReset => {}
        }
    }

    /// Full reset: the outfit the loaded save gave the character becomes the draft as Apply makes a saved look one. The
    /// character changes only on Wear (owner 12-20), which also puts body, face, skin, eyes and hair colour back to the
    /// character's own (the host, `take_full_reset`): "Not worn" leaves everything as it was.
    pub(super) fn full_reset_look(&mut self) {
        let Some(pieces) = self.save_look.clone() else {
            self.note("Load a save to use Full reset", Tone::Warn);
            return;
        };
        let mut look = Appearance::new();
        look.outfit = cac_core::Outfit::from_pieces(pieces);
        self.set_look(look.clone(), true);
        self.wear_state_reset();
        self.wearing = true;
        self.applied_look = Some(look);
        self.saved_host_baseline = None;
        self.baseline = None;
        self.full_reset = true;
        self.dirty = true;
        self.note("Your character's own look: Wear puts it on", Tone::Good);
    }

    pub(super) fn click(&mut self) {
        let hit = self.hit;
        if hit != Hit::Search && hit != Hit::SearchX {
            self.search_focus = false;
        }
        match hit {
            Hit::Tab(i) => self.set_tab(TABS[i].0),
            Hit::Cam(a) => self.camera_action(a),
            Hit::Btn(b) => self.press_btn(b),
            Hit::Search => self.search_focus = true,
            Hit::ChipScroll(d) => {
                let max = (self.geo.chips_total_w - self.geo.chips_clip.w).max(0.0);
                self.chip_scroll = (self.chip_scroll + d as f32 * self.geo.chips_clip.w * 0.7).clamp(0.0, max);
            }
            Hit::Chip(i) if i >= self.cats.len() => {
                self.zone = Zone::Grid;
                self.set_category(None);
                if self.garment_dye_open {
                    self.select_garment_dye_for_context();
                }
            }
            Hit::Chip(i) => {
                let c = self.cats.get(i).map(|c| c.0.clone());
                self.set_category(c);
                self.zone = Zone::Grid;
                self.focus = 0;
                self.scroll_target = 0.0;
                if self.garment_dye_open {
                    self.select_garment_dye_for_context();
                }
            }
            Hit::Toggle(0) => {
                self.fits_body = !self.fits_body;
                self.invalidate();
            }
            Hit::Toggle(1) => {
                self.in_look = !self.in_look;
                self.invalidate();
            }
            Hit::Toggle(3) => {
                self.show_unavailable = !self.show_unavailable;
                self.invalidate();
            }
            Hit::Toggle(_) => {
                self.show_unnamed = !self.show_unnamed;
                self.invalidate();
            }
            Hit::Wear(p) => self.take_off(p),
            Hit::WearMore => {
                // only the chip rows change: the scroll and the open strip stay
                self.wear_all = !self.wear_all;
            }
            Hit::Card(i) => {
                if let Some(&m) = self.results.get(i) {
                    if self.opens_strip(m) && self.strip_for != Some(m) {
                        // First click on a card with variations (or wear styles) opens its strip without forcing
                        // wear so users can pick or Combine any variation without replacing worn pieces.
                        // A second click while the strip is already open wears the currently displayed variation.
                        self.open_strip(i, false);
                    } else {
                        self.focus = i;
                        let p = self.piece_for(m, None);
                        self.request_commit(p, m);
                    }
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
            Hit::CardZones(i) => {
                if self.tab == Tab::Accessories {
                    if let Some(&m) = self.results.get(i) {
                        let p = self.piece_for(m, None);
                        if !self.equipped_items().contains(&p.item) {
                            self.request_commit(p, m);
                        }
                        let title = self.models[m].name.clone();
                        self.grillz_color.open_for(m, &title);
                        self.dirty = true;
                    }
                } else {
                    self.open_fur_colour_picker(i);
                }
            }
            Hit::Style(k) => {
                if let Some(m) = self.strip_for {
                    self.commit_style(m, k);
                }
            }
            Hit::StripZones => {
                if let Some(idx) = self.strip_for.and_then(|m| self.results.iter().position(|&x| x == m)) {
                    self.open_fur_colour_picker(idx);
                }
            }
            Hit::Look(i) => {
                self.look_sel = i.min(self.saved.len().min(LOOKS_SHOWN).saturating_sub(1));
                self.confirm_delete = None;
            }
            Hit::LookBtn(a) => self.look_action(a),
            Hit::Ctl(Ctl::Option(i)) => {
                self.ctl_focus = Some(Ctl::Option(i));
                let at = self.mouse_px.map(|(x, y)| (x / self.scale, y / self.scale));
                let row = self.geo.ctl.iter().find(|(c, _)| *c == Ctl::Option(i)).map(|(_, r)| *r);
                if let (Some((x, y)), Some(r)) = (at, row) {
                    if let Some(d) = crate::settings_panel::click_step(r, i, x, y) {
                        cac_core::menu_settings::ui_step(i, d);
                    }
                }
                self.dirty = true;
            }
            Hit::Ctl(Ctl::Walk) => {
                self.ctl_focus = Some(Ctl::Walk);
                let at = self.mouse_px.map(|(x, y)| (x / self.scale, y / self.scale));
                let row = self.geo.ctl.iter().find(|(c, _)| *c == Ctl::Walk).map(|(_, r)| *r);
                if let (Some((x, y)), Some(r)) = (at, row) {
                    if let Some(d) = crate::settings_panel::stepper_click(r, x, y) {
                        cac_body_pure::walk::ui_step(d);
                    }
                }
                self.dirty = true;
            }
            Hit::Ctl(Ctl::LookStepper) => {
                self.ctl_focus = Some(Ctl::LookStepper);
                let at = self.mouse_px.map(|(x, y)| (x / self.scale, y / self.scale));
                let row = self.geo.ctl.iter().find(|(c, _)| *c == Ctl::LookStepper).map(|(_, r)| *r);
                let n = self.controls.look_count;
                if let (Some((x, y)), Some(r)) = (at, row) {
                    if n > 0 {
                        if let Some(d) = crate::settings_panel::stepper_click(r, x, y) {
                            let cur = self.controls.look.min(n - 1);
                            let next = if d < 0 { (cur + n - 1) % n } else { (cur + 1) % n };
                            self.ctl_activate(Ctl::LookPick(next));
                            return;
                        }
                    }
                }
                self.dirty = true;
            }
            Hit::Ctl(c) => self.ctl_activate(c),
            Hit::GarmentDyeBtn => {
                self.garment_dye_open = !self.garment_dye_open;
                self.search_focus = false;
                if self.garment_dye_open {
                    self.select_garment_dye_for_context();
                }
                self.dirty = true;
            }
            Hit::SearchX => {
                self.search.clear();
                self.search_focus = true;
                self.invalidate();
            }
            Hit::ClearSearch => {
                self.search.clear();
                self.in_look = false;
                self.category = None;
                // the filter toggles too, or the empty state would not clear
                self.fits_body = false;
                self.show_unnamed = false; // back to its default (unnamed pieces stay a choice)
                self.show_unavailable = true;
                self.invalidate();
            }
            _ => {}
        }
    }

    /// The piece the pointer or focus is on, as the session should see it.
    pub(super) fn target_piece(&self) -> Option<Piece> {
        if self.fur_colour_shown() {
            return self.fur_colour.open_model().and_then(|m| (m < self.models.len()).then(|| self.piece_for(m, None)));
        }
        if self.grillz_color_shown() {
            return self.grillz_color.open_model().and_then(|m| (m < self.models.len()).then(|| self.piece_for(m, None)));
        }
        if self.device == Device::Mouse && self.hover_hold.is_some() {
            // the layout moved under a still pointer: keep the current trial until the pointer moves
            return self.sent;
        }
        match (self.device, self.hit) {
            (Device::Mouse, Hit::Card(i)) | (Device::Mouse, Hit::CardZones(i)) => self.results.get(i).map(|&m| self.piece_for(m, None)),
            (Device::Mouse, Hit::CardChip(i, v)) => self.results.get(i).map(|&m| self.piece_for(m, Some(v))),
            (Device::Mouse, Hit::Swatch(v)) => self.strip_for.map(|m| self.piece_for(m, Some(v))),
            (Device::Mouse, Hit::Style(k)) => self.strip_for.and_then(|m| self.style_piece(m, k)),
            (Device::Pad, _) if self.area().is_some() && !self.search_focus && self.zone == Zone::Variants && self.style_focus.is_some() => {
                self.results.get(self.focus).and_then(|&m| self.style_piece(m, self.style_focus.unwrap_or(0)))
            }
            (Device::Pad, _) if self.area().is_some() && !self.search_focus && self.zone == Zone::Variants => {
                self.results.get(self.focus).map(|&m| self.piece_for(m, Some(self.zone_idx)))
            }
            (Device::Pad, _) if self.area().is_some() && !self.search_focus && self.zone == Zone::Grid && self.pad_grid_armed => {
                self.results.get(self.focus).map(|&m| self.piece_for(m, None))
            }
            _ => None,
        }
    }

    pub(super) fn step_try_on(&mut self) {
        // while the model browser covers the dock the wardrobe is frozen: nothing is started, ended or discarded
        if self.mb_open {
            return;
        }
        // the strip stays open (click or A opened it) until it is closed, another card's opens, or its card leaves the
        // results
        if self.strip_for.is_some_and(|m| !self.opens_strip(m) || !self.results.contains(&m)) {
            self.strip_for = None;
            if self.zone == Zone::Variants {
                self.zone = Zone::Grid;
            }
        }
        // an item the game does not load is never previewed (villain-wear-unavailable.tsv): its card says why instead
        let raw_target = self.target_piece();
        let unloaded = raw_target.is_some_and(|p| self.unavailable.contains(&p.item));
        let unwearable_note = raw_target.and_then(|p| self.model_of_piece(p)).filter(|&m| models::is_unwearable_card(&self.models[m])).and_then(|m| self.models[m].note.clone());
        let target = raw_target.filter(|p| !cac_core::outfits::is_placeholder(p.item) && !cac_core::wardrobe_reset::is_card(p.item) && !self.unavailable.contains(&p.item) && self.model_of_piece(*p).is_some_and(|m| !models::is_unwearable_card(&self.models[m]) && self.fits(m)));
        let why = if let Some(n) = unwearable_note.as_deref() { n } else if unloaded { cac_core::unavailable::NOTE } else { "Not compatible with this body" };
        if raw_target.is_some_and(|p| !cac_core::outfits::is_placeholder(p.item) && !cac_core::wardrobe_reset::is_card(p.item)) && target.is_none() && self.note.as_ref().is_none_or(|n| n.0 != why) {
            self.note(why, Tone::Warn);
        }
        // owner 12-13: a mouse hover previews only after resting HOVER_DWELL_MS on the same piece (sweeping across
        // cards starts nothing); a click, the pad and leaving go at once
        if self.hover_dwell_ms > 0 && self.device == Device::Mouse && target.is_some() && target != self.sent && self.pending_click.is_none_or(|(p, _)| Some(p) != target) {
            match self.hover_dwell {
                Some((p, since)) if Some(p) == target => {
                    if self.now < since + self.hover_dwell_ms {
                        return;
                    }
                }
                _ => {
                    self.hover_dwell = target.map(|p| (p, self.now));
                    return;
                }
            }
        } else {
            // no rest is under way (on the previewed piece, off every card, the pad): a later arrival starts a new one
            self.hover_dwell = None;
        }
        if target != self.sent {
            match target {
                Some(p) => {
                    // the wear style chosen for it goes first (the host hands it to the game with the pick)
                    let chosen = match self.hit {
                        Hit::Style(_) if self.device == Device::Mouse => Some(p.pack),
                        _ if self.device == Device::Pad && self.zone == Zone::Variants && self.style_focus.is_some() => Some(p.pack),
                        _ => self.chosen_style_of_item(p.item),
                    };
                    self.backend.style_hint(p.item, chosen);
                    self.backend.send(TryOnInput::Hover(p))
                }
                None => {
                    // leaving a card for the colour strip or empty panel space keeps the trial; leaving the browser ends it
                    if !matches!(self.hit, Hit::Swatch(_) | Hit::Style(_) | Hit::Strip) || self.sent.is_none() {
                        self.backend.send(TryOnInput::HoverEnd);
                    } else {
                        return;
                    }
                }
            }
            self.sent = target;
        }
        self.resolve_wear();
        // a click that arrived before its preview was ready commits as soon as it is
        if let Some((p, deadline)) = self.pending_click {
            match &self.view.status {
                TryOnStatus::Previewing(q) | TryOnStatus::Loading(q) if *q == p => {
                    self.backend.send(TryOnInput::Commit);
                    self.pending_click = None;
                }
                TryOnStatus::Failed(q) if *q == p => self.pending_click = None,
                _ if self.now >= deadline => self.pending_click = None,
                _ => {}
            }
        }
        // the visible page is what the session may load ahead
        // (compared piece by piece: the list is only built when the page changed)
        let mut visible = self.geo.cards.iter().filter_map(|(i, _)| self.results.get(*i)).map(|&m| self.piece_for(m, None));
        let same = self.last_page.iter().all(|p| visible.next() == Some(*p)) && visible.next().is_none();
        if !same {
            let page: Vec<Piece> = self.geo.cards.iter().filter_map(|(i, _)| self.results.get(*i)).map(|&m| self.piece_for(m, None)).collect();
            self.backend.send(TryOnInput::Page(page.clone()));
            self.last_page = page;
        }
    }

    /// Whether the save button should look available.
    pub(crate) fn can_save(&self) -> bool {
        if let Some(worn) = &self.host_worn {
            return !worn.is_empty();
        }
        self.view.safe_to_save && !matches!(self.view.status, TryOnStatus::Faulted)
    }

    pub(crate) fn can_reset(&self) -> bool {
        self.host_worn.is_some() || self.wore_this_session || self.changed()
    }

    pub(crate) fn is_current_look(&self, look: &Appearance) -> bool {
        if let Some(pairs) = &self.host_pairs {
            let live: HashSet<Piece> = pairs.iter().copied().collect();
            let saved: HashSet<Piece> = look.outfit.pieces().iter().copied().collect();
            if live.is_empty() || live != saved {
                return false;
            }
            if let Some(base) = &self.baseline {
                return base == look && !self.changed();
            }
            return true;
        }
        self.baseline.as_ref() == Some(look) && !self.changed()
    }

    pub(crate) fn changed(&self) -> bool {
        if let Some(pairs) = &self.host_pairs {
            if let Some(base) = &self.saved_host_baseline {
                let live: HashSet<Piece> = pairs.iter().copied().collect();
                let saved: HashSet<Piece> = base.iter().copied().collect();
                return live != saved;
            }
            return self.unworn || self.wore_this_session;
        }
        // the host's character (keeps on the preview copy, a Wear on the player) can differ from the start while the
        // interface's own look does not: Reset always works then (owner 12-10 run 12: "should always work")
        if self.host_worn.is_some() || self.wore_this_session {
            return true;
        }
        match &self.baseline {
            Some(b) => *b != self.view.committed,
            None => self.view.committed != self.start,
        }
    }

    pub(crate) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub(crate) fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}
