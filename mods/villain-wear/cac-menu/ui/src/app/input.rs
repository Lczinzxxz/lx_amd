use super::*;

/// The longest name typed in Rename (the card shows about this many).
const MAX_LOOK_NAME: usize = 40;

impl App {
    fn handle_rename_input(&mut self, input: &Input) {
        self.dirty = true;
        let Some(buf) = self.rename.as_mut() else { return };
        for ch in input.typed.chars().filter(|c| !c.is_control()) {
            if buf.chars().count() < MAX_LOOK_NAME {
                buf.push(ch);
            }
        }
        let mut done = None;
        for k in &input.keys {
            match k {
                Key::Backspace => {
                    buf.pop();
                }
                Key::Accept => done = Some(true),
                Key::Back => done = Some(false),
                _ => {}
            }
        }
        if input.click {
            done = Some(false);
        }
        match done {
            Some(true) => self.finish_rename(),
            Some(false) => self.rename = None,
            None => {}
        }
    }

    /// Enter in Rename: the typed name becomes the chosen look's name (kept unique among the others).
    fn finish_rename(&mut self) {
        let Some(new) = self.rename.take() else { return };
        let new = new.trim().to_string();
        let i = self.look_sel;
        if new.is_empty() || i >= self.saved.len() || self.saved[i].0 == new {
            return;
        }
        let others: Vec<(String, Appearance)> = self.saved.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, e)| e.clone()).collect();
        let name = super::helpers::unique_name(&new, &others);
        if self.look_name == self.saved[i].0 {
            self.look_name = name.clone();
        }
        self.saved[i].0 = name.clone();
        self.mark_saved_dirty(self.body);
        self.note(&format!("Renamed to {name}"), Tone::Good);
    }

    pub(super) fn handle_input(&mut self, input: &Input, w: f32, _h: f32) {
        let _ = w;
        // a click or a menu key elsewhere ends the wait for a new key (the key itself never comes here)
        if input.click || !input.keys.is_empty() {
            cac_core::hotkey_cfg::with_live(|l| l.cancel());
        }
        // the Wear confirm card owns all input while shown (it is drawn over everything, the model browser too)
        if self.wear_confirm.is_some() {
            self.handle_wear_confirm_input(input);
            return;
        }
        // the Create NPC / Play as NPC confirm card, the same way
        if self.target_confirm.is_some() {
            self.handle_target_confirm_input(input);
            return;
        }
        // the open model browser owns the keys, text, wheel and pointer of this frame (the wardrobe behind it gets none)
        if self.mb_open {
            self.handle_model_browser_input(input);
            return;
        }
        // Rename types the new name of the chosen saved look: Enter keeps it, Esc drops it, a click elsewhere drops it
        if self.rename.is_some() {
            self.handle_rename_input(input);
            return;
        }
        // the same for a body preset's name on the Body tab
        if self.body_sliders.typing() {
            if self.tab == Tab::Body && !self.panel_open {
                self.body_sliders.type_name(&input.typed, &input.keys, input.click);
                self.dirty = true;
                return;
            }
            self.body_sliders.stop_typing();
        }
        // typed text goes to the search box
        if self.search_focus {
            let before = self.search.clone();
            for ch in input.typed.chars().filter(|c| !c.is_control()) {
                if self.search.chars().count() < 40 {
                    self.search.push(ch);
                }
            }
            if input.keys.contains(&Key::Backspace) {
                self.search.pop();
            }
            if self.search != before {
                self.invalidate();
                self.focus = 0;
            }
        }
        for k in &input.keys {
            if self.route_studio_key(*k) {
                continue;
            }
            // the search box is typing: the editing keys (Home, Delete, [ ] \ |, Tab) are not wardrobe commands now
            if self.search_focus && !matches!(k, Key::Accept | Key::Back | Key::Backspace | Key::Down | Key::Search | Key::Categories) {
                continue;
            }
            // The rail (owner 12-17, as in Menyoo): Tab / LB / RB and then Up / Down move a highlight along the tabs;
            // Enter / A opens it, B / Esc drops it, any other key drops it and goes on to the open tab.
            if matches!(k, Key::TabNext | Key::TabPrev) {
                self.device = Device::Pad;
                self.rail_pick = Some(self.step_tab(self.rail_pick.unwrap_or(self.tab), if *k == Key::TabNext { 1 } else { -1 }));
                self.dirty = true;
                continue;
            }
            if let Some(t) = self.rail_pick {
                match k {
                    Key::Up | Key::Down => {
                        self.rail_pick = Some(self.step_tab(t, if *k == Key::Down { 1 } else { -1 }));
                        self.dirty = true;
                        continue;
                    }
                    Key::Accept => {
                        self.rail_pick = None;
                        self.set_tab(t);
                        self.dirty = true;
                        continue;
                    }
                    Key::Back => {
                        self.rail_pick = None;
                        self.dirty = true;
                        continue;
                    }
                    _ => {
                        self.rail_pick = None;
                        self.dirty = true;
                    }
                }
            }
            // Body sliders (pad / keyboard): the widget takes the direction keys and A on its screen
            // slider tabs (Body, Face, Eyes, Settings, Character): Up from the first row reaches the top bar (owner 12-16)
            if self.area().is_none() && !self.panel_open && !self.search_focus {
                if self.zone == Zone::TopBar && matches!(k, Key::Up | Key::Down | Key::Left | Key::Right | Key::Accept | Key::Back) {
                    self.device = Device::Pad;
                    match k {
                        Key::Left => self.zone_idx = (self.zone_idx + 1).min(self.geo.btns.len().saturating_sub(1)),
                        Key::Right => self.zone_idx = self.zone_idx.saturating_sub(1),
                        Key::Down | Key::Back => self.zone = Zone::Grid,
                        Key::Accept => self.top_bar_press(),
                        _ => {}
                    }
                    self.dirty = true;
                    continue;
                }
                let top = match self.tab {
                    Tab::Body => self.body_sliders.at_top(),
                    Tab::Skin => self.skin_sliders.at_top(),
                    Tab::Face => self.face_sliders.at_top(),
                    Tab::Eyes => self.eye_sliders.at_top(),
                    Tab::Settings => self.settings.at_top(),
                    Tab::Voice => self.voice.at_top(),
                    // WHO YOU EDIT sits at the top of Character, so Up from it reaches the TopBar
                    Tab::Character => self.ctl_focus.is_none_or(|c| matches!(c, Ctl::Target(_))),
                    _ => false,
                };
                if *k == Key::Up && top {
                    self.device = Device::Pad;
                    (self.zone, self.zone_idx) = (Zone::TopBar, 0);
                    self.dirty = true;
                    continue;
                }
            }
            if self.tab == Tab::Body && !self.panel_open && !self.search_focus && crate::body_panel::enabled() && matches!(k, Key::Up | Key::Down | Key::Left | Key::Right | Key::Accept) {
                self.device = Device::Pad;
                if self.body_sliders.key(self.geo.grid, *k) {
                    self.dirty = true;
                    continue;
                }
            }
            if self.tab == Tab::Skin && !self.panel_open && !self.search_focus && crate::body_panel::skin_enabled() && matches!(k, Key::Up | Key::Down | Key::Left | Key::Right | Key::Accept) {
                self.device = Device::Pad;
                if self.skin_sliders.key(self.geo.grid, *k) {
                    self.dirty = true;
                    continue;
                }
            }
            // Face sliders (pad / keyboard), as the Body sliders
            if self.hair_colour_shown() && !self.panel_open && !self.search_focus && matches!(k, Key::Up | Key::Down | Key::Left | Key::Right | Key::Accept | Key::Reset | Key::VarPrev | Key::VarNext) {
                self.device = Device::Pad;
                if self.hair_colour.key(*k) {
                    self.dirty = true;
                    continue;
                }
            }
            if self.garment_dye_shown() && !self.panel_open && !self.search_focus && matches!(k, Key::Up | Key::Down | Key::Left | Key::Right | Key::Accept | Key::Reset | Key::Back) {
                self.device = Device::Pad;
                if *k == Key::Back {
                    self.garment_dye_open = false;
                    self.dirty = true;
                    continue;
                }
                if self.garment_dye.key(*k) {
                    self.dirty = true;
                    continue;
                }
            }
            if self.grillz_color_shown() && !self.panel_open && !self.search_focus && matches!(k, Key::Up | Key::Down | Key::Left | Key::Right | Key::Accept | Key::Reset | Key::Back) {
                self.device = Device::Pad;
                if self.grillz_color.key(*k) {
                    self.dirty = true;
                    continue;
                }
            }
            if let Some(idx) = self.addon_panel_shown() {
                if !self.panel_open && !self.search_focus && matches!(k, Key::Up | Key::Down | Key::Left | Key::Right | Key::Accept | Key::Reset) {
                    self.device = Device::Pad;
                    if self.addon_panel.key(idx, *k) {
                        self.dirty = true;
                        continue;
                    }
                }
            }
            // Fur zone colourway picker (pad / keyboard)
            if let Some(item) = (!self.panel_open && !self.search_focus).then(|| self.fur_colour_open_item()).flatten() {
                if matches!(k, Key::Up | Key::Down | Key::Left | Key::Right | Key::Accept | Key::Back | Key::Reset | Key::VarPrev | Key::VarNext | Key::CatPrev | Key::CatNext) {
                    if !matches!(k, Key::Back) {
                        self.device = Device::Pad;
                    }
                    let act = build_fur_picker_view(&self.fur_palettes, &self.colourways, &self.mat_overrides, self.colourway_lead, item, self.fur_colour.suit_mask_only())
                        .and_then(|pv| self.fur_colour.key(self.geo.grid, &pv, *k));
                    if let Some(act) = act {
                        self.apply_fur_colour_action(act);
                        self.dirty = true;
                        continue;
                    }
                }
            }
            if self.tab == Tab::Face && !self.panel_open && !self.search_focus && crate::face_panel::enabled() && matches!(k, Key::Up | Key::Down | Key::Left | Key::Right | Key::Accept) {
                self.device = Device::Pad;
                if self.face_sliders.key(self.geo.grid, *k) {
                    self.dirty = true;
                    continue;
                }
            }
            // Eyes: the colour works without the face sliders, so this tab takes the pad keys always
            if self.tab == Tab::Eyes && !self.panel_open && !self.search_focus && matches!(k, Key::Up | Key::Down | Key::Left | Key::Right | Key::Accept) {
                self.device = Device::Pad;
                if self.eye_sliders.key(self.geo.grid, *k) {
                    self.dirty = true;
                    continue;
                }
            }
            // Settings (pad / keyboard): Up / Down a row, Left / Right step, A flips a toggle
            if self.tab == Tab::Settings && !self.panel_open && !self.search_focus && matches!(k, Key::Up | Key::Down | Key::Left | Key::Right | Key::Accept) {
                self.device = Device::Pad;
                if self.settings.key(self.geo.grid, *k) {
                    self.dirty = true;
                    continue;
                }
            }
            // Garment Studio (pad / keyboard): Up / Down a file or Make, A picks or makes
            if self.tab == Tab::Garment && !self.panel_open && !self.search_focus && matches!(k, Key::Up | Key::Down | Key::Accept) {
                self.device = Device::Pad;
                let base = self.garment_base();
                let ctx = crate::garment_panel::Ctx { base: base.as_ref(), body: self.body };
                if self.garment.key(self.geo.grid, *k, &ctx) {
                    self.dirty = true;
                    continue;
                }
            }
            // Voice pack switcher (pad / keyboard): Up / Down / Accept
            if self.tab == Tab::Voice && !self.panel_open && !self.search_focus && matches!(k, Key::Up | Key::Down | Key::Accept) {
                self.device = Device::Pad;
                if self.voice.key(self.geo.grid, *k) {
                    self.dirty = true;
                    continue;
                }
            }
            // Animations (pad / keyboard): directions, A, Y favourite, X stop, B stops first while one plays
            if self.tab == Tab::Animations && !self.panel_open && !self.search_focus && matches!(k, Key::Up | Key::Down | Key::Left | Key::Right | Key::Accept | Key::Redo | Key::Undo | Key::Back | Key::CatPrev | Key::CatNext) {
                if !matches!(k, Key::Back) {
                    self.device = Device::Pad;
                }
                if self.anims.key(self.geo.grid, *k) {
                    self.dirty = true;
                    continue;
                }
            }
            match k {
                Key::Search if self.area().is_some() => self.search_focus = true,
                Key::Undo => self.do_undo(),
                Key::Redo => self.do_redo(),
                Key::Save => self.do_save(),
                Key::Wear => self.do_wear(),
                Key::CatNext => self.step_category(1),
                Key::CatPrev => self.step_category(-1),
                Key::Back => self.back(),
                Key::Reset if self.press_reset_card(cac_core::wardrobe_reset::Card::Default) => {}
                Key::Reset => self.do_reset(),
                Key::ClearKind => {
                    if !self.press_reset_card(cac_core::wardrobe_reset::Card::None) {
                        self.note("Choose a category first: Del takes everything of it off", Tone::Neutral);
                    }
                }
                Key::Categories if self.area().is_some() => {
                    self.search_focus = false;
                    if self.zone == Zone::Chips {
                        self.zone = Zone::Grid;
                    } else {
                        self.zone = Zone::Chips;
                        self.zone_idx = self.chip_index();
                        self.reveal_chip_at(self.zone_idx);
                    }
                }
                Key::Fits if self.area().is_some() => {
                    self.fits_body = !self.fits_body;
                    self.invalidate();
                }
                Key::Accept => {
                    if self.search_focus {
                        self.search_focus = false;
                    } else {
                        self.accept_focus();
                    }
                }
                Key::Down if self.search_focus => {
                    self.search_focus = false;
                    self.zone = Zone::Chips;
                    self.zone_idx = self.chip_index();
                }
                Key::Up | Key::Down | Key::Left | Key::Right if !self.search_focus => self.nav(*k),
                Key::VarNext | Key::VarPrev => self.step_variant(if *k == Key::VarNext { 1 } else { -1 }),
                _ => {}
            }
        }
        // compare
        let held = input.compare_held && !self.search_focus;
        if held != self.compare_state() {
            self.backend.send(if held { TryOnInput::PeekDown } else { TryOnInput::PeekUp });
            self.peeking = held;
        }
        // the grid's scrollbar: press on it and drag (owner 2026-12-10); a press on the track jumps there
        if !input.mouse_down {
            self.sb_drag = None;
        }
        if let (Some((_, py)), false) = (input.mouse.map(|(x, y)| (x / self.scale, y / self.scale)), self.panel_open) {
            let max = self.max_scroll();
            let g = &self.geo;
            let track = Rect::new(g.grid.right() + 6.0, g.grid.y, 12.0, g.grid.h);
            let th = (g.grid.h / g.content_h.max(1.0) * track.h).max(36.0);
            let ty = track.y + (self.scroll / max.max(1.0)).clamp(0.0, 1.0) * (track.h - th);
            if self.sb_drag.is_none() && input.click && max > 0.0 {
                let px = input.mouse.map_or(-1.0, |p| p.0 / self.scale);
                // the whole gutter between the cards and the panel's edge (owner 12-12: "I STILL can't grab and drag
                // the scroll bar"; the clicks logged never reached the old 6-unit bar at the canvas edge)
                if px >= g.grid.right() && px <= g.panel.right() + 20.0 && py >= track.y && py <= track.bottom() {
                    self.sb_drag = Some(if py >= ty && py <= ty + th { py - ty } else { th / 2.0 });
                }
            }
            if let Some(grab) = self.sb_drag {
                let span = (track.h - th).max(1.0);
                let s = ((py - grab - track.y) / span).clamp(0.0, 1.0) * max;
                self.scroll_floor = 0.0;
                self.scroll_target = s;
                self.scroll = s;
                if self.area().is_some() && self.hover_hold.is_none() {
                    self.hold_hover();
                }
            }
        }
        // Body sliders (body_shape = on): the widget takes the pointer on its screen, drag and wheel included
        let mut body_used = false;
        if self.tab == Tab::Body && !self.panel_open && crate::body_panel::enabled() {
            let m = input.mouse.map(|(x, y)| (x / self.scale, y / self.scale));
            body_used = self.body_sliders.update(self.geo.grid, m, input.mouse_down, input.click, input.wheel);
            if body_used {
                self.dirty = true;
            }
        }
        if self.tab == Tab::Skin && !self.panel_open && crate::body_panel::skin_enabled() {
            let m = input.mouse.map(|(x, y)| (x / self.scale, y / self.scale));
            body_used = self.skin_sliders.update(self.geo.grid, m, input.mouse_down, input.click, input.wheel);
            if body_used {
                self.dirty = true;
            }
        }
        if self.hair_colour_shown() && !self.panel_open {
            let m = input.mouse.map(|(x, y)| (x / self.scale, y / self.scale));
            body_used = self.hair_colour.update(self.geo.grid, &self.fur_palettes, m, input.mouse_down, input.click, input.wheel);
        }
        if self.garment_dye_shown() && !self.panel_open {
            let m = input.mouse.map(|(x, y)| (x / self.scale, y / self.scale));
            body_used = self.garment_dye.update(self.geo.grid, m, input.mouse_down, input.click);
            if body_used {
                self.dirty = true;
            }
        }
        if self.grillz_color_shown() && !self.panel_open {
            let m = input.mouse.map(|(x, y)| (x / self.scale, y / self.scale));
            body_used = self.grillz_color.update(self.geo.grid, m, input.mouse_down, input.click);
            if body_used {
                self.dirty = true;
            }
        }
        if let Some(idx) = self.addon_panel_shown() {
            if !self.panel_open {
                let m = input.mouse.map(|(x, y)| (x / self.scale, y / self.scale));
                body_used = self.addon_panel.update(idx, self.geo.grid, m, input.mouse_down, input.click);
                if body_used {
                    self.dirty = true;
                }
            }
        }
        if let Some(item) = (!self.panel_open).then(|| self.fur_colour_open_item()).flatten() {
            let m = input.mouse.map(|(x, y)| (x / self.scale, y / self.scale));
            if let Some((used, act)) = build_fur_picker_view(&self.fur_palettes, &self.colourways, &self.mat_overrides, self.colourway_lead, item, self.fur_colour.suit_mask_only())
                .map(|pv| self.fur_colour.update(self.geo.grid, &pv, m, input.mouse_down, input.click, input.wheel))
            {
                body_used = used;
                if act != crate::fur_colour_panel::Action::None {
                    self.apply_fur_colour_action(act);
                    self.dirty = true;
                }
            }
        }
        if self.tab == Tab::Face && !self.panel_open && crate::face_panel::enabled() {
            let m = input.mouse.map(|(x, y)| (x / self.scale, y / self.scale));
            body_used = self.face_sliders.update(self.geo.grid, m, input.mouse_down, input.click, input.wheel);
            if body_used {
                self.dirty = true;
            }
        }
        if self.tab == Tab::Eyes && !self.panel_open {
            let m = input.mouse.map(|(x, y)| (x / self.scale, y / self.scale));
            body_used = self.eye_sliders.update(self.geo.grid, m, input.mouse_down, input.click, input.wheel);
            if body_used {
                self.dirty = true;
            }
        } else {
            // off the Eyes page no swatch is hovered, and the pad's preview there is over
            self.eye_sliders.release_preview();
        }
        if self.tab == Tab::Settings && !self.panel_open {
            let m = input.mouse.map(|(x, y)| (x / self.scale, y / self.scale));
            body_used = self.settings.update(self.geo.grid, m, input.click, input.wheel);
            if body_used {
                self.dirty = true;
            }
        }
        if self.tab == Tab::Garment && !self.panel_open {
            let m = input.mouse.map(|(x, y)| (x / self.scale, y / self.scale));
            let base = self.garment_base();
            let ctx = crate::garment_panel::Ctx { base: base.as_ref(), body: self.body };
            body_used = self.garment.update(self.geo.grid, m, input.click, input.wheel, &ctx);
            if body_used {
                self.dirty = true;
            }
        }
        self.wear_made_garment();
        if self.tab == Tab::Voice && !self.panel_open {
            let m = input.mouse.map(|(x, y)| (x / self.scale, y / self.scale));
            body_used = self.voice.update(self.geo.grid, m, input.click, input.wheel);
            if body_used {
                self.dirty = true;
            }
        }
        if self.tab == Tab::Animations && !self.panel_open {
            let m = input.mouse.map(|(x, y)| (x / self.scale, y / self.scale));
            body_used = self.anims.update(self.geo.grid, m, input.click, input.wheel);
            if body_used {
                self.dirty = true;
            }
        }
        // wheel
        if body_used {
            // used by the Body sliders
        } else if input.wheel != 0.0 && self.panel_open && matches!(self.hit, Hit::StudioPanel) {
            self.panel.borrow_mut().scroll_by(input.wheel * 120.0);
        } else if input.wheel != 0.0 && !self.panel_open && !self.over_live_stage(input.mouse) {
            // (while the studio panel is open the wardrobe grid is hidden behind the dock and takes no wheel)
            if matches!(self.hit, Hit::Chip(_)) || self.geo.chips_clip.contains(input.mouse.map_or(-1.0, |p| p.0 / self.scale), input.mouse.map_or(-1.0, |p| p.1 / self.scale)) {
                let max = (self.geo.chips_total_w - self.geo.chips_clip.w).max(0.0);
                self.chip_scroll = (self.chip_scroll + input.wheel * 120.0).clamp(0.0, max);
            } else {
                // the user scrolls: any slack above the top glides away
                self.scroll_floor = 0.0;
                self.scroll_target = (self.scroll_target + input.wheel * 120.0).clamp(0.0, self.max_scroll());
                // cards slide under the still pointer: none of them is tried on until the pointer moves
                if self.area().is_some() && self.hover_hold.is_none() {
                    self.hold_hover();
                }
            }
        }
        if input.right_click {
            if self.panel_open {
                // the wardrobe behind the dock is hidden: a right click is the panel's Back, never `back()`, which
                // would discard a try-on preview
                self.panel_back();
            } else {
                self.back();
            }
        }
        if input.click && !body_used {
            if self.panel_open && matches!(self.hit, Hit::StudioPanel) {
                self.search_focus = false;
                self.panel_click(input.mouse);
            } else {
                if self.focus_target == FocusTarget::Panel {
                    self.set_focus_target(FocusTarget::Browser);
                }
                self.click();
            }
        }
    }

    pub(super) fn compare_state(&self) -> bool {
        self.peeking
    }

    pub(super) fn back(&mut self) {
        // B / Esc on the search box clears its text first (owner 2026-12-10: with no working Backspace a search
        // could not be undone from the pad), then leaves it
        if (self.search_focus || (self.zone == Zone::Search && self.area().is_some())) && !self.search.is_empty() {
            self.search.clear();
            self.invalidate();
            return;
        }
        if self.search_focus {
            self.search_focus = false;
            return;
        }
        // Back never lets a keep that is still waiting for its piece to load land later
        self.pending_click = None;
        // an open Fur zone colourway picker closes first
        if self.fur_colour_shown() {
            self.close_fur_colour_picker();
            return;
        }
        // an open strip closes first (the trial stays: closing is not reverting)
        // owner 2026-12-10: B steps out one level at a time: the variation swatches, then up to the category bar
        // ("All", "Shirts" ...), then up to the top bar's Save look
        if self.strip_for.is_some() && self.area().is_some() && matches!(self.zone, Zone::Grid | Zone::Variants) {
            self.close_strip();
            self.zone = Zone::Grid;
            return;
        }
        if self.area().is_some() {
            match self.zone {
                Zone::Grid | Zone::Variants | Zone::Toggles | Zone::Wear | Zone::Search => {
                    (self.zone, self.zone_idx) = (Zone::Chips, self.chip_index());
                    self.reveal_chip_at(self.zone_idx);
                    return;
                }
                Zone::Chips => {
                    (self.zone, self.zone_idx) = (Zone::TopBar, 0);
                    return;
                }
                Zone::TopBar => {}
            }
        }
        if self.tab == Tab::Looks && self.ctl_focus.is_some() {
            self.ctl_focus = None;
            return;
        }
        if self.view.preview.is_some() || !matches!(self.view.status, TryOnStatus::Idle) {
            self.backend.send(TryOnInput::Discard);
            self.pending_click = None;
        }
    }

    /// The shown tab `d` steps from `from` on the rail (hidden tabs are stepped over, the ends wrap).
    pub(super) fn step_tab(&self, from: Tab, d: i32) -> Tab {
        let i = TABS.iter().position(|t| t.0 == from).unwrap() as i32;
        let n = TABS.len() as i32;
        (1..=n).map(|k| TABS[((i + d.signum() * k).rem_euclid(n)) as usize].0).find(|t| self.tab_shown(*t)).unwrap_or(from)
    }

    /// Whether a tab is on the rail: every tab, except Addon unless an add-on is loaded, enabled, and passes its gate.
    pub fn tab_shown(&self, t: Tab) -> bool {
        match t {
            Tab::Addon => self.addon_visible(),
            Tab::Skin => crate::body_panel::skin_enabled() || self.tab == Tab::Skin,
            Tab::Garment => cac_core::garment_studio::enabled() || self.tab == Tab::Garment,
            Tab::Voice => cac_core::voice::available() || self.tab == Tab::Voice,
            Tab::Fur => !self.fur.is_empty() && cac_core::menu_settings::snapshot().0.on(cac_core::menu_settings::SHOW_FUR_TAB),
            _ => true,
        }
    }

    /// The Fur tab's items (villain-wear-furry.tsv, sorted or not); empty = no Fur tab.
    /// Hairstyles and facial hair fit both bodies while the host's hair remesh pack is loaded (12-19: catalog-male hairs
    /// were hidden from Lucia, and refused when picked, though the pack retargets them).
    pub fn set_cross_body_hair(&mut self, on: bool) {
        if on != self.cross_body_hair {
            self.cross_body_hair = on;
            self.refresh();
        }
    }

    /// Items wearable on a body through a live twin for it (`add_items`); the grid rebuilds when a set changes.
    pub fn set_cross_fit(&mut self, male: &[u32], female: &[u32]) {
        let sets: [HashSet<u32>; 2] = [male.iter().copied().collect(), female.iter().copied().collect()];
        if sets != self.cross_fit {
            self.cross_fit = sets;
            self.refresh();
        }
    }

    /// Fur items with no female version yet; the grid rebuilds when the set changes.
    pub fn set_fur_no_female(&mut self, items: &[u32]) {
        let set: HashSet<u32> = items.iter().copied().collect();
        if set != self.fur_no_female {
            self.fur_no_female = set;
            self.refresh();
        }
    }

    pub fn set_fur(&mut self, items: Vec<u32>) {
        let mut set: HashSet<u32> = items.into_iter().collect();
        if !set.is_empty() {
            for p in cac_core::mat_override::SUIT_PRESETS {
                set.insert(p.id);
                if !self.models.iter().any(|m| m.items.first() == Some(&p.id)) {
                    Self::drop_item_index(self.models.as_ptr() as usize);
                    let hay = format!("{} full suits fur preset", p.name.to_lowercase());
                    self.models.push(models::Model {
                        name: p.name.to_string(),
                        category: models::FUR_OUTFITS_CHIP.to_string(),
                        gender: Gender::Any,
                        items: vec![p.id],
                        variants: vec!["5-piece synced set".to_string()],
                        kinds: vec![None],
                        hay: vec![hay],
                        base: None,
                        unnamed: false,
                        note: None,
                        group: None,
                    });
                }
            }
        }
        if set != self.fur {
            self.fur = set;
            self.refresh();
        }
    }

    /// The Fur tab's items.
    pub fn fur_items(&self) -> &HashSet<u32> {
        &self.fur
    }

    /// Whether a card is listed on the tab of `area`: by its category, and on Fur when one of its items is a fur item.
    pub(super) fn in_area(&self, m: &models::Model, area: Area) -> bool {
        // the Hair tab's colours are the colour panel's (RGB and every hair swatch, beards and brows too), and Lucia
        // gets no NPC beards: no colour cards, no beard cards (owner 12-17)
        if area == Area::Hair && (models::is_swatch_category(&m.category) || (m.category == "Facial Hair" && self.body == Gender::Female)) {
            return false;
        }
        if area == Area::Fur {
            !models::is_reset_card(m) && m.items.iter().any(|i| self.fur.contains(i))
        } else {
            // fur items and Fur suit presets show ONLY on the Fur tab (owner 12-11 run 37; 12-14: presets share
            // FUR_OUTFITS_CHIP == "Outfits" and must never appear in Clothing -> Outfits); real game outfits keep Clothing
            let is_fur_preset = m.items.iter().any(|&i| cac_core::mat_override::preset_of(i).is_some());
            models::area_of(&m.category) == area && !is_fur_preset && (m.note.is_some() || models::is_outfit_category(&m.category) || !m.items.iter().any(|i| self.fur.contains(i)))
        }
    }

    /// Recolourable parts of a Fur item for the per-part colour panel (agent A's recolour engine fills them through
    /// `set_item_parts`; an item with none shows no panel): (label, default RGBA) per part.
    pub fn item_parts(&self, item: u32) -> &[(String, [u8; 4])] {
        self.item_parts.get(&item).map_or(&[], |v| v.as_slice())
    }

    /// The game's tint palettes (villain-wear-fur-palette.tsv) for the zone colour picker: rows grouped by colour
    /// family, plus snapping of a wheel colour to the nearest row. Empty when the file is absent.
    pub fn fur_palettes(&self) -> &cac_core::fur_palette::PaletteTable {
        &self.fur_palettes
    }

    pub fn set_fur_palettes(&mut self, t: cac_core::fur_palette::PaletteTable) {
        self.fur_palettes = t;
        self.dirty = true;
    }

    /// The saved colourways (host, at start). Not marked for the host.
    pub fn set_colourways(&mut self, b: cac_core::colourway::ColourwayBook) {
        self.colourways = b;
        self.dirty = true;
    }

    /// The lead the Fur tab's zone picker edits: the edited target when it is Jason or Lucia (the preview copy shows
    /// that lead), None for an NPC target.
    pub fn set_colourway_lead(&mut self, lead: Option<cac_core::colourway::Lead>) {
        if self.colourway_lead != lead {
            self.colourway_lead = lead;
            if self.tab == Tab::Fur || self.fur_colour_shown() {
                self.dirty = true;
            }
        }
    }

    pub fn colourway_lead(&self) -> Option<cac_core::colourway::Lead> {
        self.colourway_lead
    }

    /// The zone picker of one Fur card: the colourway it starts from for the current lead and the swatch deck
    /// (`PaletteTable::deck`: garment palettes first, then `ped_tint_hair` by family). None for an item no palette
    /// lists or with no lead to colour.
    pub fn zone_picker(&self, item: u32) -> Option<(cac_core::colourway::Colourway, Vec<(String, Vec<&cac_core::fur_palette::Swatch>)>)> {
        let lead = self.colourway_lead?;
        let start = cac_core::colourway::start_for(&self.fur_palettes, &self.colourways, lead, item)?;
        Some((start, self.fur_palettes.deck()))
    }

    /// A deck swatch for zone `zone`: a row of the colourway's own palette is taken as is; a row of another palette
    /// is snapped to the nearest row of the item's palette by its colour (the record route writes rows of the
    /// parent's palette only: dll add_items refuses `palette_differs_from_parent`).
    pub fn pick_zone_swatch(&mut self, item: u32, zone: u8, palette: u32, row: u8) -> bool {
        let Some((start, _)) = self.zone_picker(item) else { return self.no_colourway_lead() };
        if palette == start.palette {
            return self.pick_zone_row(item, zone, row);
        }
        let Some(rgb) = self.fur_palettes.by_hash(palette).and_then(|p| p.rows.iter().find(|r| r.row == row)).map(|r| r.mid) else {
            return false;
        };
        self.pick_zone_colour(item, zone, rgb)
    }

    /// The current lead's colourway of a card, if any.
    pub fn colourway_of(&self, item: u32) -> Option<cac_core::colourway::Colourway> {
        self.colourways.get(self.colourway_lead?, item)
    }

    /// A swatch (row) picked for zone `zone` of a card: the current lead only.
    pub fn pick_zone_row(&mut self, item: u32, zone: u8, row: u8) -> bool {
        let Some((start, _)) = self.zone_picker(item) else { return self.no_colourway_lead() };
        let next = cac_core::colourway::pick_row(start, zone, row);
        self.put_colourway(item, next)
    }

    /// A wheel colour for zone `zone`: snapped to the nearest row of the card's palette.
    pub fn pick_zone_colour(&mut self, item: u32, zone: u8, rgb: [u8; 3]) -> bool {
        let Some((start, _)) = self.zone_picker(item) else { return self.no_colourway_lead() };
        let next = cac_core::colourway::pick_colour(&self.fur_palettes, start, zone, rgb);
        self.put_colourway(item, next)
    }

    /// Back to the item's own colours for the current lead.
    pub fn clear_colourway(&mut self, item: u32) -> bool {
        let Some(lead) = self.colourway_lead else { return self.no_colourway_lead() };
        let changed = self.colourways.set(lead, item, None);
        self.colourways_dirty |= changed;
        changed
    }

    pub(super) fn put_colourway(&mut self, item: u32, cw: Option<cac_core::colourway::Colourway>) -> bool {
        let (Some(lead), Some(cw)) = (self.colourway_lead, cw) else { return false };
        let changed = self.colourways.set(lead, item, Some(cw));
        if changed {
            self.colourways_dirty = true;
            self.note(&format!("Zone colours set for {}", if lead == cac_core::colourway::Lead::Jason { "Jason" } else { "Lucia" }), Tone::Neutral);
        }
        changed
    }

    pub(super) fn no_colourway_lead(&mut self) -> bool {
        if self.colourway_lead.is_none() {
            self.note("Zone colours are per lead: pick Jason or Lucia", Tone::Neutral);
        }
        false
    }

    /// The colourway book when changed since the last take, without waiting for it to settle (the menu closed).
    pub fn take_colourways_now(&mut self) -> Option<cac_core::colourway::ColourwayBook> {
        std::mem::take(&mut self.colourways_dirty).then(|| self.colourways.clone())
    }

    /// The book when it changed since the last take (the host saves it and hands it to the dress paths), once it has
    /// stayed unchanged for `COLOURWAY_SETTLE_MS` (at once when Wear or a close is under way).
    pub fn take_colourways(&mut self) -> Option<cac_core::colourway::ColourwayBook> {
        let leaving = self.wear_asked || self.wear_on_close || self.close_ready;
        if self.colourways_dirty && !leaving && self.now.saturating_sub(self.colourways_seen.1) < COLOURWAY_SETTLE_MS {
            return None;
        }
        std::mem::take(&mut self.colourways_dirty).then(|| self.colourways.clone())
    }

    /// Saved per-part RGB material overrides (host, at start). Not marked dirty.
    pub fn set_mat_overrides(&mut self, b: cac_core::mat_override::MatOverrideBook) {
        self.mat_overrides = b;
        self.dirty = true;
    }

    /// Per-part RGB material overrides when changed since the last take.
    pub fn take_mat_overrides(&mut self) -> Option<cac_core::mat_override::MatOverrideBook> {
        std::mem::take(&mut self.mat_overrides_dirty).then(|| self.mat_overrides.clone())
    }

    /// Preview dots for a Fur card's "Zones" pill when custom colours are active.
    pub(crate) fn card_zone_dots(&self, item: u32) -> Option<[[u8; 3]; 3]> {
        if cac_core::mat_override::editable(item) {
            if !self.mat_overrides.has_any(item) {
                return None;
            }
            let parts: Vec<u8> = cac_core::mat_override::edit_parts(item).map(|p| p.part).collect();
            let c0 = self.mat_overrides.effective_rgb(item, parts[0]).unwrap_or([128, 128, 128]);
            let c1 = parts.get(1).and_then(|&p| self.mat_overrides.effective_rgb(item, p)).unwrap_or(c0);
            let c2 = parts.get(2).and_then(|&p| self.mat_overrides.effective_rgb(item, p)).unwrap_or(c1);
            return Some([c0, c1, c2]);
        }
        if let Some(preset) = cac_core::mat_override::preset_of(item) {
            let has_mat = self.mat_overrides.has_any(preset.mask);
            let has_cw = self.colourway_lead.is_some_and(|l| cac_core::mat_override::preset_has_colours(&self.colourways, l, preset));
            if !has_mat && !has_cw {
                return None;
            }
            let z0 = preset.mask_z0_parts.first().and_then(|&p| self.mat_overrides.effective_rgb(preset.mask, p)).unwrap_or([188, 74, 0]);
            let z1 = preset.mask_z1_parts.first().and_then(|&p| self.mat_overrides.effective_rgb(preset.mask, p)).unwrap_or([172, 168, 124]);
            let z2 = preset.mask_z2_parts.first().and_then(|&p| self.mat_overrides.effective_rgb(preset.mask, p)).unwrap_or([34, 26, 21]);
            return Some([z0, z1, z2]);
        }
        let cw = self.colourway_of(item)?;
        let pal = self.fur_palettes.by_hash(cw.palette);
        let rgb = |z: usize| pal.and_then(|p| p.rows.iter().find(|r| r.row == cw.rows[z]).map(|s| s.mid)).unwrap_or([128, 128, 128]);
        Some([rgb(0), rgb(1), rgb(2)])
    }

    /// The host's (recolour engine's) parts of an item; an empty list removes them.
    pub fn set_item_parts(&mut self, item: u32, parts: Vec<(String, [u8; 4])>) {
        if parts.is_empty() {
            self.item_parts.remove(&item);
        } else {
            self.item_parts.insert(item, parts);
        }
    }

    /// Enables or disables the external add-on tab (default off: the tab never shows).
    pub fn set_addon(&mut self, on: bool) {
        if self.addon_on != on {
            self.addon_on = on;
            self.addon_changed();
        }
    }

    /// The edited character's model name for the add-on gate. Empty = not known.
    pub fn set_addon_name(&mut self, name: &str) {
        if self.addon_name != name {
            self.addon_name = name.to_string();
            self.addon_changed();
        }
    }

    /// The edited character's body for filtering add-on tab items; None = the edited lead's body.
    /// The played model's body when the lead plays another model (None: the lead's own); the grid rebuilds on change.
    pub fn set_played_body(&mut self, body: Option<Gender>) {
        if self.played_body != body {
            self.played_body = body;
            self.rebuild();
        }
    }

    pub fn set_addon_body(&mut self, body: Option<Gender>) {
        if self.addon_body != body {
            self.addon_body = body;
            self.invalidate();
        }
    }

    /// The edited character's model key as the host read it (None = unknown: add-on tab stays hidden).
    pub fn set_addon_model(&mut self, model: Option<u64>) {
        if self.addon_model != model {
            self.addon_model = model;
            self.addon_changed();
        }
    }

    /// The external add-on tab may show: switched on, an add-on is registered, and the edited character passes its gate.
    pub fn addon_visible(&self) -> bool {
        self.addon_on
            && cac_core::addon::is_loaded()
            && self.addon_model.is_some_and(|m| {
                m != 0
                    && cac_core::addon::gate(
                        m,
                        &self.addon_name,
                        &self.equipped_items().iter().copied().collect::<Vec<_>>(),
                    )
                    .is_ok()
            })
    }

    pub(super) fn addon_changed(&mut self) {
        let v = self.addon_visible();
        if !v && self.tab == Tab::Addon {
            self.set_tab(Tab::Character);
        }
        self.invalidate();
    }

    pub(super) fn set_tab(&mut self, t: Tab) {
        self.rail_pick = None;
        if t == Tab::Addon && !self.addon_visible() {
            return;
        }
        if t != self.tab {
            if self.tab == Tab::Animations {
                crate::anims_panel::apply(crate::anims_panel::Act::Stop); // leaving the tab stops the animation
            }
            self.set_model_browser_open(false);
            self.fur_colour.close();
            self.garment_dye_open = false;
            self.body_sliders.clear_drag();
            self.skin_sliders.clear_drag();
            self.face_sliders.clear_drag();
            self.eye_sliders.release_preview();
            self.hair_colour.clear_drag();
            self.addon_panel.clear_drag();
            self.pending_click = None;
            self.ctl_focus = None;
            self.backend.send(TryOnInput::HoverEnd);
            self.sent = None;
            self.tab = t;
            self.category = None;
            self.default_chip = true;
            self.search.clear();
            self.search_focus = false;
            self.chip_scroll = 0.0;
            self.focus = 0;
            self.pad_grid_armed = false;
            self.hover_hold = self.mouse_px.or(Some((-1.0, -1.0)));
            self.zone = Zone::Grid;
            self.zone_idx = 0;
            self.zones_focus = false;
            self.style_focus = None;
            self.wear_all = false;
            self.invalidate();
            self.frame_for_screen();
        }
    }

    pub(super) fn step_category(&mut self, d: i32) {
        if self.area().is_none() {
            return;
        }
        let n = self.cats.len() as i32 + 1;
        let cur = self.chip_index() as i32;
        let next = (cur + d).rem_euclid(n);
        self.set_category(self.cats.get(next as usize).map(|c| c.0.clone()));
    }

    pub fn set_category(&mut self, c: Option<String>) {
        self.reveal_chip = true;
        self.default_chip = false;
        if self.category != c {
            self.fur_colour.close();
            self.category = c;
            self.focus = 0;
            self.pad_grid_armed = false;
            self.hover_hold = self.mouse_px.or(Some((-1.0, -1.0)));
            self.invalidate();
            // only a change of what the category shows (feet, makeup) reframes; other browsing leaves the camera alone
            if self.cam_key() != self.cam_frame_key {
                self.frame_for_screen();
            }
        }
    }

    pub(super) fn move_focus(&mut self, k: Key) {
        let cols = self.geo.cols.max(1);
        let n = self.results.len();
        if n == 0 {
            return;
        }
        let f = self.focus;
        self.focus = match k {
            Key::Left => f.saturating_sub(1),
            Key::Right => (f + 1).min(n - 1),
            Key::Up => f.saturating_sub(cols),
            Key::Down => (f + cols).min(n - 1),
            _ => f,
        };
        self.device = Device::Pad;
        self.pad_grid_armed = true;
        self.scroll_to_focus();
    }

    pub(super) fn step_variant(&mut self, d: i32) {
        // only on the card the focus shows: the grid or its strip (never a card hidden behind search, chips, filters)
        if self.area().is_none() || self.search_focus || !matches!(self.zone, Zone::Grid | Zone::Variants) {
            return;
        }
        let Some(&m) = self.results.get(self.focus) else { return };
        let (mut vis, pats) = self.strip_variants(m);
        vis.extend(pats);
        if vis.len() < 2 {
            if self.card_zone_item(self.focus).is_some() {
                self.open_fur_colour_picker(self.focus);
            }
            return;
        }
        let cur = vis.iter().position(|&v| v == self.variant_of(m)).unwrap_or(0) as i32;
        let v = vis[(cur + d).rem_euclid(vis.len() as i32) as usize];
        self.variant_sel.insert(m, v);
        if self.zone == Zone::Variants {
            self.zone_idx = v;
        }
        if self.strip_for != Some(m) {
            // opening (or switching to) this card's strip: the same anchoring and pointer hold as a click
            self.open_strip(self.focus, false);
        }
    }
}
