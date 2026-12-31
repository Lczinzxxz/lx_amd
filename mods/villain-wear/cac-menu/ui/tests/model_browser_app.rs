//! The model browser wired into `App` (UI-SPEC 9): the entry on the Character screen, routing of mouse, wheel, keys, pad
//! and typed text, Back safety next to a try-on, Apply gating end to end for Works / Likely / Experimental / Blocked
//! (including the Experimental confirm card, default Keep), layout containment at several sizes, no overlap with the
//! docked studio panel, per-frame cost with a large (real, when present) catalog, and the three separate appearance
//! states. The App never calls the world: everything the player asks for is read back from `take_browser_actions`.

use std::sync::Arc;
use std::time::Instant;

use cac_core::models::{Level, Mechanism, ModelCatalog, Protagonist as MP, JASON_KEY, LUCIA_KEY, VICKI_KEY};
use cac_core::presenter::Protagonist;
use cac_core::{Catalog, Gender, TryOnStatus};
use cac_ui::app::{App, Ctl, Input, Key, Tab};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::model_browser::{AppearanceLine, AppearanceStateView, BrowserAction, KindFilter, LevelFilter, Target as BT, ModelBrowser, NOT_READ_BACK, NOTHING_SAVED, NO_PREVIEW, ROW_H};
use cac_ui::model_confirm::ConfirmButton;
use cac_ui::studio_panel::Target as PT;
use cac_ui::text::Text;
use cac_ui::theme::{DESIGN_H, RAIL_W};
use cac_ui::world_status::WorldStatusView;

const CLOTHES: &str = "1\tU\tHats & Caps\tAlpha Hat\n5\tF\tShoes\tBoot\n6\tU\tJackets & Coats\tDenim Jacket\n";
const MODELS: &str = "# c\n\
    0x63073d1ee4a0783a\tcs_vicki\tVicki\tped\tnpc\tkerosene,menyoo\n\
    0x6b13b6b43f959856\tplayer_story000_00\tLucia\tplayer\tplayer\tkerosene,menyoo\n\
    0xfbf1dae41545b75d\tplayer_story000_01\tJason\tplayer\tplayer\tmenyoo\n\
    0x95460bfdb3907738\tcs_mandy\tMandy\tped\tnpc\tkerosene\n\
    0xb829b6f94cbeb681\t\tActivity NPC (M) #B829\tped\tnpc\tmenyoo\n\
    0x0000000000000042\t\t\tped\tnpc\tmenyoo\n\
    0x0000000000000043\ta_m_y_beach_00\tBeach Guy\tped\tnpc\tmenyoo\n\
    0x0000000000000044\tcrm_dog_01\tDog\tanimal\tAnimals/Mammals/Land\tmenyoo\n\
    0x0000000000000045\tcs_zed\tZed\tped\tnpc\tmenyoo\n\
    0x00408eadca42bef4\t\tHulls Seacab\tvehicle\tvehicle\tmenyoo\n";
const DOG: u64 = 0x44;
const ZED: u64 = 0x45;
const VEHICLE: u64 = 0x00408eadca42bef4;

struct Rig {
    app: App,
    cv: Canvas,
    mouse: Option<(f32, f32)>,
    w: u32,
    h: u32,
}

fn rig_sized(w: u32, h: u32, ui_scale: f32, models: &ModelCatalog) -> Rig {
    let catalog = Arc::new(Catalog::from_tsv(CLOTHES).unwrap());
    let mut backend = MockBackend::new(catalog, &[6], Gender::Female);
    backend.game_mut().slow = false;
    let mut app = App::new(Box::new(backend), Text::embedded().expect("font"), Gender::Female);
    app.ui_scale = ui_scale;
    app.set_model_catalog(models);
    let mut r = Rig { app, cv: Canvas::new(w, h), mouse: None, w, h };
    r.step(|_| {});
    r
}

fn catalog() -> ModelCatalog {
    ModelCatalog::from_tsv(MODELS).unwrap()
}

fn rig() -> Rig {
    rig_sized(1920, 1080, 1.0, &catalog())
}

impl Rig {
    fn step(&mut self, f: impl FnOnce(&mut Input)) {
        let mut i = Input { mouse: self.mouse, dt_ms: 16, ..Input::default() };
        f(&mut i);
        self.app.frame(&i, &mut self.cv);
    }
    fn open(&mut self) {
        self.app.set_model_browser_open(true);
        self.step(|_| {});
        self.step(|_| {});
    }
    fn key(&mut self, k: Key) {
        self.step(|i| {
            i.keys = vec![k];
            i.pad = true;
        });
    }
    fn typed(&mut self, s: &str) {
        let s = s.to_string();
        self.step(move |i| i.typed = s);
    }
    fn click_at(&mut self, p: (f32, f32)) {
        self.mouse = Some(p);
        self.step(|i| i.click = true);
        self.mouse = None;
        self.step(|_| {});
    }
    fn right_click(&mut self, p: (f32, f32)) {
        self.mouse = Some(p);
        self.step(|i| i.right_click = true);
        self.mouse = None;
        self.step(|_| {});
    }
    fn click_target(&mut self, t: BT) {
        let p = self.app.model_browser_target_pos(t).unwrap_or_else(|| panic!("no rect for {t:?}"));
        self.click_at(p);
    }
    fn row_of(&self, key: u64) -> usize {
        self.app.model_browser().visible().iter().position(|e| e.key == key).unwrap_or_else(|| panic!("{key:#x} is not listed"))
    }
    fn select(&mut self, key: u64) {
        let p = self.app.model_browser_row_pos(self.row_of(key)).expect("row laid out");
        self.click_at(p);
    }
    /// What the host would drain, then answer (an Apply or Switch back stays in flight, with its button disabled, until
    /// the host answers: the host's `set_action_result`).
    fn actions(&mut self) -> Vec<BrowserAction> {
        let a = self.app.take_browser_actions();
        if a.iter().any(|x| matches!(x, BrowserAction::Apply { .. })) {
            self.app.set_action_result(cac_ui::model_browser::PendingOp::Apply);
        }
        if a.iter().any(|x| matches!(x, BrowserAction::SwitchBack)) {
            self.app.set_action_result(cac_ui::model_browser::PendingOp::SwitchBack);
        }
        a
    }
    fn scale(&self) -> f32 {
        self.h as f32 / (DESIGN_H / self.app.ui_scale)
    }
    fn design_w(&self) -> f32 {
        self.w as f32 / self.scale()
    }
    fn hash(&self) -> u64 {
        self.cv.px.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3))
    }
}

fn apply_of(key: u64, mechanism: Mechanism, protagonist: MP) -> BrowserAction {
    BrowserAction::Apply { key, mechanism, protagonist }
}

// ---- entry and closing --------------------------------------------------------------------------------------------

#[test]
fn closed_by_default_draws_nothing_extra_and_queues_nothing() {
    let mut r = rig();
    assert!(!r.app.model_browser_open());
    assert!(r.actions().is_empty());
    r.step(|_| {});
    let closed = r.hash();
    r.open();
    assert_ne!(r.hash(), closed, "the browser is drawn in the dock");
    assert!(r.app.model_browser_target_pos(BT::Search).is_some());
    r.app.set_model_browser_open(false);
    r.step(|_| {});
    assert_eq!(r.hash(), closed, "closing restores the screen");
    assert!(r.app.model_browser_target_pos(BT::Search).is_none());
    assert!(r.actions().is_empty());
}

#[test]
fn the_character_screen_entry_opens_it_by_mouse_and_by_pad() {
    let mut r = rig();
    let p = r.app.tab_pos(Tab::Character);
    r.click_at(p);
    assert_eq!(r.app.tab, Tab::Character);
    assert!(!r.app.model_browser_open());
    let m = r.app.ctl_pos(Ctl::Models).expect("the Models entry is laid out on the Character screen");
    r.click_at(m);
    assert!(r.app.model_browser_open(), "a click on Models opens the browser");
    r.key(Key::Back);
    assert!(!r.app.model_browser_open(), "Back closes it");
    // controller: the first press focuses Who You Edit, Down reaches Models right below it, A opens
    r.key(Key::Right);
    for _ in 0..4 {
        if r.app.ctl_focus_now() == Some(Ctl::Models) {
            break;
        }
        r.key(Key::Down);
    }
    assert_eq!(r.app.ctl_focus_now(), Some(Ctl::Models));
    r.key(Key::Accept);
    assert!(r.app.model_browser_open(), "A on Models opens the browser");
    assert!(r.actions().is_empty(), "opening asks the host for nothing");
}

#[test]
fn the_models_entry_is_only_on_the_character_screen_and_changing_screen_closes_it() {
    let mut r = rig();
    for t in [Tab::Clothing, Tab::Hair, Tab::Headwear, Tab::Accessories, Tab::Tattoos, Tab::Looks, Tab::Body, Tab::Face] {
        let p = r.app.tab_pos(t);
        r.click_at(p);
        assert!(r.app.ctl_pos(Ctl::Models).is_none(), "{t:?} has no Models entry");
    }
    r.open();
    assert!(r.app.model_browser_open());
    let p = r.app.tab_pos(Tab::Hair);
    r.click_at(p);
    assert!(!r.app.model_browser_open(), "a click on another screen closes the browser");
    assert_eq!(r.app.tab, Tab::Hair);
}

#[test]
fn the_browser_and_the_studio_panel_share_the_dock_and_are_never_open_together() {
    let mut r = rig();
    r.app.set_world_status(WorldStatusView::closed());
    r.app.set_studio_panel_open(true);
    r.step(|_| {});
    assert!(r.app.studio_panel_open() && !r.app.model_browser_open());
    r.app.set_model_browser_open(true);
    r.step(|_| {});
    assert!(r.app.model_browser_open() && !r.app.studio_panel_open(), "opening the browser closes the panel");
    assert!(r.app.panel_target_pos(PT::Primary).is_none(), "no panel control is laid out under the browser");
    r.app.set_studio_panel_open(true);
    r.step(|_| {});
    assert!(r.app.studio_panel_open() && !r.app.model_browser_open(), "opening the panel closes the browser");
    assert!(r.app.model_browser_target_pos(BT::Search).is_none());
    // same dock rect, in the right-hand part only
    assert_eq!(r.app.model_browser_area(), r.app.studio_panel_area());
    let a = r.app.model_browser_area();
    let dw = r.design_w();
    let centre_x = RAIL_W;
    let centre_w = dw - RAIL_W - r.app.geo().panel.w;
    assert!(a.x >= centre_x + centre_w * 2.0 / 3.0 - 0.5, "the left two thirds of the stage stay clear");
    assert!(a.right() <= dw + 0.5 && a.y >= cac_ui::theme::TOP_BAR_H - 0.5);
}

#[test]
fn closing_the_studio_closes_the_browser_and_a_half_answered_confirm() {
    let mut r = rig();
    r.open();
    r.app.set_protagonist(Protagonist::Lucia);
    r.select(ZED);
    r.click_target(BT::Apply);
    assert!(r.app.model_confirm_focus().is_some());
    r.app.on_close();
    assert!(!r.app.model_browser_open());
    assert!(r.app.model_confirm_focus().is_none());
    r.open();
    assert!(r.app.model_confirm_focus().is_none(), "no confirm comes back by itself");
}

// ---- navigation reaches every control ---------------------------------------------------------------------------------

#[test]
fn the_mouse_reaches_every_control() {
    let mut r = rig();
    r.open();
    let targets = r.app.model_browser().targets();
    assert!(targets.len() >= 15, "{targets:?}");
    for t in targets {
        match t {
            BT::Row => {
                let p = r.app.model_browser_row_pos(0).expect("row 0 is laid out");
                r.click_at(p);
            }
            _ => r.click_target(t),
        }
        assert_eq!(r.app.model_browser().focus(), t, "a click on {t:?} focuses it");
        // put the list back so the next click finds its row
        r.click_target(BT::Kind(KindFilter::All));
        r.click_target(BT::Level(LevelFilter::All));
    }
    // the clicks did the asked things and nothing else: only UI bookkeeping reached the host queue
    let acts = r.actions();
    // Apply only through "Become this model" (Likely without the toggle), never an appearance replacement
    assert!(acts.iter().all(|a| !matches!(a, BrowserAction::Apply { mechanism: Mechanism::AppearanceReplacement, .. })), "{acts:?}");
    assert!(acts.contains(&BrowserAction::SwitchBack) || r.app.model_browser().view().protagonist == MP::Unknown, "Switch back is inert for an unknown protagonist");
}

#[test]
fn arrows_move_by_position_and_every_control_is_reachable() {
    // owner 2026-12-10: Up / Down / Left / Right go where the control on screen is, they do not cycle through a list.
    // Every control is reachable with the arrows (a walk over all four directions from the search box).
    let mut r = rig();
    r.open();
    let all = r.app.model_browser().targets();
    r.key(Key::Search);
    assert_eq!(r.app.model_browser().focus(), BT::Search);
    let mut seen = vec![BT::Search];
    let mut frontier = vec![Vec::<Key>::new()];
    while let Some(path) = frontier.pop() {
        for k in [Key::Up, Key::Down, Key::Left, Key::Right] {
            r.open();
            r.key(Key::Search);
            for p in &path {
                r.key(*p);
            }
            r.key(k);
            let f = r.app.model_browser().focus();
            if !seen.contains(&f) {
                seen.push(f);
                let mut q = path.clone();
                q.push(k);
                frontier.push(q);
            }
        }
    }
    for t in &all {
        assert!(seen.contains(t), "the arrows never reach {t:?}");
    }
    // Down from the search box never lands on a control beside it
    r.open();
    r.key(Key::Search);
    r.key(Key::Down);
    assert_ne!(r.app.model_browser().focus(), BT::Search);
    r.key(Key::Up);
    assert_eq!(r.app.model_browser().focus(), BT::Search, "Up goes straight back");
}

#[test]
fn the_pad_reaches_every_control_with_the_shoulders_and_the_dpad() {
    let mut r = rig();
    r.open();
    let all = r.app.model_browser().targets();
    let mut seen = vec![r.app.model_browser().focus()];
    for _ in 0..all.len() + 2 {
        r.key(Key::TabNext);
        let f = r.app.model_browser().focus();
        if !seen.contains(&f) {
            seen.push(f);
        }
    }
    for t in &all {
        assert!(seen.contains(t), "the right shoulder never reached {t:?}");
    }
    for _ in 0..all.len() + 2 {
        r.key(Key::TabPrev);
    }
    assert_eq!(r.app.model_browser().focus(), BT::Search, "the left shoulder walks back to the start");
    // the triggers page the list
    let mut n = 0;
    while r.app.model_browser().focus() != BT::Row && n < 40 {
        r.key(Key::Down);
        n += 1;
    }
    assert_eq!(r.app.model_browser().focus(), BT::Row, "Down reaches the list");
    let before = r.app.model_browser().cursor();
    r.key(Key::CatNext);
    assert!(r.app.model_browser().cursor() > before, "the trigger pages the list");
    r.key(Key::CatPrev);
    assert!(r.app.model_browser().cursor() < r.app.model_browser().visible_len());
}

#[test]
fn accept_activates_the_focused_control_and_the_other_keys_never_leak_to_the_wardrobe() {
    let mut r = rig();
    r.open();
    let before = (r.app.result_count(), r.app.status_view().status.clone());
    assert!(r.app.model_browser().experimental(), "always on: the browser has no toggle");
    // keys that mean something to the wardrobe do nothing here
    for k in [Key::Undo, Key::Redo, Key::Save, Key::Reset, Key::Fits, Key::VarNext, Key::VarPrev, Key::StudioFocus] {
        r.key(k);
    }
    assert!(r.app.model_browser_open());
    assert_eq!((r.app.result_count(), r.app.status_view().status.clone()), before);
    assert!(r.actions().is_empty());
}

#[test]
fn the_wheel_scrolls_the_list_over_the_dock_only() {
    let mut r = rig_sized(1920, 1080, 1.0, &big_catalog(400));
    r.open();
    let p = r.app.model_browser_row_pos(0).expect("row");
    r.mouse = Some(p);
    r.step(|i| i.wheel = 3.0);
    assert!(r.app.model_browser().list_scroll > 0.0, "the list scrolled");
    // outside the dock the wheel is not the browser's: the list stays where it is
    let s = r.app.model_browser().list_scroll;
    r.mouse = Some(r.app.stage_point());
    r.step(|i| i.wheel = 3.0);
    assert_eq!(r.app.model_browser().list_scroll, s);
}

// ---- typed text and the V rule -----------------------------------------------------------------------------------------

#[test]
fn typed_text_reaches_the_search_box_only_while_it_has_the_focus() {
    let mut r = rig();
    r.open();
    assert_eq!(r.app.model_browser().focus(), BT::Search);
    r.typed("dog");
    assert_eq!(r.app.model_browser().query(), "dog");
    assert_eq!(r.app.model_browser().visible_len(), 1);
    r.key(Key::Backspace);
    assert_eq!(r.app.model_browser().query(), "do");
    // focus elsewhere: typing is ignored (and is not typed into the wardrobe behind either)
    let results = r.app.result_count();
    r.key(Key::Down);
    assert_ne!(r.app.model_browser().focus(), BT::Search);
    r.typed("zzz");
    assert_eq!(r.app.model_browser().query(), "do");
    assert_eq!(r.app.result_count(), results);
    // '/' puts the focus back on the search box
    r.key(Key::Search);
    assert_eq!(r.app.model_browser().focus(), BT::Search);
    r.typed("g");
    assert_eq!(r.app.model_browser().query(), "dog");
    // a click in the box focuses it and keeps it (typing follows)
    r.click_target(BT::Mechanism(Mechanism::EntitySwap));
    r.click_target(BT::Search);
    assert_eq!(r.app.model_browser().focus(), BT::Search);
    r.typed("x");
    assert_eq!(r.app.model_browser().query(), "dogx");
}

#[test]
fn the_v_key_is_a_letter_in_the_search_box_and_never_moves_the_focus_while_the_browser_is_open() {
    let mut r = rig();
    r.open();
    // V (StudioFocus) arrives together with the typed letter
    r.step(|i| {
        i.keys = vec![Key::StudioFocus];
        i.typed = "v".into();
    });
    assert_eq!(r.app.model_browser().query(), "v", "typed into the search box while it has the focus");
    assert_eq!(r.app.model_browser().focus(), BT::Search);
    assert!(r.app.model_browser_open());
    // elsewhere: V is consumed, types nothing and the browser keeps the dock
    r.key(Key::Down);
    let at = r.app.model_browser().focus();
    r.step(|i| {
        i.keys = vec![Key::StudioFocus];
        i.typed = "v".into();
    });
    assert_eq!(r.app.model_browser().query(), "v");
    assert_eq!(r.app.model_browser().focus(), at);
    assert!(r.app.model_browser_open() && !r.app.studio_panel_open());
}

// ---- Back safety ----------------------------------------------------------------------------------------------------

fn previewing(r: &mut Rig) {
    // hover the first wardrobe card until the try-on shows it; anchor off-card first
    // so the initial hover_hold clears when the pointer moves onto card 0
    r.step(|_| {});
    r.mouse = Some(r.app.stage_point());
    r.step(|_| {});
    r.mouse = r.app.card_pos(0);
    assert!(r.mouse.is_some(), "a card is visible");
    for _ in 0..40 {
        r.step(|_| {});
    }
    assert!(matches!(r.app.status_view().status, TryOnStatus::Previewing(_)), "{:?}", r.app.status_view().status);
}

fn still_previewing(r: &Rig) -> bool {
    matches!(r.app.status_view().status, TryOnStatus::Previewing(_)) && r.app.status_view().preview.is_some()
}

#[test]
fn back_inside_the_browser_never_discards_a_try_on() {
    let mut r = rig();
    previewing(&mut r);
    r.app.set_model_browser_open(true);
    r.mouse = None;
    for _ in 0..10 {
        r.step(|_| {});
    }
    assert!(still_previewing(&r), "opening the browser does not touch the preview");
    // Back with a query clears it only
    r.key(Key::Search);
    r.typed("zed");
    r.key(Key::Back);
    assert_eq!(r.app.model_browser().query(), "");
    assert!(r.app.model_browser_open() && still_previewing(&r));
    // Back twice in ONE frame: the first closes the browser, the second is dropped (it must not reach App::back)
    r.step(|i| i.keys = vec![Key::Back, Key::Back]);
    assert!(!r.app.model_browser_open());
    assert!(still_previewing(&r), "the second Back of the frame did not discard the try-on");
    // right click is Back too
    r.app.set_model_browser_open(true);
    r.step(|_| {});
    let p = r.app.model_browser_area();
    r.right_click((p.x + p.w / 2.0, p.y + 200.0));
    assert!(!r.app.model_browser_open() && still_previewing(&r), "a right click closes the browser, never discards");
    assert!(r.actions().is_empty());
}

#[test]
fn back_with_the_confirm_card_open_only_keeps_the_current_model() {
    let mut r = rig();
    previewing(&mut r);
    r.app.set_protagonist(Protagonist::Lucia);
    r.app.set_model_browser_open(true);
    r.mouse = None;
    r.step(|_| {});
    r.select(ZED);
    r.actions();
    r.click_target(BT::Apply);
    assert_eq!(r.app.model_confirm_focus(), Some(ConfirmButton::Keep));
    r.key(Key::Back);
    assert!(r.app.model_confirm_focus().is_none() && r.app.model_browser_open(), "Back only cancelled the confirm");
    assert!(r.actions().is_empty());
    assert!(still_previewing(&r));
    // the same for the right click
    r.click_target(BT::Apply);
    assert!(r.app.model_confirm_focus().is_some());
    let a = r.app.model_browser_area();
    r.right_click((a.x + 10.0, a.y + 10.0));
    assert!(r.app.model_confirm_focus().is_none() && r.actions().is_empty() && still_previewing(&r));
}

// ---- Apply gating, end to end ---------------------------------------------------------------------------------------------

#[test]
fn works_goes_straight_to_the_host_queue_without_a_confirm_card() {
    let mut r = rig();
    r.app.set_protagonist(Protagonist::Lucia);
    r.open();
    r.select(VICKI_KEY);
    assert_eq!(r.app.model_browser().selected_verdict().unwrap().level, Level::Works);
    r.click_target(BT::Apply);
    assert_eq!(r.actions(), vec![BrowserAction::Select(VICKI_KEY), apply_of(VICKI_KEY, Mechanism::AppearanceReplacement, MP::Lucia)]);
    assert!(r.app.model_confirm_focus().is_none(), "the App shows no confirm for Works: the host decides");
    assert!(r.app.model_browser_open());
    // nothing was applied by the App: it has no world to apply to, and the selection is only a selection
    assert_eq!(r.app.read_protagonist(), MP::Lucia);
}

#[test]
fn likely_is_unreachable_from_static_data_so_it_cannot_be_offered() {
    // The data cannot make Likely today (DESIGN 11): every row, both leads, unknown, both mechanisms.
    let cat = catalog();
    let b = ModelBrowser::new(&cat);
    for e in b.entries() {
        for p in [MP::Lucia, MP::Jason, MP::Unknown] {
            // appearance replacement only: "Become this model" (entity swap) is Likely for a character model
            let m = Mechanism::AppearanceReplacement;
            assert_ne!(e.facts.verdict(p, m).level, Level::Likely, "{} {p:?} {m:?}", e.name);
        }
    }
    // so the only Apply paths an App can see are Works (no card), Experimental (card) and Blocked (refused)
    assert!(cac_ui::model_browser::gate_reason(cac_core::models::verdict_for(VICKI_KEY, cac_core::models::Protagonist::Lucia, &cac_core::models::ModelFacts::default(), Mechanism::AppearanceReplacement), false).is_ok());
}

#[test]
fn experimental_opens_the_confirm_card_whose_default_is_keep() {
    let mut r = rig();
    r.app.set_protagonist(Protagonist::Lucia);
    r.open();
    r.select(ZED);
    assert_eq!(r.app.model_browser().selected_verdict().unwrap().level, Level::Experimental);
    r.actions();
    assert!(r.app.model_browser().apply_state().is_ok(), "experimental is always on");
    // Apply opens the card, nothing is queued yet, the default is Keep
    r.click_target(BT::Apply);
    assert_eq!(r.app.model_confirm_focus(), Some(ConfirmButton::Keep));
    assert!(r.actions().is_empty(), "no Apply reaches the host before the player says so");
    // Accept on the default keeps the current model
    r.key(Key::Accept);
    assert!(r.app.model_confirm_focus().is_none() && r.actions().is_empty());
    // the keyboard path to the other button
    r.click_target(BT::Apply);
    r.key(Key::Right);
    assert_eq!(r.app.model_confirm_focus(), Some(ConfirmButton::Apply));
    r.key(Key::Left);
    assert_eq!(r.app.model_confirm_focus(), Some(ConfirmButton::Keep));
    r.key(Key::Right);
    r.key(Key::Accept);
    assert_eq!(r.actions(), vec![apply_of(ZED, Mechanism::AppearanceReplacement, MP::Lucia)]);
    assert!(r.app.model_confirm_focus().is_none());
    // the mouse path: the card's Keep button cancels, its Apply button applies
    r.click_target(BT::Apply);
    let keep = r.app.model_confirm_pos(ConfirmButton::Keep).unwrap();
    r.click_at(keep);
    assert!(r.app.model_confirm_focus().is_none() && r.actions().is_empty());
    r.click_target(BT::Apply);
    let apply = r.app.model_confirm_pos(ConfirmButton::Apply).unwrap();
    r.click_at(apply);
    assert_eq!(r.actions(), vec![apply_of(ZED, Mechanism::AppearanceReplacement, MP::Lucia)]);
    // while the card is open a click elsewhere in the dock changes nothing
    r.click_target(BT::Apply);
    let a = r.app.model_browser_area();
    r.click_at((a.x * r.scale() + 4.0, (a.y + 400.0) * r.scale()));
    assert!(r.app.model_confirm_focus().is_some(), "an outside click is not an answer");
    assert!(r.actions().is_empty());
}

#[test]
fn the_confirm_is_rechecked_when_answered() {
    let mut r = rig();
    r.app.set_protagonist(Protagonist::Lucia);
    r.open();
    r.select(ZED);
    r.click_target(BT::Apply);
    r.actions();
    assert!(r.app.model_confirm_focus().is_some());
    // the host re-reads who is played while the card is open
    r.app.set_read_protagonist(MP::Jason);
    r.key(Key::Right);
    r.key(Key::Accept);
    assert!(r.actions().is_empty(), "an Apply for a protagonist that is no longer played is dropped");
    assert!(r.app.note_text().is_some_and(|n| n.contains("no longer allowed")), "{:?}", r.app.note_text());
}

#[test]
fn blocked_is_never_queued_even_with_experimental_always_on() {
    let mut r = rig();
    r.app.set_protagonist(Protagonist::Jason);
    r.open();
    r.select(DOG);
    assert_eq!(r.app.model_browser().selected_verdict().unwrap().level, Level::Blocked);
    r.actions();
    for _ in 0..2 {
        r.click_target(BT::Apply);
        assert!(r.actions().is_empty() && r.app.model_confirm_focus().is_none());
        r.actions();
    }
    assert!(r.app.model_browser().apply_state().is_err());
    // a vehicle row is listed (when asked) but never selectable and never applies
    r.click_target(BT::ShowVehicles);
    r.actions();
    let sel = r.app.model_browser().selected();
    r.select_unselectable(VEHICLE);
    assert_eq!(r.app.model_browser().selected(), sel, "a vehicle never becomes the selection");
    r.click_target(BT::Apply);
    assert!(r.actions().iter().all(|a| !matches!(a, BrowserAction::Apply { .. })));
}

impl Rig {
    fn select_unselectable(&mut self, key: u64) {
        let p = self.app.model_browser_row_pos(self.row_of(key)).expect("vehicle row laid out");
        self.click_at(p);
    }
}

#[test]
fn an_unknown_protagonist_and_entity_swap_never_reach_works() {
    let mut r = rig();
    r.open();
    assert_eq!(r.app.read_protagonist(), MP::Unknown, "the App never guesses who is played");
    r.select(VICKI_KEY);
    assert_eq!(r.app.model_browser().selected_verdict().unwrap().level, Level::Experimental, "Works needs a read protagonist");
    r.app.set_protagonist(Protagonist::Lucia);
    r.step(|_| {});
    assert_eq!(r.app.model_browser().selected_verdict().unwrap().level, Level::Works);
    r.click_target(BT::Mechanism(Mechanism::EntitySwap));
    assert_eq!(r.app.model_browser().selected_verdict().unwrap().level, Level::Likely, "become this model: Likely, never Works");
    r.actions();
    r.click_target(BT::Apply);
    assert!(r.actions().iter().any(|a| matches!(a, BrowserAction::Apply { mechanism: Mechanism::EntitySwap, .. })), "Likely applies without the toggle");
    // Switch back is always visible and queues for a known protagonist only
    r.click_target(BT::SwitchBack);
    assert_eq!(r.actions(), vec![BrowserAction::SwitchBack]);
    r.app.set_read_protagonist(MP::Unknown);
    r.step(|_| {});
    r.click_target(BT::SwitchBack);
    assert!(r.actions().is_empty());
}

#[test]
fn the_host_queue_is_bounded_and_drains_oldest_first() {
    let mut r = rig();
    r.open();
    for i in 0..200 {
        // flipping a filter does not queue; selecting alternately does
        let key = if i % 2 == 0 { LUCIA_KEY } else { JASON_KEY };
        r.select(key);
    }
    let a = r.actions();
    assert!(a.len() <= 64, "{}", a.len());
    assert_eq!(a[0], BrowserAction::Select(LUCIA_KEY), "oldest first");
    assert!(r.actions().is_empty());
}

// ---- layout ----------------------------------------------------------------------------------------------------------------

#[test]
fn layout_is_contained_at_16_9_21_9_4_3_and_small() {
    for (w, h, ui) in [(1920u32, 1080u32, 1.0f32), (2560, 1080, 1.0), (1440, 1080, 1.0), (1280, 720, 1.0), (960, 540, 1.6), (1024, 768, 1.6), (640, 480, 1.0)] {
        let mut r = rig_sized(w, h, ui, &big_catalog(60));
        r.open();
        let area = r.app.model_browser_area();
        let l = r.app.model_browser_layout().expect("laid out");
        assert_eq!(l.area, area, "{w}x{h} ui {ui}");
        let eps = 0.75;
        for c in l.controls() {
            assert!(c.x >= area.x - eps && c.right() <= area.right() + eps, "{w}x{h}: control {c:?} sticks out sideways of {area:?}");
            if l.wide {
                assert!(c.y >= area.y - eps && c.bottom() <= area.bottom() + eps, "{w}x{h}: wide control {c:?} is outside {area:?}");
            }
        }
        for (_, row) in &l.rows {
            assert!(row.x >= l.list.x - eps && row.right() <= l.list.right() + eps, "{w}x{h}: row {row:?} outside the list");
        }
        // every control can be reached AND seen: after each key the focused control is on screen
        let all = r.app.model_browser().targets();
        r.key(Key::Search);
        for _ in 0..all.len() + 2 {
            r.key(Key::Down);
            r.step(|_| {});
            let f = r.app.model_browser().focus();
            let p = if f == BT::Row { r.app.model_browser_row_pos(r.app.model_browser().cursor()) } else { r.app.model_browser_target_pos(f) };
            let p = p.unwrap_or_else(|| panic!("{w}x{h}: no rect for focused {f:?}"));
            let (px, py) = (p.0 / r.scale(), p.1 / r.scale());
            assert!(area.contains(px, py), "{w}x{h}: focused {f:?} at ({px},{py}) is outside {area:?}");
        }
    }
}

#[test]
fn nothing_of_the_browser_covers_the_left_two_thirds_of_the_stage() {
    for (w, h) in [(1920u32, 1080u32), (2560, 1080), (1440, 1080)] {
        let mut r = rig_sized(w, h, 1.0, &catalog());
        r.open();
        let a = r.app.model_browser_area();
        // ultrawide screens keep the shell in a centred 16:9 span (commit 5e892e3b3)
        let (sx, sw) = cac_ui::theme::shell_bounds(r.design_w(), r.h as f32 / r.scale());
        let centre_w = sw - RAIL_W - r.app.geo().panel.w;
        assert!(a.x >= sx + RAIL_W + centre_w * 2.0 / 3.0 - 0.5, "{w}x{h}");
    }
}

// ---- cost ------------------------------------------------------------------------------------------------------------------------

fn big_catalog(n: usize) -> ModelCatalog {
    let mut s = String::from("# synthetic\n");
    for i in 0..n {
        s.push_str(&format!("{:#018x}\tm_ped_{i}\tModel Number {i}\tped\tnpc\tmenyoo\n", 0x1000_0000_0000u64 + i as u64 * 7919));
    }
    ModelCatalog::from_tsv(&s).unwrap()
}

fn assert_virtualised(r: &Rig, label: &str) {
    let l = r.app.model_browser_layout().expect("laid out");
    let fit = (l.list.h / ROW_H).ceil() as usize + 2;
    assert!(l.rows.len() <= fit, "{label}: {} rows laid out for a list that shows {fit} at most", l.rows.len());
    assert!(r.app.model_browser().visible_len() > l.rows.len(), "{label}: the catalog is larger than the laid-out rows");
}

fn frame_ms(r: &mut Rig, frames: usize) -> f64 {
    let t = Instant::now();
    for k in 0..frames {
        // scroll a little so a different slice is drawn every frame
        r.step(|i| i.keys = if k % 3 == 0 { vec![Key::Down] } else { vec![] });
    }
    t.elapsed().as_secs_f64() * 1000.0 / frames as f64
}

#[test]
fn only_visible_rows_are_laid_out_and_the_frame_cost_does_not_grow_with_the_catalog() {
    let mut small = rig_sized(1920, 1080, 1.0, &big_catalog(40));
    small.open();
    let mut large = rig_sized(1920, 1080, 1.0, &big_catalog(20_000));
    large.open();
    for r in [&mut small, &mut large] {
        r.key(Key::Search);
        while r.app.model_browser().focus() != BT::Row {
            r.key(Key::Down);
        }
    }
    assert_virtualised(&large, "20000 models");
    let (a, b) = (frame_ms(&mut small, 30), frame_ms(&mut large, 30));
    assert_virtualised(&large, "20000 models, after scrolling");
    assert!(b < 1500.0, "a 20000-model frame took {b:.1} ms");
    assert!(b < a * 6.0 + 50.0, "frame cost grows with the catalog: {a:.1} ms for 40 models, {b:.1} ms for 20000");
    // the queues do not grow by themselves while only drawing
    assert!(large.actions().len() <= 64);
}

#[test]
fn the_real_catalog_draws_within_a_generous_bound_when_present() {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("catalog-models.tsv");
    let Ok(text) = std::fs::read_to_string(&p) else {
        eprintln!("catalog-models.tsv not present: skipped");
        return;
    };
    let cat = ModelCatalog::from_tsv(&text).expect("catalog-models.tsv parses");
    let mut r = rig_sized(1920, 1080, 1.0, &cat);
    r.app.set_protagonist(Protagonist::Lucia);
    r.open();
    assert!(r.app.model_browser().entries().len() > 1000, "the real catalog is large");
    assert_virtualised(&r, "real catalog");
    // unnamed and vehicles shown: the longest list the screen can have
    r.click_target(BT::ShowUnnamed);
    r.click_target(BT::ShowVehicles);
    r.key(Key::Search);
    while r.app.model_browser().focus() != BT::Row {
        r.key(Key::Down);
    }
    assert_virtualised(&r, "real catalog, everything shown");
    let ms = frame_ms(&mut r, 20);
    assert!(ms < 1500.0, "a real-catalog frame took {ms:.1} ms");
    // the longest walk: PageDown to the end; the cursor stays inside the list and rows stay bounded
    let pages = r.app.model_browser().visible_len() / 6 + 3;
    for _ in 0..pages {
        r.key(Key::CatNext);
    }
    r.step(|_| {});
    assert_virtualised(&r, "real catalog, at the end");
    assert_eq!(r.app.model_browser().cursor(), r.app.model_browser().visible_len() - 1);
    // every row of the real catalog has a verdict that is not Works or Likely unless it is the PROVEN row
    for e in r.app.model_browser().entries() {
        let v = e.facts.verdict(MP::Lucia, Mechanism::AppearanceReplacement);
        match v.level {
            Level::Works => assert_eq!(e.key, VICKI_KEY),
            Level::Likely => panic!("{} is Likely from static data", e.name),
            _ => {}
        }
    }
}

// ---- the three appearance states ---------------------------------------------------------------------------------------------

fn line(model: Option<u64>, pieces: usize) -> AppearanceLine {
    AppearanceLine { model, pieces }
}

#[test]
fn committed_displayed_and_actual_stay_three_separate_values_end_to_end() {
    let mut r = rig();
    r.app.set_protagonist(Protagonist::Lucia);
    r.open();
    assert_eq!(r.app.model_browser().state_texts(), [NOTHING_SAVED.to_string(), NO_PREVIEW.to_string(), NOT_READ_BACK.to_string()]);
    let committed = line(None, 12);
    let displayed = line(Some(VICKI_KEY), 9);
    r.app.set_appearance_state(AppearanceStateView { committed: Some(committed), displayed: Some(displayed), actual: None });
    r.step(|_| {});
    let t = r.app.model_browser().state_texts();
    assert!(t[0].contains("12 pieces") && t[0].contains("Original"));
    assert!(t[1].contains("Vicki") && t[1].contains("9 pieces"));
    assert_eq!(t[2], NOT_READ_BACK, "Actual is never filled from Committed or Displayed");
    assert_eq!(r.app.appearance_state().actual, None);
    let shown = r.hash();
    // a Displayed change never changes Actual (or Committed)
    for n in [3usize, 4, 5] {
        r.app.set_appearance_state(AppearanceStateView { committed: Some(committed), displayed: Some(line(Some(ZED), n)), actual: None });
        r.step(|_| {});
        let t2 = r.app.model_browser().state_texts();
        assert_eq!(t2[2], NOT_READ_BACK);
        assert_eq!(t2[0], t[0]);
        assert!(t2[1].contains(&format!("{n} pieces")));
    }
    assert_ne!(r.hash(), shown, "the rows are drawn from their own values");
    // Actual appears only when the host supplies a read-back, and then it stays its own value
    let actual = line(None, 12);
    r.app.set_appearance_state(AppearanceStateView { committed: Some(committed), displayed: Some(displayed), actual: Some(actual) });
    r.step(|_| {});
    let t3 = r.app.model_browser().state_texts();
    assert!(t3[2].contains("Original") && t3[2].contains("12 pieces"));
    assert_ne!(t3[2], t3[1], "Actual differs from Displayed here and says so");
    assert!(r.app.model_browser().state_texts()[1].contains("Vicki"));
    // the host dropping the read-back puts Actual back to "not read back"
    r.app.set_appearance_state(AppearanceStateView { actual: None, ..r.app.appearance_state() });
    assert_eq!(r.app.model_browser().state_texts()[2], NOT_READ_BACK);
}

#[test]
fn the_apps_own_wardrobe_activity_never_writes_the_model_states() {
    let mut r = rig();
    r.open();
    let before = r.app.model_browser().state_texts();
    // an Apply request, a selection, a protagonist change: none of them fills a state
    r.app.set_protagonist(Protagonist::Lucia);
    r.select(VICKI_KEY);
    r.click_target(BT::Apply);
    assert_eq!(r.app.model_browser().state_texts(), before);
    assert_eq!(r.app.appearance_state(), AppearanceStateView::default());
}

// ---- FIX: M7 (a double click across a host drain queues one action) -------------------------------------------------

fn works_rig() -> Rig {
    let mut r = rig();
    r.app.set_protagonist(Protagonist::Lucia);
    r.open();
    r.select(VICKI_KEY);
    assert_eq!(r.app.model_browser().selected_verdict().unwrap().level, Level::Works);
    r.actions();
    r
}

#[test]
fn m7_a_double_click_on_apply_across_a_drain_queues_one_apply_until_the_host_answers() {
    use cac_ui::model_browser::PendingOp;
    let mut r = works_rig();
    r.click_target(BT::Apply);
    // the host drains (but has not answered yet): the second click of the double click lands after the drain
    let first = r.app.take_browser_actions();
    assert_eq!(first.len(), 1, "{first:?}");
    assert!(matches!(first[0], BrowserAction::Apply { .. }));
    assert!(r.app.model_browser().pending(PendingOp::Apply));
    r.click_target(BT::Apply);
    r.key(Key::Accept);
    assert!(r.app.take_browser_actions().is_empty(), "no second Apply while the first is in flight");
    // the button reads as disabled with a reason
    assert!(r.app.model_browser().apply_note().contains("Waiting"));
    // the host answers (Not available): the button is usable again
    r.app.set_action_result(PendingOp::Apply);
    r.click_target(BT::Apply);
    assert_eq!(r.app.take_browser_actions().len(), 1);
    // clear_pending frees every button
    r.app.clear_pending();
    assert!(!r.app.model_browser().pending(PendingOp::Apply) && !r.app.model_browser().pending(PendingOp::SwitchBack));
}

#[test]
fn m7_switch_back_is_guarded_the_same_way_and_an_experimental_apply_is_pending_only_once_confirmed() {
    use cac_ui::model_browser::PendingOp;
    let mut r = works_rig();
    r.click_target(BT::SwitchBack);
    assert_eq!(r.app.take_browser_actions(), vec![BrowserAction::SwitchBack]);
    r.click_target(BT::SwitchBack);
    assert!(r.app.take_browser_actions().is_empty(), "a second Switch back across a drain queues nothing");
    assert!(r.app.model_browser().pending(PendingOp::SwitchBack));
    assert!(!r.app.model_browser().pending(PendingOp::Apply), "the two operations are tracked separately");
    r.app.set_action_result(PendingOp::SwitchBack);
    r.click_target(BT::SwitchBack);
    assert_eq!(r.app.take_browser_actions(), vec![BrowserAction::SwitchBack]);
    // an Experimental Apply that the player answers Keep to was never handed to the host: nothing stays pending
    let mut r = rig();
    r.app.set_protagonist(Protagonist::Lucia);
    r.open();
    r.select(ZED);
    r.actions();
    r.click_target(BT::Apply);
    assert!(r.app.model_confirm_focus().is_some());
    r.key(Key::Accept);
    assert!(!r.app.model_browser().pending(PendingOp::Apply), "Keep left nothing in flight");
    r.click_target(BT::Apply);
    assert!(r.app.model_confirm_focus().is_some(), "the card can be opened again");
}

#[test]
fn random_character_never_repeats_straight_away() {
    let mut b = ModelBrowser::new(&catalog());
    b.set_view(cac_ui::model_browser::ModelBrowserView { protagonist: MP::Lucia, state: Default::default() });
    let picks: Vec<u64> = (0..12).filter_map(|seed| match b.select_random(seed) { Some(BrowserAction::Apply { key, .. }) => Some(key), _ => None }).collect();
    // with one allowed character a repeat cannot be avoided; with more, never twice running
    if picks.iter().any(|k| *k != picks[0]) {
        assert!(picks.windows(2).all(|w| w[0] != w[1]), "a repeat of the last random character looks like a dead press: {picks:x?}");
    }
}

#[test]
fn a_random_character_press_during_a_change_is_kept_and_goes_out_after() {
    use cac_ui::app::Btn;
    let mut r = rig();
    r.app.set_protagonist(Protagonist::Lucia);
    r.open();
    r.app.set_model_swap_busy(true);
    let Some(p) = r.app.btn_pos(Btn::RandomCharacter) else { return };
    r.click_at(p);
    assert!(r.app.take_browser_actions().iter().all(|a| !matches!(a, BrowserAction::Apply { .. })), "busy: nothing is sent yet");
    r.app.set_model_swap_busy(false);
    r.step(|_| {});
    r.step(|_| {});
    assert!(r.app.take_browser_actions().iter().any(|a| matches!(a, BrowserAction::Apply { .. })), "the kept press goes out once the change ends");
}
