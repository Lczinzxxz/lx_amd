use super::*;

// ---- studio panel -----------------------------------------------------------------------------------------------
//
// The App owns a `StudioPanel` and the `WorldStatusView` the host sets. It never acts on the world: every thing the
// player asks for (select an environment, Enter, Leave, Retry, Discard) is queued as a `PanelAction` and the host
// drains `take_panel_actions`. The panel is shown only while `set_studio_panel_open(true)`.
impl App {
    /// Shows or hides the studio panel. Opening gives it the keyboard / pad focus; closing returns it to the browser.
    pub fn set_studio_panel_open(&mut self, on: bool) {
        if on == self.panel_open {
            return;
        }
        if on {
            // the panel and the model browser share the dock: opening one closes the other (pure view state)
            self.set_model_browser_open(false);
            self.fur_colour.close();
        }
        self.panel_open = on;
        if on {
            // typed text and `/` must not reach the hidden wardrobe search while the panel owns the keys
            self.search_focus = false;
        }
        *self.panel_layout.borrow_mut() = None;
        self.drag_from = None;
        self.cam_pending = CameraInput::default();
        self.cam_press = None;
        self.set_focus_target(if on { FocusTarget::Panel } else { FocusTarget::Browser });
    }

    pub fn studio_panel_open(&self) -> bool {
        self.panel_open
    }

    /// The world status the panel shows (phase, facets, notes, refusal, recovery, entry state, availability).
    pub fn set_world_status(&mut self, v: WorldStatusView) {
        self.world = v;
    }

    pub fn world_status(&self) -> &WorldStatusView {
        &self.world
    }

    /// Shows the entry refusal banner (or clears it with `None`). The banner is also cleared when the selected
    /// environment changes.
    pub fn set_entry_refusal(&mut self, r: Option<EntryRefusal>) {
        self.world.refusal = r;
    }

    /// The player's remembered choice, from the host. Not reported back as an action. False when it is locked.
    pub fn set_selected_environment(&mut self, e: Environment) -> bool {
        let ok = self.panel.borrow_mut().select(&self.world, e);
        if ok {
            self.reported_env = e;
        }
        ok
    }

    /// The environment chosen in the panel; it persists across redraws and phase changes.
    pub fn selected_environment(&self) -> Environment {
        self.panel.borrow().selected()
    }

    /// Everything the panel asked for since the last call, oldest first. The host decides what to do with each.
    pub fn take_panel_actions(&mut self) -> Vec<PanelAction> {
        std::mem::take(&mut self.panel_actions)
    }

    /// Whether the host confirms the game applied the camera (read back). Default false: the readout says "requested".
    pub fn set_camera_applied(&mut self, applied: bool) {
        self.camera_applied = applied;
    }

    pub fn camera_applied(&self) -> bool {
        self.camera_applied
    }

    /// The host's own orbit and zoom keys for the hint line (for example "A D W S orbit, Q E zoom"); `None` = unknown.
    pub fn set_camera_key_hint(&mut self, keys: Option<String>) {
        self.cam_key_hint = keys;
    }

    pub fn focus_target(&self) -> FocusTarget {
        self.focus_target
    }

    /// The camera button that has the keyboard / pad focus, if the camera has it.
    pub fn camera_focus(&self) -> Option<CameraAction> {
        if self.focus_target == FocusTarget::Camera {
            self.cam_focus
        } else {
            None
        }
    }

    /// Where the wardrobe grid is scrolling to (design units), for tests and scripted drivers.
    pub fn grid_scroll_target(&self) -> f32 {
        self.scroll_target
    }

    /// How far the panel is scrolled (design units).
    pub fn panel_scroll(&self) -> f32 {
        self.panel.borrow().scroll
    }

    /// The panel's keyboard / pad focus.
    pub fn panel_focus(&self) -> Target {
        self.panel.borrow().focus()
    }

    /// Canvas-pixel centre of a panel control, from the layout last drawn (for scripted drivers and tests).
    pub fn panel_target_pos(&self, t: Target) -> Option<(f32, f32)> {
        let l = self.panel_layout.borrow();
        let r = l.as_ref()?.rect_of(t)?;
        Some(((r.x + r.w / 2.0) * self.scale, (r.y + r.h / 2.0) * self.scale))
    }

    pub(crate) fn camera_hint_text(&self) -> String {
        let h = if self.focus_target == FocusTarget::Camera {
            camera_ui::HintFor::PadFocused
        } else if self.device == Device::Pad {
            camera_ui::HintFor::Pad
        } else {
            camera_ui::HintFor::Mouse
        };
        camera_ui::hint_for(h, self.cam_key_hint.as_deref())
    }

    pub(super) fn set_focus_target(&mut self, t: FocusTarget) {
        self.focus_target = t;
        if t != FocusTarget::Panel {
            self.panel.borrow_mut().focus_visible = false;
        }
        if t == FocusTarget::Camera && self.cam_focus.is_none() {
            self.cam_focus = Some(CameraAction::View(self.presenter.readout().view.unwrap_or(ViewPreset::Front)));
        }
    }

    pub(super) fn camera_focusable(&self) -> bool {
        self.camera_widget_shown && self.cam_live() && !self.panel_open && self.camera_widget().is_ready()
    }

    /// Queues a panel action for the host and reports a selection the panel made on its own (a click, a key, or the
    /// host's availability changing under it). Choosing another environment clears the refusal banner.
    pub(super) fn after_panel(&mut self, a: Option<PanelAction>) {
        match a {
            None | Some(PanelAction::SelectEnvironment(_)) => {}
            Some(a) => {
                if self.panel_actions.len() < 64 {
                    self.panel_actions.push(a);
                }
            }
        }
        self.sync_selection();
    }

    pub(super) fn sync_selection(&mut self) {
        let sel = self.panel.borrow().selected();
        if sel != self.reported_env {
            self.reported_env = sel;
            self.world.refusal = None;
            if self.panel_actions.len() < 64 {
                self.panel_actions.push(PanelAction::SelectEnvironment(sel));
            }
        }
    }

    pub(super) fn panel_click(&mut self, mouse: Option<(f32, f32)>) {
        let Some(p) = mouse else { return };
        self.set_focus_target(FocusTarget::Panel);
        let (x, y) = (p.0 / self.scale, p.1 / self.scale);
        let area = self.studio_panel_area();
        let l = match self.panel_layout.borrow().as_ref() {
            Some(l) if l.area == area => l.clone(),
            _ => self.panel.borrow().layout(None, &self.world, area),
        };
        let a = self.panel.borrow_mut().click(&self.world, &l, x, y);
        self.after_panel(a);
    }

    /// One panel key. Back steps back inside the panel; with nowhere left to step it closes the panel, except while the
    /// world needs a decision (recovery required or a failed restore): then the last step is a no-op with a visible hint.
    pub(super) fn panel_key(&mut self, pk: PanelKey) {
        let at_top = pk == PanelKey::Back && self.panel.borrow().at_top();
        let blocked = at_top && self.world.blocks_panel_close();
        let a = self.panel.borrow_mut().key(&self.world, pk);
        self.after_panel(a);
        if blocked {
            self.note(PANEL_CLOSE_BLOCKED, Tone::Warn);
        } else if at_top {
            self.set_studio_panel_open(false);
        }
    }

    /// Back for the open panel (the Back key while it has focus, and a right click anywhere).
    pub(super) fn panel_back(&mut self) {
        if self.focus_target != FocusTarget::Panel {
            self.set_focus_target(FocusTarget::Panel);
        }
        self.panel_key(PanelKey::Back);
    }

    /// Keyboard / pad routing for the studio focus targets. True when the key was consumed.
    pub(super) fn route_studio_key(&mut self, k: Key) -> bool {
        if self.search_focus {
            return false;
        }
        if k == Key::StudioFocus {
            // a CLOSED panel is part of the cycle while the world needs the player (recovery, failed restore, active,
            // leaving): the focus key then reopens it, so a pad alone can always get back to Retry / Keep / Leave
            let panel = self.panel_open || self.world.needs_attention();
            let order = [(panel, FocusTarget::Panel), (self.camera_focusable(), FocusTarget::Camera), (true, FocusTarget::Browser)];
            let avail: Vec<FocusTarget> = order.iter().filter(|(ok, _)| *ok).map(|(_, t)| *t).collect();
            let i = avail.iter().position(|t| *t == self.focus_target).unwrap_or(avail.len() - 1);
            let next = avail[(i + 1) % avail.len()];
            if next == FocusTarget::Panel && !self.panel_open {
                self.set_studio_panel_open(true);
            } else {
                self.set_focus_target(next);
            }
            return true;
        }
        match self.focus_target {
            FocusTarget::Panel if self.panel_open => {
                let pk = match k {
                    Key::Up => PanelKey::Up,
                    Key::Down => PanelKey::Down,
                    Key::Accept => PanelKey::Accept,
                    // Back never falls through to the browser (it would discard a try-on preview): it steps back
                    // inside the panel, and closes the panel once there is nowhere left to step back to.
                    Key::Back => PanelKey::Back,
                    // every other key is consumed: the wardrobe is hidden behind the dock and must not act (Save, Undo,
                    // Redo, Reset, tabs, categories, variants, Fits, Left/Right ...)
                    _ => return true,
                };
                self.panel_key(pk);
                true
            }
            // the panel is open but the focus was moved off it (a click on the rail or the top bar): the covered
            // wardrobe still gets no key; Back only returns the focus to the panel, V cycles as usual
            FocusTarget::Browser if self.panel_open => {
                if k == Key::Back {
                    self.set_focus_target(FocusTarget::Panel);
                }
                true
            }
            FocusTarget::Camera if self.camera_focusable() => {
                let cur = self.cam_focus.unwrap_or(CameraAction::View(ViewPreset::Front));
                let l = camera_ui::layout(self.camera_area());
                match k {
                    Key::Left | Key::Right | Key::Up | Key::Down => {
                        let (dx, dy) = match k {
                            Key::Left => (-1, 0),
                            Key::Right => (1, 0),
                            Key::Up => (0, -1),
                            _ => (0, 1),
                        };
                        self.cam_focus = l.step(cur, dx, dy).or(Some(cur));
                    }
                    Key::Accept => self.camera_action(cur),
                    Key::Reset => self.camera_action(CameraAction::Reset),
                    // the triggers zoom while the camera has the focus; they must not also step the category
                    Key::CatPrev | Key::CatNext => {}
                    Key::Back => self.set_focus_target(FocusTarget::Browser),
                    _ => return false,
                }
                true
            }
            FocusTarget::Panel | FocusTarget::Camera => {
                // the target went away (panel closed, studio off): fall back to the browser
                self.focus_target = FocusTarget::Browser;
                false
            }
            FocusTarget::Browser => false,
        }
    }
}
