use super::*;

impl App {
    /// Tabs whose cards can be dyed: clothing and headwear (owner 12-17).
    pub(super) fn dye_tab(t: Tab) -> bool {
        matches!(t, Tab::Clothing | Tab::Headwear)
    }

    /// The wardrobe item the Garment Studio bases a garment on: the piece last chosen on Clothing or Headwear.
    pub(crate) fn garment_base(&self) -> Option<cac_core::garment_studio::Base> {
        let id = self.last_clothing_item?;
        let it = self.backend.catalog().get(id)?;
        Some(cac_core::garment_studio::Base { item: id, name: it.name.clone(), category: it.category.clone(), gender: it.gender })
    }

    /// Locks Garment Dye to the card the user is on: its worn item, or else the piece last put on from
    /// this tab. Nothing else is ever dyed from the panel (owner 12-17).
    pub(super) fn select_garment_dye_for_context(&mut self) {
        let worn = self.equipped_items();
        let focused = self.results.get(self.focus).and_then(|&m| self.models.get(m)).and_then(|m| m.items.iter().copied().find(|i| worn.contains(i)));
        let target = focused.or(self.last_clothing_item.filter(|i| worn.contains(i)));
        {
            let mut g = cac_body_pure::garment_rgb::lock();
            for p in &mut g.pieces {
                if p.label.starts_with("Piece #") {
                    if let Some(m) = self.models.iter().find(|m| m.items.contains(&p.item)) {
                        p.label = m.name.clone();
                    }
                }
            }
        }
        self.garment_dye.set_target(target);
    }

    pub(crate) fn grillz_color_shown(&self) -> bool {
        self.tab == Tab::Accessories && self.grillz_color.is_open()
    }

    pub fn addon_panel_shown(&self) -> Option<usize> {
        if self.tab != Tab::Addon {
            return None;
        }
        let chip = self.category.as_deref()?;
        cac_body_pure::addon_panel::find_by_chip(chip)
    }

    pub(crate) fn tab_label(tab: Tab, fallback: &str) -> String {
        if tab == Tab::Addon {
            cac_core::addon::tab_label().unwrap_or_else(|| fallback.to_string())
        } else {
            fallback.to_string()
        }
    }

    /// True while the Fur tab's zone colourway picker panel is open over the card grid.
    pub fn fur_colour_shown(&self) -> bool {
        self.tab == Tab::Fur && self.fur_colour.open_item().is_some()
    }

    /// The item id open in the Fur zone colourway picker, if any.
    pub fn fur_colour_open_item(&self) -> Option<u32> {
        self.fur_colour_shown().then(|| self.fur_colour.open_item()).flatten()
    }

    pub fn fur_colour_panel(&self) -> &crate::fur_colour_panel::FurColourPanel {
        &self.fur_colour
    }

    /// True when the full-suit colour picker is toggled into Mask-only mode (signals overlay to frame the Face camera).
    pub fn fur_colour_mask_only(&self) -> bool {
        self.fur_colour_shown() && self.fur_colour.suit_mask_only()
    }

    /// The Fur item id whose zone colourway picker can open for result card `idx`.
    /// Returns Some for 3-zone palette items, per-part RGB material masks (`c69879c5`/`f253ef95`),
    /// and Fox/Cat whole-suit presets (`PRESET_FOX`/`PRESET_CAT`).
    pub(crate) fn card_zone_item(&self, idx: usize) -> Option<u32> {
        let &m = self.results.get(idx)?;
        let model = &self.models[m];
        if model.note.is_some() {
            return None;
        }
        if self.tab == Tab::Accessories {
            const RECOLORABLE_GRILLZ: [u32; 4] = [0x3B36_7C8F, 0x9CB0_EAB2, 0x5E8B_3D38, 0x11E6_C54D];
            return (model.category == "Grills"
                && crate::grillz_color_panel::enabled()
                && RECOLORABLE_GRILLZ.contains(&model.items[0]))
                .then(|| model.items[0]);
        }
        if self.tab != Tab::Fur {
            return None;
        }
        let item = model.items[self.variant_of(m).min(model.items.len() - 1)];
        if !self.fur.contains(&item) {
            return None;
        }
        if cac_core::mat_override::editable(item) || cac_core::mat_override::preset_of(item).is_some() {
            return Some(item);
        }
        if self.fur_palettes.is_empty() {
            return None;
        }
        // only items a palette really lists (baked 0xfcef23e3 items have none: bug C1, no Zones pill)
        self.fur_palettes.palette_owned_by_item(item)?;
        Some(item)
    }

    /// Opens the Fur zone colourway picker for result card `idx`.
    pub fn open_fur_colour_picker(&mut self, idx: usize) -> bool {
        let Some(item) = self.card_zone_item(idx) else { return false };
        let m = self.results[idx];
        let name = self.models[m].name.clone();
        let initial_rgb = build_fur_picker_view(&self.fur_palettes, &self.colourways, &self.mat_overrides, self.colourway_lead, item, false)
            .and_then(|pv| pv.zones.first().map(|z| z.rgb))
            .unwrap_or([214, 96, 19]);
        self.fur_colour.open(m, item, name, initial_rgb);
        self.focus = idx;
        self.strip_for = None;
        self.search_focus = false;
        self.dirty = true;
        true
    }

    /// Closes the Fur zone colourway picker, returning to the Fur card grid.
    pub fn close_fur_colour_picker(&mut self) {
        if self.fur_colour.open_item().is_some() {
            self.fur_colour.close();
            self.dirty = true;
        }
    }

    pub(crate) fn fur_picker_view(&self, item: u32) -> Option<crate::fur_colour_panel::PickerView<'_>> {
        build_fur_picker_view(&self.fur_palettes, &self.colourways, &self.mat_overrides, self.colourway_lead, item, self.fur_colour.suit_mask_only())
    }

    pub(super) fn apply_fur_colour_action(&mut self, act: crate::fur_colour_panel::Action) {
        use crate::fur_colour_panel::Action;
        match act {
            Action::None => {}
            Action::Close => self.close_fur_colour_picker(),
            Action::ToggleMaskOnly => {
                if let Some(item) = self.fur_colour_open_item() {
                    let next = !self.fur_colour.suit_mask_only();
                    let rgb = build_fur_picker_view(&self.fur_palettes, &self.colourways, &self.mat_overrides, self.colourway_lead, item, next)
                        .and_then(|pv| pv.zones.first().map(|z| z.rgb))
                        .unwrap_or([214, 96, 19]);
                    self.fur_colour.toggle_suit_mask_only(rgb);
                    self.dirty = true;
                }
            }
            Action::CycleEyeStyle { item } => {
                let target = cac_core::mat_override::preset_of(item).map_or(item, |p| p.mask);
                if cac_core::mat_override::supports_eye_style(target) {
                    let cur = self.mat_overrides.eye_style(target);
                    let next = if cur >= 3 { 1 } else { cur + 1 };
                    if self.mat_overrides.set_eye_style(target, next) {
                        self.mat_overrides_dirty = true;
                        let name = match next {
                            2 => "Heart",
                            3 => "Round",
                            _ => "Star",
                        };
                        self.note(&format!("Mask eyes: {name}"), Tone::Neutral);
                    }
                }
            }
            Action::PickRow { item, zone, palette, row } => {
                let preset = cac_core::mat_override::preset_of(item);
                let mid = self.fur_palettes.by_hash(palette).and_then(|p| p.rows.iter().find(|r| r.row == row)).map(|r| r.mid);
                if let Some(preset) = preset.filter(|_| self.fur_colour.suit_mask_only()) {
                    self.pick_zone_swatch(preset.mask, zone, palette, row);
                } else if let (Some(preset), Some(rgb), Some(lead)) = (preset, mid, self.colourway_lead) {
                    // a swatch on the whole suit dyes every piece and the mask alike, as a wheel colour does
                    if cac_core::mat_override::apply_suit_zone_rgb(
                        &self.fur_palettes,
                        &mut self.colourways,
                        &mut self.mat_overrides,
                        lead,
                        preset,
                        zone as usize,
                        rgb,
                    ) {
                        self.colourways_dirty = true;
                        self.mat_overrides_dirty = true;
                        self.note(&format!("{} zone {} synced", preset.name, zone + 1), Tone::Neutral);
                    }
                } else {
                    self.pick_zone_swatch(item, zone, palette, row);
                }
            }
            Action::PickColour { item, zone, rgb } => {
                if cac_core::mat_override::editable(item) {
                    if self.mat_overrides.set(item, zone, Some(rgb)) {
                        self.mat_overrides_dirty = true;
                        self.note("Mask RGB updated (painted eyes kept intact)", Tone::Neutral);
                    }
                } else if let Some(preset) = cac_core::mat_override::preset_of(item) {
                    if self.fur_colour.suit_mask_only() {
                        if cac_core::mat_override::editable(preset.mask) {
                            if self.mat_overrides.set(preset.mask, zone, Some(rgb)) {
                                self.mat_overrides_dirty = true;
                                self.note("Mask RGB updated (painted eyes kept intact)", Tone::Neutral);
                            }
                        } else {
                            self.pick_zone_colour(preset.mask, zone, rgb);
                        }
                    } else if let Some(lead) = self.colourway_lead {
                        if cac_core::mat_override::apply_suit_zone_rgb(
                            &self.fur_palettes,
                            &mut self.colourways,
                            &mut self.mat_overrides,
                            lead,
                            preset,
                            zone as usize,
                            rgb,
                        ) {
                            self.colourways_dirty = true;
                            self.mat_overrides_dirty = true;
                            self.note(&format!("{} zone {} synced", preset.name, zone + 1), Tone::Neutral);
                        }
                    } else {
                        self.no_colourway_lead();
                    }
                } else {
                    self.pick_zone_colour(item, zone, rgb);
                }
            }
            Action::Reset { item } => {
                if cac_core::mat_override::editable(item) {
                    if self.mat_overrides.clear_item(item) {
                        self.mat_overrides_dirty = true;
                        self.note("Mask RGB reset to default", Tone::Neutral);
                    }
                } else if let Some(preset) = cac_core::mat_override::preset_of(item) {
                    if self.fur_colour.suit_mask_only() {
                        if cac_core::mat_override::editable(preset.mask) {
                            if self.mat_overrides.clear_item(preset.mask) {
                                self.mat_overrides_dirty = true;
                                self.note("Mask RGB reset to default", Tone::Neutral);
                            }
                        } else if self.clear_colourway(preset.mask) {
                            self.note("Mask zone colours reset", Tone::Neutral);
                        }
                    } else {
                        let mut changed = self.mat_overrides.clear_item(preset.mask);
                        if let Some(lead) = self.colourway_lead {
                            if self.colourways.set(lead, preset.mask, None) {
                                self.colourways_dirty = true;
                                changed = true;
                            }
                            if cac_core::mat_override::clear_preset_colours(&mut self.colourways, lead, preset) {
                                self.colourways_dirty = true;
                                changed = true;
                            }
                            for &zi in preset.zone_items {
                                // nothing saved: the set's defaults (Cat gloves in the suit's rows, `preset_piece_default`) apply when worn
                                if self.colourways.set(lead, zi, None) {
                                    self.colourways_dirty = true;
                                    changed = true;
                                }
                            }
                        }
                        if changed {
                            self.mat_overrides_dirty = true;
                            self.note(&format!("{} reset to default", preset.name), Tone::Neutral);
                        }
                    }
                } else if self.clear_colourway(item) {
                    if let Some(lead) = self.colourway_lead {
                        self.note(
                            &format!("Zone colours reset for {}", if lead == cac_core::colourway::Lead::Jason { "Jason" } else { "Lucia" }),
                            Tone::Neutral,
                        );
                    }
                }
            }
        }
    }

    /// Wear: asks first (the player's outfit changes). The card opens with Wear focused, so A wears and B cancels.
    pub(super) fn do_wear(&mut self) {
        if self.wear_confirm.is_none() {
            self.wear_confirm = Some(ConfirmButton::Apply);
            self.search_focus = false;
        }
    }

    pub(super) fn answer_wear(&mut self, b: ConfirmButton) {
        self.wear_confirm = None;
        let closing = std::mem::take(&mut self.wear_on_close);
        if closing {
            self.close_ready = true; // Wear or Just exit: either way the menu closes after
        }
        if b == ConfirmButton::Apply {
            self.model_tried = false;
            self.wear_asked = true;
            self.wear_outfit = self.unworn;
            self.unworn = false;
            // what is worn now is where Reset goes back to (owner 12-17)
            self.start = self.view.committed.clone();
            // the kept hair colour goes on the lead's own ped (a colour tried and not kept yet is kept first)
            let lead = cac_body_pure::haircol::lock().edit_lead;
            if let Some(l) = lead {
                cac_body_pure::haircol::ui_keep();
                cac_body_pure::haircol::commit_wear(l);
            }
            cac_body_pure::garment_rgb::lock().trials = Some(true);
            self.worn_mark = true;
            self.note("Wearing this look on your character...", Tone::Active);
        } else {
            cac_body_pure::haircol::ui_drop_trial();
            cac_body_pure::garment_rgb::lock().trials = Some(false);
            // the menu closes without it: a Full reset not worn is not the next Wear's
            self.full_reset &= !closing;
            self.note("Not worn. Your character is unchanged.", Tone::Neutral);
        }
    }

    /// This frame's input while the Wear card is shown: only the card hears it (A / Enter answer the focused button,
    /// B / Esc / right click cancel, arrows and LB / RB move the focus, a click on a button answers it).
    pub(super) fn handle_wear_confirm_input(&mut self, input: &Input) {
        for k in &input.keys {
            let Some(f) = self.wear_confirm else { return };
            match k {
                Key::Left | Key::Right | Key::Up | Key::Down | Key::TabNext | Key::TabPrev => {
                    self.device = Device::Pad;
                    self.wear_confirm = Some(if f == ConfirmButton::Apply { ConfirmButton::Keep } else { ConfirmButton::Apply });
                }
                Key::Accept => self.answer_wear(f),
                Key::Back if self.wear_on_close => self.cancel_close(),
                Key::Back => self.answer_wear(ConfirmButton::Keep),
                _ => {}
            }
        }
        if self.wear_confirm.is_none() {
            return;
        }
        if input.right_click {
            if self.wear_on_close {
                self.cancel_close();
            } else {
                self.answer_wear(ConfirmButton::Keep);
            }
        } else if input.click {
            if let Some((x, y)) = input.mouse.map(|(x, y)| (x / self.scale, y / self.scale)) {
                if let Some(b) = model_confirm::hit(&self.wear_confirm_layout(), x, y) {
                    self.answer_wear(b);
                }
            }
        }
    }

    /// The host's close key: true when the menu may close now. With unworn changes it opens the Wear card in its
    /// close form (Wear / Just exit) and returns false; the host then closes on [`App::take_close`]. A second press
    /// while that card is up closes without wearing.
    pub fn request_close(&mut self) -> bool {
        if self.wear_on_close {
            self.wear_on_close = false;
            self.wear_confirm = None;
            return true;
        }
        if self.mb_confirm.is_some() {
            return false;
        }
        let unworn = self.unworn || self.model_tried || body_face_unworn();
        if !unworn || self.wear_confirm.is_some() {
            return !unworn || self.wear_confirm.is_none();
        }
        self.wear_on_close = true;
        self.wear_confirm = Some(ConfirmButton::Apply);
        self.search_focus = false;
        self.dirty = true;
        false
    }

    /// True once after the menu closed with a Random character model never worn: the host puts back the model the
    /// menu was opened with.
    pub fn take_model_revert(&mut self) -> bool {
        std::mem::take(&mut self.model_revert)
    }

    /// Reset: a Random character not worn is dropped here; the host puts back the character of the last Wear.
    pub fn drop_model_trial(&mut self) -> bool {
        std::mem::take(&mut self.model_tried) | std::mem::take(&mut self.model_revert)
    }

    /// True once after the close card was answered and any Wear it asked for was taken by the host.
    pub fn take_close(&mut self) -> bool {
        if self.close_ready && !self.wear_asked {
            self.close_ready = false;
            return true;
        }
        false
    }

    /// Whether the open Wear card is the one a close asked for (its buttons read Wear / Just exit).
    pub fn wear_card_for_close(&self) -> bool {
        self.wear_on_close
    }

    pub(super) fn cancel_close(&mut self) {
        self.wear_on_close = false;
        self.wear_confirm = None;
    }

    pub(super) fn do_undo(&mut self) {
        if let Some(prev) = self.undo.pop() {
            self.look_actions.push(Btn::Undo);
            self.wear_state_reset();
            self.redo.push(self.view.committed.clone());
            self.last_committed = prev.clone();
            self.backend.set_committed(prev);
            self.variant_sel.clear();
            self.style_sel.clear();
            self.dirty = true;
            // the look changed under the pointer: whatever it rests on is tried on again (a click there keeps it)
            self.sent = None;
        } else {
            self.note("Nothing to undo", Tone::Neutral);
        }
    }

    pub(super) fn do_redo(&mut self) {
        if let Some(next) = self.redo.pop() {
            self.look_actions.push(Btn::Redo);
            self.wear_state_reset();
            self.undo.push(self.view.committed.clone());
            self.last_committed = next.clone();
            self.backend.set_committed(next);
            self.variant_sel.clear();
            self.style_sel.clear();
            self.dirty = true;
            // the look changed under the pointer: whatever it rests on is tried on again (a click there keeps it)
            self.sent = None;
        } else {
            self.note("Nothing to redo", Tone::Neutral);
        }
    }

    pub(super) fn capture_live_appearance(&self) -> Option<Appearance> {
        let pairs = self.host_pairs.as_ref()?;
        let mut look = Appearance::new();
        look.outfit = cac_core::Outfit::from_pieces(pairs.iter().copied());
        {
            let b = cac_body_pure::shared::lock();
            if b.enabled {
                if let Some(sz) = b.ov.size {
                    look.set_body_size(sz);
                }
                for &(id, val) in &b.ov.ctl {
                    look.set_slider(id, val);
                }
            }
        }
        {
            let f = cac_body_pure::face::lock();
            if f.enabled {
                for (i, ctl) in cac_body_pure::face::FACE_CTLS.iter().enumerate() {
                    let v = f.values.0[i];
                    if v != 0.0 && v.is_finite() {
                        look.face_sliders.push((ctl.key.to_string(), v));
                    }
                }
            }
        }
        {
            let e = cac_body_pure::eyes::lock();
            if e.enabled {
                look.eye_rgb = e.rgb;
            }
        }
        {
            let hc = cac_body_pure::haircol::lock();
            if hc.enabled {
                if let Some(spec) = hc.shown() {
                    for line in cac_body_pure::haircol::to_lines(&spec).lines() {
                        if let Some(rest) = line.strip_prefix("haircol ") {
                            look.hair_col.push(rest.to_string());
                        }
                    }
                }
            }
        }
        if let Some(lead) = self.colourway_lead.or_else(|| cac_core::colourway::Lead::of_body(self.body)) {
            let worn: Vec<u32> = look.outfit.pieces().iter().map(|p| p.item).collect();
            look.colourways =
                self.colourways.of_lead(lead).into_iter().filter(|(i, _)| cac_core::mat_override::colour_key_worn(&worn, *i)).collect();
        }
        look.mat_overrides = self.mat_overrides.entries().collect();
        Some(look)
    }

    pub(super) fn capture_save_target(&mut self) -> Option<(Appearance, bool)> {
        if let Some(look) = self.capture_live_appearance() {
            if look.outfit.is_empty() {
                self.note("Nothing worn to save", Tone::Warn);
                return None;
            }
            return Some((look, true));
        }
        match self.backend.try_save() {
            Ok(look) => Some((look, false)),
            Err(w) => {
                let why = match w {
                    cac_core::SaveWait::NotReady => "Not yet: your character is being put back to your look",
                    cac_core::SaveWait::Mismatch => "Not yet: checking your character against your look",
                    cac_core::SaveWait::Faulted => "Saving is off after an error",
                };
                self.note(why, Tone::Warn);
                None
            }
        }
    }

    pub(super) fn save_into_new_slot(&mut self, look: Appearance, hosted: bool, force_new: bool) {
        if !force_new {
            if let Some(i) = self.saved.iter().position(|(n, l)| *n == self.look_name && *l == look) {
                let name = self.saved[i].0.clone();
                self.look_sel = i;
                self.baseline = Some(look);
                if hosted {
                    self.saved_host_baseline = self.host_pairs.clone();
                }
                self.dirty = true;
                if self.saved_unwritten.contains(&self.body) {
                    self.mark_saved_dirty(self.body); // its file was not written: once more
                }
                self.note(&format!("Already saved as {name}"), Tone::Neutral);
                return;
            }
        }
        if self.saved.len() >= MAX_LOOKS_PER_LEAD {
            self.note(&format!("All {MAX_LOOKS_PER_LEAD} look slots are full — overwrite or delete one in Looks"), Tone::Warn);
            return;
        }
        let name = if self.look_name.trim().is_empty() || self.saved.iter().any(|(n, _)| *n == self.look_name) {
            next_look_name(&self.saved)
        } else {
            self.look_name.clone()
        };
        self.saved.push((name.clone(), look.clone()));
        self.look_name = name.clone();
        self.look_sel = self.saved.len() - 1;
        self.baseline = Some(look);
        if hosted {
            self.saved_host_baseline = self.host_pairs.clone();
        }
        self.mark_saved_dirty(self.body);
        self.dirty = true;
        self.note(&format!("Saved as {name} ({}/{MAX_LOOKS_PER_LEAD})", self.saved.len()), Tone::Good);
    }

    pub(super) fn do_save(&mut self) {
        if let Some((look, hosted)) = self.capture_save_target() {
            self.save_into_new_slot(look, hosted, false);
        }
    }

    pub(super) fn do_save_new(&mut self) {
        if self.saved.len() >= MAX_LOOKS_PER_LEAD {
            self.note(&format!("All {MAX_LOOKS_PER_LEAD} look slots are full — overwrite or delete one first"), Tone::Warn);
            return;
        }
        if let Some((look, hosted)) = self.capture_save_target() {
            self.save_into_new_slot(look, hosted, true);
        }
    }

    pub(super) fn do_overwrite_selected(&mut self) {
        let Some((name, _)) = self.saved.get(self.look_sel).cloned() else { return };
        if let Some((look, hosted)) = self.capture_save_target() {
            self.saved[self.look_sel].1 = look.clone();
            self.look_name = name.clone();
            self.baseline = Some(look);
            if hosted {
                self.saved_host_baseline = self.host_pairs.clone();
            }
            self.mark_saved_dirty(self.body);
            self.dirty = true;
            self.note(&format!("Updated {name}"), Tone::Good);
        }
    }

    pub(super) fn do_reset(&mut self) {
        let start = self.start.clone();
        // the copy goes back to the outfit it started with whatever happened (owner 2026-12-10)
        self.look_actions.push(Btn::Reset);
        self.wear_state_reset();
        // the hair colour and garment dyes tried since (Random's) go too (owner 12-17: the hair stayed after Reset)
        cac_body_pure::haircol::ui_drop_trial();
        cac_body_pure::garment_rgb::lock().trials = Some(false);
        if self.view.committed != start {
            self.set_look(start, true);
        }
        self.note("Back to how you started", Tone::Neutral);
    }

    pub(super) fn do_clean(&mut self) {
        self.pending_clean = true;
        self.note("Cleaned character", Tone::Good);
    }

    pub(super) fn take_off(&mut self, p: Piece) {
        self.wear_state_reset();
        // the host's character (the preview copy) takes it off too (owner 12-10 run 12: "why isn't there a remove")
        if self.host_worn.is_some() && self.removed.len() < 64 {
            self.removed.push(p.item);
        }
        let mut look = self.view.committed.clone();
        look.outfit.take_off(p.item);
        // the piece worn may be the fur twin of the card clicked
        if let Some(t) = cac_core::fur::twin(p.item) {
            if self.host_worn.as_ref().is_some_and(|w| w.contains(&t)) && self.removed.len() < 64 {
                self.removed.push(t);
            }
            look.outfit.take_off(t);
        }
        self.set_look(look, true);
    }
}
