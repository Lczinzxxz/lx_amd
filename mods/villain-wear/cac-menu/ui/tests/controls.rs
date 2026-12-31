//! The look controls of the studio (mod on/off, look 0 to 14, wardrobe mode, saved outfit, hook state) driven end
//! to end on the mock backend. Skipped when the system fonts are missing.

use std::sync::{Arc, Mutex};

use cac_core::{Catalog, Gender};
use cac_ui::app::{App, Ctl, Input, Key, Tab};
use cac_ui::backend::{Controls, ControlsApi, FrameWork, HookState, WardrobeMode};
use cac_ui::canvas::Canvas;
use cac_ui::mock::{MockBackend, MockControls};
use cac_ui::text::Text;

/// Controls shared with the test so it can change what the "game" reports.
struct Shared(Arc<Mutex<MockControls>>);

impl ControlsApi for Shared {
    fn read(&self) -> Controls {
        self.0.lock().unwrap().read()
    }
    fn set_mod_on(&mut self, on: bool) {
        self.0.lock().unwrap().set_mod_on(on)
    }
    fn set_look(&mut self, look: usize) -> bool {
        self.0.lock().unwrap().set_look(look)
    }
    fn set_wardrobe(&mut self, mode: WardrobeMode) {
        self.0.lock().unwrap().set_wardrobe(mode)
    }
    fn save_outfit(&mut self) -> Result<usize, String> {
        self.0.lock().unwrap().save_outfit()
    }
    fn clear_outfit(&mut self) {
        self.0.lock().unwrap().clear_outfit()
    }
    fn put_on_now(&mut self) -> Result<(), String> {
        self.0.lock().unwrap().put_on_now()
    }
}

struct Rig {
    app: App,
    cv: Canvas,
    mouse: Option<(f32, f32)>,
    ctl: Arc<Mutex<MockControls>>,
}

fn rig(w: u32, h: u32) -> Option<Rig> {
    let tx = Text::load_system().ok()?;
    let catalog = Arc::new(Catalog::from_tsv("1\tU\tHats & Caps\tAlpha Hat\n").unwrap());
    let ctl = Arc::new(Mutex::new(MockControls::new()));
    let backend = MockBackend::new(catalog, &[], Gender::Female).with_controls(Box::new(Shared(ctl.clone())));
    let mut r = Rig { app: App::new(Box::new(backend), tx, Gender::Female), cv: Canvas::new(w, h), mouse: None, ctl };
    r.idle(48);
    Some(r)
}

impl Rig {
    fn once(&mut self, f: impl Fn(&mut Input)) {
        let mut i = Input { mouse: self.mouse, dt_ms: 16, ..Input::default() };
        f(&mut i);
        self.app.frame(&i, &mut self.cv);
    }
    fn idle(&mut self, ms: u32) {
        for _ in 0..ms / 16 {
            self.once(|_| {});
        }
    }
    fn goto(&mut self, t: Tab) {
        self.mouse = Some(self.app.tab_pos(t));
        self.idle(32);
        self.once(|i| i.click = true);
        self.idle(48);
    }
    fn click_ctl(&mut self, c: Ctl) {
        self.mouse = Some(self.app.ctl_pos(c).unwrap_or_else(|| panic!("{c:?} not on screen")));
        self.idle(32);
        self.once(|i| i.click = true);
        self.idle(32);
    }
    fn key(&mut self, k: Key) {
        self.once(move |i| {
            i.pad = true;
            i.keys.push(k);
        });
        self.idle(16);
    }
    fn state(&self) -> Controls {
        self.ctl.lock().unwrap().read()
    }
}

macro_rules! rig {
    () => {
        match rig(1920, 1080) {
            Some(r) => r,
            None => return,
        }
    };
}

#[test]
fn the_character_screen_sets_mod_look_and_wardrobe() {
    let mut r = rig!();
    r.goto(Tab::Character);
    assert!(r.state().mod_on);
    r.click_ctl(Ctl::ModToggle);
    assert!(!r.state().mod_on);
    r.click_ctl(Ctl::ModToggle);
    assert!(r.state().mod_on);
    r.click_ctl(Ctl::LookPick(4));
    assert_eq!(r.state().look, 4);
    r.click_ctl(Ctl::LookPick(14));
    assert_eq!(r.state().look, 14);
    r.click_ctl(Ctl::Wardrobe(WardrobeMode::Auto));
    assert_eq!(r.state().wardrobe, WardrobeMode::Auto);
    r.click_ctl(Ctl::Wardrobe(WardrobeMode::On));
    assert_eq!(r.state().wardrobe, WardrobeMode::On);
}

#[test]
fn all_fifteen_looks_are_reachable_and_inside_the_panel() {
    let mut r = rig!();
    r.goto(Tab::Character);
    for i in 0..15 {
        r.click_ctl(Ctl::LookPick(i));
        assert_eq!(r.state().look, i);
    }
    assert!(r.app.ctl_pos(Ctl::LookPick(15)).is_none(), "the look range is 0 to 14");
    assert!(r.app.controls_inside_panel());
}

#[test]
fn saving_an_outfit_reports_the_count_and_clearing_asks_twice() {
    let mut r = rig!();
    r.goto(Tab::Looks);
    assert_eq!(r.state().saved_pieces, 0);
    r.click_ctl(Ctl::SaveOutfit);
    assert_eq!(r.state().saved_pieces, 41);
    assert_eq!(r.app.note_text(), Some("Outfit saved (41 pieces)"));
    r.click_ctl(Ctl::ClearOutfit);
    assert_eq!(r.state().saved_pieces, 41, "the first press only asks");
    r.click_ctl(Ctl::ClearOutfit);
    assert_eq!(r.state().saved_pieces, 0);
    // asking expires: a press long after the first asks again
    r.click_ctl(Ctl::SaveOutfit);
    r.click_ctl(Ctl::ClearOutfit);
    r.idle(4500);
    r.click_ctl(Ctl::ClearOutfit);
    assert_eq!(r.state().saved_pieces, 41, "a stale confirmation does not clear");
}

#[test]
fn put_on_now_says_why_it_cannot_and_works_when_the_frame_work_is_on() {
    let mut r = rig!();
    r.goto(Tab::Looks);
    r.click_ctl(Ctl::SaveOutfit);
    r.click_ctl(Ctl::PutOn);
    assert!(r.app.note_text().is_some_and(|n| n.contains("thread test")), "{:?}", r.app.note_text());
    r.ctl.lock().unwrap().state.frame_work = FrameWork::On;
    r.idle(64);
    r.click_ctl(Ctl::PutOn);
    assert_eq!(r.app.note_text(), Some("Putting your saved outfit on"));
}

#[test]
fn a_refused_hook_batch_is_explained_on_the_character_screen() {
    let mut r = rig!();
    r.goto(Tab::Character);
    let before = r.app.ctl_pos(Ctl::ModToggle).unwrap();
    r.ctl.lock().unwrap().state.hooks = HookState::Refused { reason: "repeat filter: the bytes are not a call".into(), other_tool: true };
    r.idle(64);
    let after = r.app.ctl_pos(Ctl::ModToggle).unwrap();
    assert!(after.1 > before.1, "a banner takes room above the controls");
    assert!(r.app.controls_inside_panel());
    r.ctl.lock().unwrap().state.hooks = HookState::NotPlaced;
    r.idle(64);
    assert!(r.app.ctl_pos(Ctl::ModToggle).unwrap().1 > before.1);
    r.ctl.lock().unwrap().state.hooks = HookState::Placed;
    r.idle(64);
    assert_eq!(r.app.ctl_pos(Ctl::ModToggle).unwrap(), before);
}

#[test]
fn the_controller_moves_between_controls_and_a_activates() {
    let mut r = rig!();
    r.goto(Tab::Character);
    r.mouse = None;
    r.key(Key::Right); // first press focuses the first control: the target selector under Models (owner 12-11)
    assert!(matches!(r.app.ctl_focus_now(), Some(Ctl::Target(_))), "{:?}", r.app.ctl_focus_now());
    // down past the target block and Models entry to the look switch
    for _ in 0..4 {
        if r.app.ctl_focus_now() == Some(Ctl::ModToggle) {
            break;
        }
        r.key(Key::Down);
    }
    assert_eq!(r.app.ctl_focus_now(), Some(Ctl::ModToggle));
    r.key(Key::Down);
    assert!(matches!(r.app.ctl_focus_now(), Some(Ctl::LookPick(_))), "{:?}", r.app.ctl_focus_now());
    r.key(Key::Right);
    r.key(Key::Accept);
    assert_ne!(r.state().look, 13, "A chose a look");
    // down through the looks to the wardrobe row (the Character options sit under it)
    for _ in 0..4 {
        if matches!(r.app.ctl_focus_now(), Some(Ctl::Wardrobe(_))) {
            break;
        }
        r.key(Key::Down);
    }
    assert!(matches!(r.app.ctl_focus_now(), Some(Ctl::Wardrobe(_))), "{:?}", r.app.ctl_focus_now());
    r.key(Key::Accept);
    assert_ne!(r.state().wardrobe, WardrobeMode::Off);
}

#[test]
fn the_looks_screen_reaches_the_outfit_buttons_from_the_keyboard() {
    let mut r = rig!();
    r.goto(Tab::Looks);
    r.mouse = None;
    r.key(Key::Up);
    assert_eq!(r.app.ctl_focus_now(), Some(Ctl::SaveOutfit));
    r.key(Key::Accept);
    assert_eq!(r.state().saved_pieces, 41);
    r.key(Key::Right);
    assert_eq!(r.app.ctl_focus_now(), Some(Ctl::PutOn));
    r.key(Key::Back);
    assert_eq!(r.app.ctl_focus_now(), None);
}

#[test]
fn nothing_here_touches_the_try_on_or_the_look_history() {
    let mut r = rig!();
    r.goto(Tab::Character);
    r.click_ctl(Ctl::LookPick(2));
    r.click_ctl(Ctl::ModToggle);
    r.goto(Tab::Clothing);
    r.idle(100);
    assert_eq!(r.app.status_view().status, cac_core::TryOnStatus::Idle);
    assert!(!r.app.can_undo_now(), "settings are not an undo step of the look");
}

#[test]
fn large_look_count_uses_compact_look_stepper() {
    let mut r = rig!();
    r.ctl.lock().unwrap().state.look_count = 128;
    r.ctl.lock().unwrap().state.look = 0;
    r.goto(Tab::Character);
    assert!(r.app.ctl_pos(Ctl::LookStepper).is_some(), "128 looks must use compact stepper");
    assert!(r.app.ctl_pos(Ctl::LookPick(0)).is_none(), "grid pills omitted for >15 looks");
    assert!(r.app.controls_inside_panel());
    r.mouse = None;
    r.key(Key::Right);
    for _ in 0..6 {
        if r.app.ctl_focus_now() == Some(Ctl::LookStepper) {
            break;
        }
        r.key(Key::Down);
    }
    assert_eq!(r.app.ctl_focus_now(), Some(Ctl::LookStepper));
    r.key(Key::Right);
    assert_eq!(r.state().look, 1);
    r.key(Key::Left);
    assert_eq!(r.state().look, 0);
    r.key(Key::Left);
    assert_eq!(r.state().look, 127);
}

#[test]
fn the_screens_draw_at_odd_sizes_with_every_state() {
    for (w, h) in [(1280, 720), (3440, 1440), (800, 600)] {
        let Some(mut r) = rig(w, h) else { return };
        for hooks in [HookState::Placed, HookState::NotPlaced, HookState::Refused { reason: "x".into(), other_tool: false }] {
            r.ctl.lock().unwrap().state.hooks = hooks;
            for t in [Tab::Character, Tab::Looks] {
                r.goto(t);
                r.idle(32);
            }
        }
    }
}
