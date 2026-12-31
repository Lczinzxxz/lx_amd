//! Who the menu edits (owner 12-11), on the Character screen: the Me / Nearest NPC / Create NPC selector, the Jason /
//! Lucia edit swap with each lead's own Undo and saved looks, Keep NPC, the Create NPC and Play as NPC confirm cards
//! (Cancel focused, Back cancels, only the second button asks), Back to the lead, and the status wording. The App never
//! calls the world: everything it asks is read back from `take_target_asks`.

use std::sync::Arc;

use cac_core::models::ModelCatalog;
use cac_core::{Catalog, Gender};
use cac_ui::app::{App, Ctl, Input, Key, Tab};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::model_confirm::ConfirmButton;
use cac_ui::target_select::{self as ts, Action, Choice, Confirm, Current, TargetAsk, TargetView};
use cac_ui::text::Text;

const CLOTHES: &str = "1\tU\tHats & Caps\tAlpha Hat\n5\tF\tShoes\tBoot\n6\tU\tJackets & Coats\tDenim Jacket\n";
const MODELS: &str = "# c\n\
    0x6b13b6b43f959856\tplayer_story000_00\tLucia\tplayer\tplayer\tkerosene,menyoo\n\
    0xfbf1dae41545b75d\tplayer_story000_01\tJason\tplayer\tplayer\tmenyoo\n\
    0x0000000000000043\ta_m_y_beach_00\tBeach Guy\tped\tnpc\tmenyoo\n";
const BEACH: u64 = 0x43;

struct Rig {
    app: App,
    cv: Canvas,
    mouse: Option<(f32, f32)>,
}

fn rig() -> Rig {
    let catalog = Arc::new(Catalog::from_tsv(CLOTHES).unwrap());
    let mut backend = MockBackend::new(catalog, &[6], Gender::Female);
    backend.game_mut().slow = false;
    let mut app = App::new(Box::new(backend), Text::embedded().expect("font"), Gender::Female);
    app.set_model_catalog(&ModelCatalog::from_tsv(MODELS).unwrap());
    let mut r = Rig { app, cv: Canvas::new(1920, 1080), mouse: None };
    r.app.set_target_view(lead_view(false, false));
    r.step(|_| {});
    r
}

fn lead_view(male: bool, partner: bool) -> TargetView {
    TargetView { available: true, current: Some(Current::Lead { male, partner }), played: Some(Gender::Female), ..TargetView::default() }
}

impl Rig {
    fn step(&mut self, f: impl FnOnce(&mut Input)) {
        let mut i = Input { mouse: self.mouse, dt_ms: 16, ..Input::default() };
        f(&mut i);
        self.app.frame(&i, &mut self.cv);
    }
    fn idle(&mut self, n: usize) {
        for _ in 0..n {
            self.step(|_| {});
        }
    }
    fn goto(&mut self, t: Tab) {
        self.mouse = Some(self.app.tab_pos(t));
        self.idle(2);
        self.step(|i| i.click = true);
        self.idle(3);
    }
    fn click_at(&mut self, p: (f32, f32)) {
        self.mouse = Some(p);
        self.idle(1);
        self.step(|i| i.click = true);
        self.mouse = None;
        self.idle(1);
    }
    fn click_ctl(&mut self, c: Ctl) {
        let p = self.app.ctl_pos(c).unwrap_or_else(|| panic!("{c:?} not on screen"));
        self.click_at(p);
    }
    fn key(&mut self, k: Key) {
        self.step(move |i| {
            i.pad = true;
            i.keys = vec![k];
        });
    }
}

#[test]
fn the_selector_asks_for_me_and_the_nearest_person() {
    let mut r = rig();
    r.goto(Tab::Character);
    for c in [Choice::Me, Choice::Nearest, Choice::Create] {
        assert!(r.app.ctl_pos(Ctl::Target(c)).is_some(), "{c:?} shown");
    }
    assert!(r.app.ctl_pos(Ctl::TargetAction(Action::SwapLead)).is_some(), "the lead swap is shown on Me");
    assert!(r.app.controls_inside_panel());
    r.click_ctl(Ctl::Target(Choice::Nearest));
    assert_eq!(r.app.take_target_asks(), vec![TargetAsk::Select(Choice::Nearest)]);
    assert_eq!(r.app.target_choice(), Choice::Nearest);
    // a person: Play as NPC, no Keep (only for a person we created), no swap
    assert!(r.app.ctl_pos(Ctl::TargetAction(Action::PlayNpc)).is_some());
    assert!(r.app.ctl_pos(Ctl::TargetAction(Action::KeepNpc)).is_none());
    assert!(r.app.ctl_pos(Ctl::TargetAction(Action::SwapLead)).is_none());
    r.click_ctl(Ctl::Target(Choice::Me));
    assert_eq!(r.app.take_target_asks(), vec![TargetAsk::Select(Choice::Me)]);
    // the host refuses (falls back to Me): the selector follows the host
    r.click_ctl(Ctl::Target(Choice::Nearest));
    r.app.set_target_view(TargetView { current: Some(Current::Nearest), npc_model: BEACH, ..lead_view(false, false) });
    r.app.set_target_view(lead_view(false, false));
    assert_eq!(r.app.target_choice(), Choice::Me);
}

#[test]
fn create_npc_needs_a_model_and_a_confirm() {
    let mut r = rig();
    r.goto(Tab::Character);
    // no model chosen yet: the list opens, nothing is asked
    r.click_ctl(Ctl::Target(Choice::Create));
    assert!(r.app.take_target_asks().is_empty());
    assert!(r.app.model_browser_open());
    assert!(r.app.target_confirm_open().is_none());
    let row = r.app.model_browser().visible().iter().position(|e| e.key == BEACH).unwrap();
    let p = r.app.model_browser_row_pos(row).expect("row laid out");
    r.click_at(p);
    r.app.set_model_browser_open(false);
    r.idle(2);
    // with the model chosen: the confirm card, Cancel focused
    r.click_ctl(Ctl::Target(Choice::Create));
    assert_eq!(r.app.target_confirm_open(), Some(&Confirm::Create { key: BEACH, name: "Beach Guy".into() }));
    assert_eq!(r.app.target_confirm_focus(), Some(ConfirmButton::Keep));
    // A on the default (Cancel) and Back change nothing
    r.key(Key::Accept);
    assert!(r.app.target_confirm_open().is_none());
    assert!(r.app.take_target_asks().is_empty());
    r.click_ctl(Ctl::Target(Choice::Create));
    r.key(Key::Back);
    assert!(r.app.take_target_asks().is_empty());
    // the card covers the screen: a click on the selector behind it is not a selection
    r.click_ctl(Ctl::Target(Choice::Create));
    let behind = r.app.ctl_pos(Ctl::Target(Choice::Me)).unwrap();
    r.click_at(behind);
    assert!(r.app.take_target_asks().is_empty());
    // Create (mouse on its button) asks once
    let yes = r.app.target_confirm_pos(ConfirmButton::Apply).expect("card shown");
    r.click_at(yes);
    assert_eq!(r.app.take_target_asks(), vec![TargetAsk::CreateNpc { key: BEACH }]);
    assert_eq!(r.app.target_choice(), Choice::Create);
    // the host made the person: Keep NPC and Play as NPC
    r.app.set_target_view(TargetView { current: Some(Current::Created), npc_model: BEACH, ..lead_view(false, false) });
    r.idle(2);
    r.click_ctl(Ctl::TargetAction(Action::KeepNpc));
    assert_eq!(r.app.take_target_asks(), vec![TargetAsk::KeepNpc]);
    r.app.set_target_view(TargetView { current: Some(Current::Created), npc_model: BEACH, kept: true, ..lead_view(false, false) });
    r.idle(2);
    assert!(r.app.ctl_pos(Ctl::TargetAction(Action::KeepNpc)).is_none(), "kept: no second Keep");
}

#[test]
fn play_as_npc_asks_first_and_back_returns() {
    let mut r = rig();
    r.goto(Tab::Character);
    r.click_ctl(Ctl::Target(Choice::Nearest));
    let _ = r.app.take_target_asks();
    // nothing stands yet: no card
    r.app.set_target_view(TargetView { current: None, busy: true, ..lead_view(false, false) });
    r.idle(1);
    r.click_ctl(Ctl::TargetAction(Action::PlayNpc));
    assert!(r.app.target_confirm_open().is_none());
    r.app.set_target_view(TargetView { current: Some(Current::Nearest), npc_model: BEACH, ..lead_view(false, false) });
    r.idle(1);
    r.click_ctl(Ctl::TargetAction(Action::PlayNpc));
    let c = r.app.target_confirm_open().cloned().expect("confirm shown");
    assert_eq!(c, Confirm::PlayAs { name: "Beach Guy".into() });
    assert!(c.body().contains("Do not save while playing as an NPC"));
    // pad: move to Play, A
    r.key(Key::Right);
    assert_eq!(r.app.target_confirm_focus(), Some(ConfirmButton::Apply));
    r.key(Key::Accept);
    assert_eq!(r.app.take_target_asks(), vec![TargetAsk::PlayAsNpc]);
    // playing: the way back, and the other lead without it
    r.app.set_target_view(TargetView { current: Some(Current::Lead { male: false, partner: false }), playing_npc: true, played: None, ..lead_view(false, false) });
    r.idle(2);
    // Lucia plays as a man: the button still offers Jason
    r.app.set_edited_lead(Gender::Male);
    assert!(!r.app.edited_lead_male());
    r.click_ctl(Ctl::TargetAction(Action::SwapLead));
    assert_eq!(r.app.take_target_asks(), vec![TargetAsk::SwapLead], "the person played stays on");
    r.click_ctl(Ctl::TargetAction(Action::PlayBack));
    assert_eq!(r.app.take_target_asks(), vec![TargetAsk::SwitchBack]);
}

#[test]
fn each_lead_keeps_its_own_undo_and_saved_looks() {
    let mut r = rig();
    r.goto(Tab::Character);
    r.click_ctl(Ctl::TargetAction(Action::SwapLead));
    assert_eq!(r.app.take_target_asks(), vec![TargetAsk::SwapLead]);
    // Lucia's state: a saved look and something to undo
    r.app.saved.push(("Lucia look".into(), r.app.status_view().committed.clone()));
    let lucia_saved = r.app.saved.len();
    // the host now edits Jason (the other lead)
    r.app.set_edited_lead(Gender::Male);
    r.app.set_target_view(lead_view(true, true));
    r.idle(2);
    assert!(r.app.saved.is_empty(), "Jason starts with his own (empty) saved looks");
    assert!(!r.app.can_undo_now());
    r.app.saved.push(("Jason look".into(), r.app.status_view().committed.clone()));
    // back to Lucia: hers come back, Jason's are kept
    r.app.set_edited_lead(Gender::Female);
    assert_eq!(r.app.saved.len(), lucia_saved);
    assert_eq!(r.app.saved[0].0, "Lucia look");
    r.app.set_edited_lead(Gender::Male);
    assert_eq!(r.app.saved.len(), 1);
    assert_eq!(r.app.saved[0].0, "Jason look");
    // the swap button names the lead not edited now
    r.idle(2);
    assert!(r.app.ctl_pos(Ctl::TargetAction(Action::SwapLead)).is_some());
    assert_eq!(ts::action_label(Action::SwapLead, true, None), "Edit Lucia");
    assert_eq!(ts::action_label(Action::SwapLead, false, None), "Edit Jason");
}

#[test]
fn nothing_is_asked_without_the_preview_copy() {
    let mut r = rig();
    r.app.set_target_view(TargetView::default());
    r.goto(Tab::Character);
    r.click_ctl(Ctl::Target(Choice::Nearest));
    r.click_ctl(Ctl::TargetAction(Action::SwapLead));
    assert!(r.app.take_target_asks().is_empty());
    assert!(r.app.note_text().is_some_and(|n| n.contains("preview_copy")), "{:?}", r.app.note_text());
}

#[test]
fn closing_the_menu_drops_a_half_answered_card() {
    let mut r = rig();
    r.goto(Tab::Character);
    r.app.set_target_view(TargetView { current: Some(Current::Nearest), npc_model: BEACH, ..lead_view(false, false) });
    r.click_ctl(Ctl::Target(Choice::Nearest));
    r.click_ctl(Ctl::TargetAction(Action::PlayNpc));
    assert!(r.app.target_confirm_open().is_some());
    r.app.on_close();
    assert!(r.app.target_confirm_open().is_none());
    assert_eq!(r.app.take_target_asks(), vec![TargetAsk::Select(Choice::Nearest)], "only the selection, no Play");
    assert_eq!(r.app.target_choice(), Choice::Me);
}

#[test]
fn the_status_line_says_what_happens_to_the_target() {
    let v = |c: Current| TargetView { available: true, current: Some(c), ..TargetView::default() };
    assert!(ts::status_line(&v(Current::Lead { male: false, partner: true }), "x").contains("Wear dresses Lucia at once"));
    assert!(ts::status_line(&v(Current::Lead { male: true, partner: false }), "x").contains("Editing Jason (you)"));
    assert!(ts::status_line(&v(Current::Nearest), "Beach Guy").contains("stay in the world"));
    assert!(ts::status_line(&v(Current::Created), "Beach Guy").contains("unless you press Keep NPC"));
    assert!(ts::status_line(&TargetView { kept: true, ..v(Current::Created) }, "Beach Guy").contains("Kept"));
    assert!(ts::status_line(&TargetView::default(), "").contains("preview_copy"));
    assert!(ts::status_line(&TargetView { busy: true, ..v(Current::Nearest) }, "").contains("Getting ready"));
    for c in [Current::Nearest, Current::Created, Current::Lead { male: true, partner: true }] {
        let s = ts::status_line(&v(c), "Beach Guy");
        assert!(!s.contains('\u{2014}') && !s.contains('\u{2013}'), "no dashes: {s}");
    }
    for c in [Confirm::Create { key: 1, name: "A".into() }, Confirm::PlayAs { name: "A".into() }] {
        assert!(!c.body().contains('\u{2014}') && !c.title().contains('\u{2014}'));
    }
}

#[test]
fn restore_original_takes_the_appearance_look_off_and_back() {
    let mut r = rig();
    r.goto(Tab::Character);
    assert!(r.app.ctl_pos(Ctl::TargetAction(Action::RestoreLook)).is_none(), "no look, no Restore Original");
    // Lucia wears Vicki's look (findings/DV-appearance-swap.md)
    r.app.set_target_view(TargetView { look: Some((true, "Vicki".into())), ..lead_view(false, false) });
    r.idle(2);
    assert!(r.app.ctl_pos(Ctl::TargetAction(Action::SwapLead)).is_some(), "the lead swap stays");
    r.click_ctl(Ctl::TargetAction(Action::RestoreLook));
    assert_eq!(r.app.take_target_asks(), vec![TargetAsk::RestoreLook]);
    assert_eq!(ts::action_label(Action::RestoreLook, false, None), "Restore Original");
    // restored: the button puts the look back on
    let v = TargetView { look: Some((false, "Vicki".into())), ..lead_view(false, false) };
    assert_eq!(ts::action_text(Action::WearLook, false, &v), "Wear Vicki's look");
    r.app.set_target_view(v);
    r.idle(2);
    assert!(r.app.ctl_pos(Ctl::TargetAction(Action::RestoreLook)).is_none());
    r.click_ctl(Ctl::TargetAction(Action::WearLook));
    assert_eq!(r.app.take_target_asks(), vec![TargetAsk::WearLook]);
}

#[test]
fn take_off_everything_and_stay_undressed_are_the_played_leads() {
    let mut r = rig();
    r.goto(Tab::Character);
    assert!(r.app.ctl_pos(Ctl::TargetAction(Action::TakeOffAll)).is_none(), "the host offers nothing: no buttons");
    let v = TargetView { undress: Some(false), ..lead_view(false, false) };
    assert_eq!(ts::action_text(Action::StayUndressed, false, &v), "Stay Undressed: Off");
    r.app.set_target_view(v);
    r.idle(2);
    r.click_ctl(Ctl::TargetAction(Action::TakeOffAll));
    assert_eq!(r.app.take_target_asks(), vec![TargetAsk::TakeOffAll]);
    r.click_ctl(Ctl::TargetAction(Action::StayUndressed));
    assert_eq!(r.app.take_target_asks(), vec![TargetAsk::StayUndressed]);
    let on = TargetView { undress: Some(true), ..lead_view(false, false) };
    assert_eq!(ts::action_text(Action::StayUndressed, false, &on), "Stay Undressed: On");
    // not for a person
    let npc = TargetView { current: Some(Current::Nearest), undress: Some(false), ..lead_view(false, false) };
    assert!(!ts::actions(Choice::Nearest, &npc).iter().flatten().any(|a| matches!(a, Action::TakeOffAll | Action::StayUndressed)));
}

#[test]
fn fix_illegal_combination_and_remove_kit_are_the_played_leads() {
    let mut r = rig();
    r.goto(Tab::Character);
    assert!(r.app.ctl_pos(Ctl::TargetAction(Action::FixCombination)).is_none(), "the host offers nothing: no buttons");
    let v = TargetView { undress: Some(false), ..lead_view(false, false) };
    assert_eq!(ts::action_text(Action::FixCombination, false, &v), "Fix Illegal Combination");
    assert_eq!(ts::action_text(Action::RemoveKit, false, &v), "Remove Kit");
    r.app.set_target_view(v);
    r.idle(2);
    r.click_ctl(Ctl::TargetAction(Action::FixCombination));
    assert_eq!(r.app.take_target_asks(), vec![TargetAsk::FixCombination]);
    r.click_ctl(Ctl::TargetAction(Action::RemoveKit));
    assert_eq!(r.app.take_target_asks(), vec![TargetAsk::RemoveKit]);
    let partner = lead_view(true, true);
    assert!(ts::actions(Choice::Me, &partner).iter().flatten().any(|a| matches!(a, Action::FixCombination)));
    assert!(ts::actions(Choice::Me, &partner).iter().flatten().any(|a| matches!(a, Action::RemoveKit)));
    let npc = TargetView { current: Some(Current::Nearest), undress: Some(false), ..lead_view(false, false) };
    assert!(!ts::actions(Choice::Nearest, &npc).iter().flatten().any(|a| matches!(a, Action::FixCombination | Action::RemoveKit)));
}
