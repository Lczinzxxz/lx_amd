use super::*;

// ---- model browser ----------------------------------------------------------------------------------------------
//
// The `ModelBrowser` (UI-SPEC 9) is wired here as an overlay in the SAME dock as the studio panel (the right-hand panel
// plus the right third of the stage), reached from the Character screen ("Models") or by the host
// (`set_model_browser_open`). The panel and the browser are never open together: opening one closes the other (view
// state only). While it is open it owns this frame's keys, typed text, wheel and pointer; the wardrobe behind it is
// frozen (no try-on is started, ended or discarded) and Back never reaches `App::back`. The App never calls the world:
// what the player asks for is queued as a `BrowserAction` and the host drains `take_browser_actions`. `Close` is the
// App's own business (it closes the overlay) and is never queued. An Experimental `Apply` first shows a small confirm
// card whose default is "Keep my current model"; Works and Likely `Apply` go straight to the host queue, which is
// where the host's own confirm lives. Blocked and gated applies are never queued (the browser refuses them, and the
// App re-checks the gate when the confirm is accepted).

/// An Experimental Apply waiting for the player's answer.
#[derive(Clone, Debug)]
pub(super) struct ModelConfirm {
    key: u64,
    mechanism: Mechanism,
    protagonist: ModelProtagonist,
    name: String,
    reason: String,
    focus: ConfirmButton,
}

pub(super) const MB_QUEUE_MAX: usize = 64;

/// Shown when Back would close the studio panel while the world needs a decision (recovery or a failed restore).
pub const PANEL_CLOSE_BLOCKED: &str = "Choose Retry or Keep the record";

impl App {
    /// The dock (right-hand panel plus the right third of the stage) is occupied by the studio panel or the model browser.
    pub(crate) fn dock_open(&self) -> bool {
        self.panel_open || self.mb_open
    }

    /// Replaces the catalog the browser lists (Lucia and Jason are always present). Drops a pending confirm. Facts come
    /// from local static data only, so unmeasured models are Experimental or lower, never Works or Likely.
    /// Gives the clothing browser its item imagery (a card picture and a swatch per exact item id), or takes it away.
    /// Grouping, ids and hit areas do not change; only what cards and chips draw.
    pub fn set_thumbs(&mut self, atlas: Option<Arc<crate::thumbs::Atlas>>) {
        self.thumbs = atlas.filter(|a| !a.is_empty());
    }

    /// The keys Random character picks from (the host's same-body people); empty = any. Kept across catalog loads.
    pub fn set_random_pool(&mut self, keys: Vec<u64>) {
        self.random_pool = keys.clone();
        self.mbrowser.borrow_mut().set_random_pool(keys);
    }

    pub fn set_model_catalog(&mut self, c: &ModelCatalog) {
        let mut b = ModelBrowser::new(c);
        b.set_view(ModelBrowserView { protagonist: self.read_protagonist, state: self.mb_state });
        b.set_random_pool(self.random_pool.clone());
        *self.mbrowser.borrow_mut() = b;
        *self.mb_layout.borrow_mut() = None;
        self.mb_confirm = None;
    }

    /// Who is played, as the host READ it. `Unknown` is allowed and is never guessed from anything else; it makes every
    /// verdict at most Experimental. (`set_protagonist` and `set_character` call this with the known lead.)
    pub fn set_read_protagonist(&mut self, p: ModelProtagonist) {
        self.read_protagonist = p;
        self.mbrowser.borrow_mut().set_view(ModelBrowserView { protagonist: p, state: self.mb_state });
    }

    /// Starred models for the Model tab (the host reads its file once at start).
    pub fn set_model_favourites(&self, keys: Vec<u64>) {
        self.mbrowser.borrow_mut().set_favourites(keys);
    }

    /// The starred models when they changed (the host writes its file).
    pub fn take_model_favourites(&self) -> Option<Vec<u64>> {
        self.mbrowser.borrow_mut().take_favourites()
    }

    pub fn read_protagonist(&self) -> ModelProtagonist {
        self.read_protagonist
    }

    /// The three SEPARATE appearance states (Committed, Displayed, Actual), each from its own source. The App copies
    /// nothing between them; `actual` stays `None` ("not read back") until the host supplies a read-back.
    pub fn set_appearance_state(&mut self, s: AppearanceStateView) {
        self.mb_state = s;
        self.mbrowser.borrow_mut().set_view(ModelBrowserView { protagonist: self.read_protagonist, state: s });
    }

    pub fn appearance_state(&self) -> AppearanceStateView {
        self.mb_state
    }

    /// Opens or closes the model browser. Opening closes the studio panel (they share the dock) and drops any drag.
    /// Closing drops a pending confirm. Neither touches a try-on.
    /// The host's choice of how Apply changes the model (the DLL picks "Become this model" when model_swap is on).
    pub fn set_model_mechanism(&mut self, m: cac_core::models::Mechanism) {
        let mut b = self.mbrowser.borrow_mut();
        b.set_mechanism(m);
        b.drain_actions();
    }

    pub fn set_model_browser_open(&mut self, on: bool) {
        if on == self.mb_open {
            return;
        }
        if on {
            self.set_studio_panel_open(false);
            self.search_focus = false;
            self.drag_from = None;
            self.cam_pending = CameraInput::default();
            self.cam_press = None;
            if self.focus_target != FocusTarget::Browser {
                self.set_focus_target(FocusTarget::Browser);
            }
            self.mbrowser.borrow_mut().focus_visible = false;
            self.mb_open = true;
        } else {
            self.mb_open = false;
            self.mb_confirm = None;
            *self.mb_layout.borrow_mut() = None;
        }
    }

    /// Shows or hides the Character screen's "Wardrobe Studio" entry to the studio panel. Default off: without a host that
    /// feeds the world status the entry is not offered. Turning it off does not close an open panel.
    pub fn set_studio_entry_enabled(&mut self, on: bool) {
        self.studio_entry = on;
    }

    pub fn studio_entry_enabled(&self) -> bool {
        self.studio_entry
    }

    pub fn model_browser_open(&self) -> bool {
        self.mb_open
    }

    /// Read access to the widget (filters, selection, verdicts, the three state texts), for the host and tests.
    pub fn model_browser(&self) -> Ref<'_, ModelBrowser> {
        self.mbrowser.borrow()
    }

    /// The host answered the last `Apply` / `SwitchBack` (done, or refused with "Not available"): the Apply and Switch
    /// back buttons are usable again. Until then they stay disabled, so the host sees ONE `Apply` per (model, mechanism)
    /// while one is in flight: Apply is idempotent from the host's side, a repeat is never queued behind it.
    pub fn set_action_result(&mut self, op: PendingOp) {
        self.mbrowser.borrow_mut().set_pending(op, false);
    }

    /// The host's model change is running (model_swap BUSY): see `ModelBrowser::set_swap_busy`.
    pub fn set_model_swap_busy(&mut self, on: bool) {
        let was = self.mbrowser.borrow().swap_busy();
        if was != on {
            self.mbrowser.borrow_mut().set_swap_busy(on);
            self.dirty = true;
        }
    }

    /// Clears every in-flight marker (for example when the host lost its world).
    pub fn clear_pending(&mut self) {
        self.mbrowser.borrow_mut().clear_pending();
    }

    /// Everything the browser asked for since the last call, oldest first (`Select`, `SetMechanism`,
    /// `ToggleExperimental`, `Apply`, `SwitchBack`). The host decides; the App never acts on the world. After an `Apply`
    /// or `SwitchBack` the host must answer with `set_action_result` (it is idempotent while one is in flight).
    pub fn take_browser_actions(&mut self) -> Vec<BrowserAction> {
        std::mem::take(&mut self.mb_actions)
    }

    /// The model the browser has selected and its catalogue kind (`None` kind = not classified), for
    /// `set_character(who, key, kind)` once the host really shows that model. Selecting alone changes nothing.
    pub fn browser_selection(&self) -> Option<(u64, Option<Kind>)> {
        let b = self.mbrowser.borrow();
        let k = b.selected()?;
        Some((k, b.entry(k).and_then(|e| e.facts.kind.value)))
    }

    /// Where the model browser is docked (the same rect as the studio panel).
    pub fn model_browser_area(&self) -> Rect {
        self.studio_panel_area()
    }

    /// The confirm card's focused button, while it is shown.
    pub fn model_confirm_focus(&self) -> Option<ConfirmButton> {
        self.mb_confirm.as_ref().map(|c| c.focus)
    }

    /// Canvas-pixel centre of a confirm button (for scripted drivers and tests).
    pub fn model_confirm_pos(&self, b: ConfirmButton) -> Option<(f32, f32)> {
        self.mb_confirm.as_ref()?;
        let r = model_confirm::layout(self.model_browser_area()).rect_of(b);
        Some(((r.x + r.w / 2.0) * self.scale, (r.y + r.h / 2.0) * self.scale))
    }

    /// Canvas-pixel centre of a browser control from the layout last drawn (for scripted drivers and tests).
    pub fn model_browser_target_pos(&self, t: BrowserTarget) -> Option<(f32, f32)> {
        let cur = self.mbrowser.borrow().cursor();
        let l = self.mb_layout.borrow();
        let r = l.as_ref()?.rect_of(t, cur)?;
        Some(((r.x + r.w / 2.0) * self.scale, (r.y + r.h / 2.0) * self.scale))
    }

    /// Canvas-pixel centre of the list row at filtered index `i`, when it was laid out (visible rows only).
    pub fn model_browser_row_pos(&self, i: usize) -> Option<(f32, f32)> {
        let l = self.mb_layout.borrow();
        let (_, r) = l.as_ref()?.rows.iter().find(|(x, _)| *x == i)?;
        Some(((r.x + r.w / 2.0) * self.scale, (r.y + r.h / 2.0) * self.scale))
    }

    /// The last drawn browser layout (visible rows and control rects), for containment checks.
    pub fn model_browser_layout(&self) -> Option<BrowserLayout> {
        self.mb_layout.borrow().clone()
    }

    /// Draws the browser (and the confirm card) in the dock. Nothing while closed. Called by `draw` after the panel.
    pub(crate) fn model_browser_slot(&self, g: &mut Gfx) {
        if !self.mb_open {
            return;
        }
        let area = self.model_browser_area();
        g.rrect(area, 0.0, GRAPHITE.with_alpha(246));
        let hover = self.mouse_px.map(|(x, y)| (x / self.scale, y / self.scale));
        let l = self.mbrowser.borrow_mut().draw(g, area, if self.mb_confirm.is_some() { None } else { hover });
        *self.mb_layout.borrow_mut() = Some(l);
        if let Some(c) = &self.mb_confirm {
            g.rrect(area, 0.0, Color::rgba(0, 120));
            let cl = model_confirm::layout(area);
            model_confirm::draw(g, &cl, &model_confirm::body_text(&c.name, &c.reason), c.focus, hover);
        }
    }

    pub(super) fn mb_push(&mut self, a: BrowserAction) {
        let dup = matches!(a, BrowserAction::Apply { .. } | BrowserAction::SwitchBack) && self.mb_actions.contains(&a);
        if self.mb_actions.len() < MB_QUEUE_MAX && !dup {
            // an Apply / Switch back handed to the host is in flight until the host answers (`set_action_result`): its
            // button stays disabled, so a second click across the host's drain queues nothing
            match a {
                BrowserAction::Apply { .. } => {
                    self.mbrowser.borrow_mut().set_pending(PendingOp::Apply, true);
                    // a character applied is a trial until Wear: closing asks first (owner 12-19: Andy applied, menu
                    // closed, no card, the store put Lucia back)
                    self.model_tried = true;
                }
                BrowserAction::SwitchBack => self.mbrowser.borrow_mut().set_pending(PendingOp::SwitchBack, true),
                _ => {}
            }
            self.mb_actions.push(a);
        }
    }

    /// True while the browser would still let this exact Apply through (verdict, toggle, selection, protagonist).
    pub(super) fn mb_apply_allowed(&self, key: u64, mechanism: Mechanism, who: ModelProtagonist) -> bool {
        let b = self.mbrowser.borrow();
        b.view().protagonist == who && b.apply_state().is_ok_and(|(k, m)| k == key && m == mechanism)
    }

    /// Moves what the widget queued to the host queue. `Close` closes the overlay; an Experimental `Apply` waits for the
    /// confirm card; everything else goes to the host as it is.
    pub(super) fn process_browser_actions(&mut self) {
        let acts = self.mbrowser.borrow_mut().drain_actions();
        for a in acts {
            match a {
                BrowserAction::Close => self.set_model_browser_open(false),
                BrowserAction::Apply { key, mechanism, protagonist } => {
                    if !self.mb_apply_allowed(key, mechanism, protagonist) {
                        continue;
                    }
                    let (name, v) = {
                        let b = self.mbrowser.borrow();
                        match b.entry(key) {
                            Some(e) => (e.name.clone(), b.verdict_of(e)),
                            None => continue,
                        }
                    };
                    if v.level == Level::Experimental {
                        self.mb_confirm = Some(ModelConfirm { key, mechanism, protagonist, name, reason: v.reason.to_string(), focus: ConfirmButton::Keep });
                    } else {
                        self.mb_push(a);
                    }
                }
                BrowserAction::AddBody(key) => self.add_body_preset(key),
                other => self.mb_push(other),
            }
        }
    }

    /// The character's own body goes into the Body tab's presets under their name.
    fn add_body_preset(&mut self, key: u64) {
        use cac_body_pure::presets::{ui_add_body, Added};
        let Some(name) = self.mbrowser.borrow().entry(key).map(|e| e.name.clone()) else { return };
        let (text, tone) = match ui_add_body(key, &name) {
            Added::New => (format!("{name} added to the Body tab's presets"), Tone::Good),
            Added::Already => (format!("{name} is already in the Body tab's presets"), Tone::Neutral),
            Added::Full => ("The Body tab's presets are full. Delete one first".to_string(), Tone::Warn),
            Added::NotRead => (format!("Wait until {name} stands in front of you, then add again"), Tone::Warn),
        };
        self.note(&text, tone);
        self.dirty = true;
    }

    /// The answer to the confirm card. `Apply` re-checks the gate first: if the verdict, the toggle or the protagonist
    /// changed meanwhile nothing is queued.
    pub(super) fn answer_confirm(&mut self, b: ConfirmButton) {
        let Some(c) = self.mb_confirm.take() else { return };
        if b == ConfirmButton::Apply && self.mb_apply_allowed(c.key, c.mechanism, c.protagonist) {
            self.mb_push(BrowserAction::Apply { key: c.key, mechanism: c.mechanism, protagonist: c.protagonist });
        } else if b == ConfirmButton::Apply {
            self.note("That model change is no longer allowed. Nothing was applied.", Tone::Warn);
        }
    }

    pub(super) fn model_browser_key(&mut self, k: Key) {
        self.device = Device::Pad;
        if let Some(c) = self.mb_confirm.as_mut() {
            match k {
                Key::Left | Key::Right | Key::Up | Key::Down | Key::TabNext | Key::TabPrev => {
                    c.focus = if c.focus == ConfirmButton::Keep { ConfirmButton::Apply } else { ConfirmButton::Keep };
                }
                Key::Accept => {
                    let f = c.focus;
                    self.answer_confirm(f);
                }
                // Back keeps the current model: it never applies and never reaches a try-on
                Key::Back => self.answer_confirm(ConfirmButton::Keep),
                _ => {}
            }
            return;
        }
        let bk = match k {
            Key::Up => BrowserKey::Up,
            Key::Down => BrowserKey::Down,
            Key::Left => BrowserKey::Left,
            Key::Right => BrowserKey::Right,
            Key::TabNext => BrowserKey::Next,
            Key::TabPrev => BrowserKey::Prev,
            Key::CatNext => BrowserKey::PageDown,
            Key::CatPrev => BrowserKey::PageUp,
            Key::Accept => BrowserKey::Accept,
            Key::Back => BrowserKey::Back,
            Key::Search => {
                self.mbrowser.borrow_mut().focus_search();
                return;
            }
            Key::Backspace => {
                self.mbrowser.borrow_mut().backspace();
                return;
            }
            // V / L3 only cycles the focus between the panel, the camera and the wardrobe; none of them is reachable
            // while the browser covers the dock, so it is consumed (typed text reaches the search box separately)
            Key::Redo => BrowserKey::Favourite,
            Key::StudioFocus | Key::Undo | Key::Save | Key::Wear | Key::Reset | Key::ClearKind | Key::Fits | Key::Categories | Key::VarNext | Key::VarPrev => return,
        };
        if matches!(bk, BrowserKey::Up | BrowserKey::Down | BrowserKey::Left | BrowserKey::Right) {
            let area = self.model_browser_area();
            let cached = self.mb_layout.borrow().as_ref().filter(|l| l.area == area).cloned();
            let l = cached.unwrap_or_else(|| self.mbrowser.borrow().layout(None, area));
            self.mbrowser.borrow_mut().key_spatial(bk, &l);
            return;
        }
        self.mbrowser.borrow_mut().key(bk);
    }

    /// This frame's input while the model browser is open. The wardrobe behind it gets nothing.
    pub(super) fn handle_model_browser_input(&mut self, input: &Input) {
        self.search_focus = false;
        let area = self.model_browser_area();
        let p = input.mouse.map(|(x, y)| (x / self.scale, y / self.scale));
        // typed text first, so a key pressed with it (V while typing) cannot be both a command and a letter
        if self.mb_confirm.is_none() && !input.typed.is_empty() {
            self.mbrowser.borrow_mut().type_text(&input.typed);
        }
        for k in &input.keys {
            if self.mb_open {
                self.model_browser_key(*k);
                self.process_browser_actions();
            }
        }
        if !self.mb_open {
            return;
        }
        let over = p.is_some_and(|(x, y)| area.contains(x, y));
        if input.wheel != 0.0 && over && self.mb_confirm.is_none() {
            if let Some((x, y)) = p {
                let cached = self.mb_layout.borrow().as_ref().filter(|l| l.area == area).cloned();
                let l = cached.unwrap_or_else(|| self.mbrowser.borrow().layout(None, area));
                self.mbrowser.borrow_mut().scroll_by(&l, x, y, input.wheel * 120.0);
            }
        }
        if input.right_click {
            // right click is Back; it never discards a try-on
            self.model_browser_key(Key::Back);
            self.process_browser_actions();
        }
        if input.click && self.mb_open {
            if let (Some((x, y)), true) = (p, over) {
                if self.mb_confirm.is_some() {
                    if let Some(b) = model_confirm::hit(&model_confirm::layout(area), x, y) {
                        self.answer_confirm(b);
                    }
                } else {
                    let cached = self.mb_layout.borrow().as_ref().filter(|l| l.area == area).cloned();
                    let l = cached.unwrap_or_else(|| self.mbrowser.borrow().layout(None, area));
                    self.mbrowser.borrow_mut().click(&l, x, y);
                    self.process_browser_actions();
                }
            } else {
                // a click outside the dock (rail, top bar, stage) goes on as it always did
                self.mbrowser.borrow_mut().focus_visible = false;
                self.click();
            }
        }
    }
}
