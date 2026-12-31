use super::*;

// ---- who the menu edits (owner 12-11, `target_select`)
impl App {
    /// What the host reports about the target (each tick). The selector follows the host when it says otherwise
    /// (a refused target falls back to Me).
    pub fn set_target_view(&mut self, v: TargetView) {
        if v == self.target_view {
            return;
        }
        if let (Some(now), Some(before)) = (v.choice(), self.target_view.choice()) {
            if now != before && !v.busy {
                self.target_asked = now;
            }
        }
        self.target_view = v;
    }

    pub fn target_view(&self) -> &TargetView {
        &self.target_view
    }

    /// The selector's lit choice.
    pub fn target_choice(&self) -> Choice {
        self.target_asked
    }

    /// The asks since the last call, oldest first (at most 16 are held).
    pub fn take_target_asks(&mut self) -> Vec<TargetAsk> {
        std::mem::take(&mut self.target_asks)
    }

    pub(super) fn push_target_ask(&mut self, a: TargetAsk) {
        if self.target_asks.len() < 16 {
            self.target_asks.push(a);
        }
    }

    /// The Create NPC / Play as NPC confirm card is shown (its focused button).
    pub fn target_confirm_focus(&self) -> Option<ConfirmButton> {
        self.target_confirm.as_ref().map(|c| c.1)
    }

    pub fn target_confirm_open(&self) -> Option<&Confirm> {
        self.target_confirm.as_ref().map(|c| &c.0)
    }

    /// Canvas-pixel centre of a confirm button (scripted drivers and tests).
    pub fn target_confirm_pos(&self, b: ConfirmButton) -> Option<(f32, f32)> {
        self.target_confirm.as_ref()?;
        let r = self.wear_confirm_layout().rect_of(b);
        Some(((r.x + r.w / 2.0) * self.scale, (r.y + r.h / 2.0) * self.scale))
    }

    /// The display name of a model key from the model list (else its key).
    pub(crate) fn model_name(&self, key: u64) -> String {
        self.mbrowser.borrow().entry(key).map_or_else(|| format!("Model {key:#x}"), |e| e.name.clone())
    }

    /// The name the status line gives the edited person.
    pub(crate) fn npc_name(&self) -> String {
        if self.target_view.npc_model == 0 { "this person".into() } else { self.model_name(self.target_view.npc_model) }
    }

    pub(super) fn target_choose(&mut self, c: Choice) {
        if !self.target_view.available {
            self.note("Changing who you edit needs the preview copy (preview_copy = on).", Tone::Warn);
            return;
        }
        match c {
            Choice::Me | Choice::Nearest => {
                self.target_asked = c;
                self.push_target_ask(TargetAsk::Select(c));
                self.note(if c == Choice::Me { "Editing your own character." } else { "Looking for the nearest person..." }, Tone::Active);
            }
            Choice::Create => {
                // the person's model: the one selected in Models (the existing model list)
                let pick = self.browser_selection().filter(|(_, k)| !matches!(k, Some(Kind::Vehicle)));
                match pick {
                    Some((key, _)) => {
                        let name = self.model_name(key);
                        self.target_confirm = Some((Confirm::Create { key, name }, ConfirmButton::Keep));
                        self.search_focus = false;
                    }
                    None => {
                        self.set_model_browser_open(true);
                        self.note("Choose the person's model in the list, close it (B), then press Create NPC again.", Tone::Neutral);
                    }
                }
            }
        }
    }

    /// The in-mod test suite's `action` step: a Character-screen action by its button label (testkit builds only).
    #[cfg(feature = "testkit")]
    pub fn run_target_action(&mut self, label: &str) -> bool {
        match ts::Action::ALL.iter().find(|a| ts::action_key(**a) == label) {
            Some(a) => {
                self.target_action(*a);
                true
            }
            None => false,
        }
    }

    /// The lead edited is Jason. Not the body on screen: Lucia may play as a man.
    pub fn edited_lead_male(&self) -> bool {
        match self.target_view.current {
            Some(ts::Current::Lead { male, .. }) => male,
            _ => self.body == Gender::Male,
        }
    }

    pub(super) fn target_action(&mut self, a: ts::Action) {
        match a {
            ts::Action::SwapLead => {
                if !self.target_view.available {
                    self.note("Editing the other lead needs the preview copy (preview_copy = on).", Tone::Warn);
                    return;
                }
                self.target_asked = Choice::Me;
                self.push_target_ask(TargetAsk::SwapLead);
                self.note(&format!("Switching to {}...", if self.edited_lead_male() { "Lucia" } else { "Jason" }), Tone::Active);
            }
            ts::Action::KeepNpc => {
                self.push_target_ask(TargetAsk::KeepNpc);
            }
            ts::Action::PlayNpc => {
                if self.target_view.current.is_none_or(|c| matches!(c, ts::Current::Lead { .. })) {
                    self.note("Play as NPC: wait until the person stands in front of you.", Tone::Warn);
                    return;
                }
                let name = self.npc_name();
                self.target_confirm = Some((Confirm::PlayAs { name }, ConfirmButton::Keep));
                self.search_focus = false;
            }
            ts::Action::PlayBack => {
                self.push_target_ask(TargetAsk::SwitchBack);
                self.note("Switching back...", Tone::Active);
            }
            ts::Action::TakeOffAll => {
                self.push_target_ask(TargetAsk::TakeOffAll);
            }
            ts::Action::StayUndressed => {
                self.push_target_ask(TargetAsk::StayUndressed);
            }
            ts::Action::RestoreLook => {
                self.push_target_ask(TargetAsk::RestoreLook);
                self.note("Restoring the original look...", Tone::Active);
            }
            ts::Action::WearLook => {
                self.push_target_ask(TargetAsk::WearLook);
                self.note("Putting the look on...", Tone::Active);
            }
            ts::Action::CopyNpc => {
                self.push_target_ask(TargetAsk::CopyNpc);
                self.note("Copying the nearest person...", Tone::Active);
            }
            ts::Action::DressLikeMe => {
                self.push_target_ask(TargetAsk::DressLikeMe);
                self.note("Dressing the nearest person...", Tone::Active);
            }
            ts::Action::SaveNpc => self.push_target_ask(TargetAsk::SaveNpc),
            ts::Action::FixCombination => self.push_target_ask(TargetAsk::FixCombination),
            ts::Action::RemoveKit => self.push_target_ask(TargetAsk::RemoveKit),
        }
    }

    pub(super) fn answer_target(&mut self, b: ConfirmButton) {
        let Some((c, _)) = self.target_confirm.take() else { return };
        if b == ConfirmButton::Apply {
            if let Confirm::Create { .. } = c {
                self.target_asked = Choice::Create;
            }
            self.push_target_ask(c.ask());
            self.note(if matches!(c, Confirm::Create { .. }) { "Creating the person..." } else { "Switching to this person..." }, Tone::Active);
        } else {
            self.note("Nothing changed.", Tone::Neutral);
        }
    }

    /// This frame's input while the confirm card is shown: only the card hears it (as the Wear card).
    pub(super) fn handle_target_confirm_input(&mut self, input: &Input) {
        for k in &input.keys {
            let Some(f) = self.target_confirm.as_ref().map(|c| c.1) else { return };
            match k {
                Key::Left | Key::Right | Key::Up | Key::Down | Key::TabNext | Key::TabPrev => {
                    self.device = Device::Pad;
                    if let Some(c) = self.target_confirm.as_mut() {
                        c.1 = if f == ConfirmButton::Apply { ConfirmButton::Keep } else { ConfirmButton::Apply };
                    }
                }
                Key::Accept => self.answer_target(f),
                Key::Back => self.answer_target(ConfirmButton::Keep),
                _ => {}
            }
        }
        if self.target_confirm.is_none() {
            return;
        }
        if input.right_click {
            self.answer_target(ConfirmButton::Keep);
        } else if input.click {
            if let Some((x, y)) = input.mouse.map(|(x, y)| (x / self.scale, y / self.scale)) {
                if let Some(b) = model_confirm::hit(&self.wear_confirm_layout(), x, y) {
                    self.answer_target(b);
                }
            }
        }
    }

    /// The lead the menu edits (the host: the played lead when the menu opens, the other lead after the swap). Each
    /// lead keeps its own Undo / Redo, saved looks and look in this menu: switching stores one and brings the other
    /// back (owner 12-11: "edit both of them at once and save looks for each").
    pub fn set_edited_lead(&mut self, lead: Gender) {
        if lead == self.body {
            return;
        }
        let old = self.body;
        let st = LeadState {
            undo: std::mem::take(&mut self.undo),
            redo: std::mem::take(&mut self.redo),
            committed: Some(self.view.committed.clone()),
            saved: std::mem::take(&mut self.saved),
            look_sel: self.look_sel,
            look_name: std::mem::take(&mut self.look_name),
            baseline: self.baseline.take(),
            saved_host_baseline: self.saved_host_baseline.take(),
            wore_this_session: self.wore_this_session,
        };
        match self.lead_book.iter_mut().find(|(g, _)| *g == old) {
            Some(e) => e.1 = st,
            None => self.lead_book.push((old, st)),
        }
        let back = self.lead_book.iter().position(|(g, _)| *g == lead).map(|i| self.lead_book.remove(i).1);
        let st = back.unwrap_or_default();
        self.undo = st.undo;
        self.redo = st.redo;
        self.saved = st.saved;
        self.look_sel = st.look_sel.min(self.saved.len().min(LOOKS_SHOWN).saturating_sub(1));
        self.look_name = if st.look_name.trim().is_empty() { next_look_name(&self.saved) } else { st.look_name };
        self.baseline = st.baseline;
        self.saved_host_baseline = st.saved_host_baseline;
        self.wore_this_session = st.wore_this_session;
        self.confirm_delete = None;
        if let Some(c) = st.committed {
            self.last_committed = c.clone();
            self.backend.set_committed(c);
        }
        self.sent = None;
        self.pending_click = None;
        self.set_body(lead);
        self.dirty = true;
    }
}
