//! The studio panel wired into App (UI-SPEC 10b, 10c, 11): drawing in the slot, mouse / wheel / keyboard / pad
//! routing, the action queue, persistence of the selection, hit-testing against the camera widget and stage drag,
//! and the camera readout and keyboard parity (M6, M7).

use std::sync::Arc;

use cac_core::camera::ViewPreset;
use cac_core::{Catalog, Environment, Gender};
use cac_ui::app::{App, FocusTarget, Input, Key};
use cac_ui::camera_ui::{self, CameraAction};
use cac_ui::canvas::Canvas;
use cac_ui::environment::{EntryRefusal, UnverifiedSignal};
use cac_ui::mock::MockBackend;
use cac_ui::studio_panel::{PanelAction, Target};
use cac_ui::text::Text;
use cac_ui::world_status::*;

const CATALOG: &str = "1\tU\tHats & Caps\tAlpha Hat\n5\tF\tShoes\tBoot\n6\tU\tJackets & Coats\tDenim Jacket\n";

struct Rig {
    app: App,
    cv: Canvas,
    mouse: Option<(f32, f32)>,
}

fn rig() -> Rig {
    let catalog = Arc::new(Catalog::from_tsv(CATALOG).unwrap());
    let mut backend = MockBackend::new(catalog, &[6], Gender::Female);
    backend.game_mut().slow = false;
    let mut r = Rig { app: App::new(Box::new(backend), Text::embedded().expect("font"), Gender::Female), cv: Canvas::new(1920, 1080), mouse: None };
    r.app.camera_widget_shown = true; // buttons off by default (owner 12-10); these tests use them
    r.step(|_| {});
    r
}

fn hash(r: &Rig) -> u64 {
    r.cv.px.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3))
}

impl Rig {
    fn step(&mut self, f: impl Fn(&mut Input)) {
        let mut i = Input { mouse: self.mouse, dt_ms: 16, ..Input::default() };
        f(&mut i);
        self.app.frame(&i, &mut self.cv);
    }
    fn keys(&mut self, ks: &[Key], pad: bool) {
        let ks = ks.to_vec();
        self.step(move |i| {
            i.keys = ks.clone();
            i.pad = pad;
        });
    }
    fn open(&mut self, v: WorldStatusView) {
        self.app.set_world_status(v);
        self.app.set_studio_panel_open(true);
        self.step(|_| {});
        self.step(|_| {});
    }
    fn click_at(&mut self, p: (f32, f32)) {
        self.mouse = Some(p);
        self.step(|i| i.click = true);
        self.mouse = None;
        self.step(|_| {});
    }
    fn click_target(&mut self, t: Target) {
        let p = self.app.panel_target_pos(t).unwrap_or_else(|| panic!("no rect for {t:?}"));
        self.click_at(p);
    }
}

fn closed_with_dressing_room() -> WorldStatusView {
    WorldStatusView { env_availability: vec![(Environment::DressingRoom, None)], ..WorldStatusView::closed() }
}

fn recovery(retry: bool, discard: bool) -> RecoveryView {
    RecoveryView { message: "The saved record is kept.".into(), unresolved: vec![FacetName::Clock], can_retry: retry, can_discard: discard, retry_note: None }
}

// ---- drawing and defaults -------------------------------------------------------------------------------------------

#[test]
fn closed_by_default_draws_nothing_extra_and_queues_nothing() {
    let mut r = rig();
    assert!(!r.app.studio_panel_open());
    assert!(r.app.take_panel_actions().is_empty());
    r.step(|_| {});
    let closed = hash(&r);
    r.app.set_studio_panel_open(true);
    r.step(|_| {});
    assert_ne!(hash(&r), closed, "the panel is drawn in the slot");
    assert!(r.app.panel_target_pos(Target::Primary).is_some());
    r.app.set_studio_panel_open(false);
    r.step(|_| {});
    assert_eq!(hash(&r), closed, "closing restores the screen");
    assert!(r.app.panel_target_pos(Target::Primary).is_none());
}

// ---- mouse ----------------------------------------------------------------------------------------------------------

#[test]
fn click_select_is_queued_persists_and_clears_the_refusal() {
    let mut r = rig();
    let mut v = closed_with_dressing_room();
    v.refusal = Some(EntryRefusal::unsafe_state("Get out of the vehicle first."));
    r.open(v);
    assert_eq!(r.app.selected_environment(), Environment::CurrentLocation);
    r.click_target(Target::Card(Environment::DressingRoom));
    assert_eq!(r.app.take_panel_actions(), vec![PanelAction::SelectEnvironment(Environment::DressingRoom)]);
    assert_eq!(r.app.selected_environment(), Environment::DressingRoom);
    assert!(r.app.world_status().refusal.is_none(), "choosing another environment clears the refusal");
    // persists across redraws and a fresh status from the host
    for _ in 0..5 {
        r.step(|_| {});
    }
    r.app.set_world_status(closed_with_dressing_room());
    r.step(|_| {});
    assert_eq!(r.app.selected_environment(), Environment::DressingRoom);
    assert!(r.app.take_panel_actions().is_empty(), "nothing is re-reported");
    // a refusal set afterwards stays until the selection changes again
    r.app.set_entry_refusal(Some(EntryRefusal::unverified("x", vec![UnverifiedSignal { name: "gate".into(), detail: None }])));
    r.step(|_| {});
    assert!(r.app.world_status().refusal.is_some());
    r.click_target(Target::Card(Environment::CurrentLocation));
    assert_eq!(r.app.take_panel_actions(), vec![PanelAction::SelectEnvironment(Environment::CurrentLocation)]);
    assert!(r.app.world_status().refusal.is_none());
}

#[test]
fn locked_card_click_selects_nothing() {
    let mut r = rig();
    r.open(WorldStatusView::closed());
    r.click_target(Target::Card(Environment::DogIsland));
    assert!(r.app.take_panel_actions().is_empty());
    assert_eq!(r.app.selected_environment(), Environment::CurrentLocation);
}

#[test]
fn host_selection_is_remembered_without_an_action() {
    let mut r = rig();
    r.app.set_world_status(closed_with_dressing_room());
    assert!(r.app.set_selected_environment(Environment::DressingRoom));
    assert!(!r.app.set_selected_environment(Environment::DogIsland), "locked");
    r.app.set_studio_panel_open(true);
    r.step(|_| {});
    assert_eq!(r.app.selected_environment(), Environment::DressingRoom);
    assert!(r.app.take_panel_actions().is_empty());
}

#[test]
fn enter_leave_retry_discard_are_only_queued_never_acted_on() {
    let mut r = rig();
    r.open(WorldStatusView::closed());
    r.click_target(Target::Primary);
    assert_eq!(r.app.take_panel_actions(), vec![PanelAction::Enter]);
    assert_eq!(r.app.world_status().phase, PhaseView::Closed, "the App never changes the world view itself");
    // active -> leave
    r.app.set_world_status(WorldStatusView::with_phase(PhaseView::Active));
    r.step(|_| {});
    r.click_target(Target::Primary);
    assert_eq!(r.app.take_panel_actions(), vec![PanelAction::Leave]);
    // failed -> the retry action
    let mut f = WorldStatusView::with_phase(PhaseView::Failed);
    f.fail_reason = Some("no answer".into());
    r.app.set_world_status(f);
    r.step(|_| {});
    r.click_target(Target::Primary);
    assert_eq!(r.app.take_panel_actions(), vec![PanelAction::Leave]);
    // recovery: retry, then discard needs the confirm
    let mut v = WorldStatusView::with_phase(PhaseView::RecoveryRequired);
    v.recovery = Some(recovery(true, true));
    r.app.set_world_status(v);
    r.step(|_| {});
    r.click_target(Target::Retry);
    assert_eq!(r.app.take_panel_actions(), vec![PanelAction::RetryRecovery]);
    r.click_target(Target::Discard);
    assert!(r.app.take_panel_actions().is_empty(), "the first click only asks to confirm");
    // the confirm ignores pointer clicks for its first 600 ms (its own dt accumulation)
    r.run_frames(45);
    r.click_target(Target::ConfirmDiscard);
    assert_eq!(r.app.take_panel_actions(), vec![PanelAction::DiscardRecovery]);
    assert!(r.app.take_panel_actions().is_empty(), "drained");
}

#[test]
fn retry_note_from_the_host_is_drawn() {
    let mut r = rig();
    let mut v = WorldStatusView::with_phase(PhaseView::RecoveryRequired);
    v.recovery = Some(recovery(true, true));
    r.open(v.clone());
    let before = hash(&r);
    v.recovery.as_mut().unwrap().retry_note = Some("The game is not ready. Try again in a moment.".into());
    r.app.set_world_status(v);
    r.step(|_| {});
    assert_ne!(hash(&r), before);
}

// ---- hit testing against the camera widget and the stage drag -----------------------------------------------------

#[test]
fn the_panel_wins_over_the_camera_widget_and_the_stage_drag() {
    let mut r = rig();
    r.app.set_studio_active(true);
    for _ in 0..30 {
        r.step(|_| {});
    }
    let cam = r.app.camera_btn_pos(CameraAction::View(ViewPreset::FaceCloseUp)).unwrap();
    r.app.set_studio_panel_open(true);
    r.app.set_world_status(WorldStatusView::closed());
    r.step(|_| {});
    r.step(|_| {});
    let before = r.app.camera_readout();
    // a click where a camera button is does not reach the camera
    r.click_at(cam);
    for _ in 0..40 {
        r.step(|_| {});
    }
    assert_eq!(r.app.camera_readout().view, before.view, "no preset was applied");
    // dragging that STARTS in the dock does not orbit (the left two thirds of the stage stay live, see the M5 tests)
    let a = r.app.studio_panel_area();
    let s = r.cv.h as f32 / cac_ui::theme::DESIGN_H;
    let (x, y) = ((a.x + a.w / 2.0) * s, (a.y + a.h / 2.0) * s);
    r.mouse = Some((x, y));
    r.step(|i| i.mouse_down = true);
    r.mouse = Some((x + 120.0, y + 30.0));
    r.step(|i| i.mouse_down = true);
    r.mouse = Some((x + 240.0, y + 60.0));
    r.step(|i| i.mouse_down = true);
    r.step(|_| {});
    for _ in 0..30 {
        r.step(|_| {});
    }
    let after = r.app.camera_readout();
    assert!((after.yaw_deg - before.yaw_deg).abs() < 0.01 && (after.elev_deg - before.elev_deg).abs() < 0.01);
    // the wheel scrolls the panel, not the camera
    let d = after.distance;
    for _ in 0..30 {
        r.step(|i| i.wheel = -1.0);
    }
    assert!((r.app.camera_readout().distance - d).abs() < 0.001);
    // closed again: the camera button works as before
    r.mouse = None;
    r.app.set_studio_panel_open(false);
    r.step(|_| {});
    r.click_at(cam);
    for _ in 0..60 {
        r.step(|_| {});
    }
    assert_eq!(r.app.camera_readout().view, Some(ViewPreset::FaceCloseUp));
}

#[test]
fn wheel_over_the_panel_scrolls_it() {
    let mut r = rig();
    let mut v = WorldStatusView::with_phase(PhaseView::Failed);
    v.notes = (0..40).map(|i| format!("Note {i}: something the player should read about the world state.")).collect();
    v.facets = FacetName::ALL.iter().map(|f| FacetStatusView::new(*f, FacetAvail::Available)).collect();
    r.open(v);
    // the panel is docked to the right: the wheel scrolls it only over its own area
    let a = r.app.studio_panel_area();
    let s = r.cv.h as f32 / cac_ui::theme::DESIGN_H;
    r.mouse = Some(((a.x + a.w / 2.0) * s, (a.y + a.h / 2.0) * s));
    r.step(|_| {});
    assert_eq!(r.app.panel_scroll(), 0.0);
    for _ in 0..4 {
        r.step(|i| i.wheel = 1.0);
    }
    assert!(r.app.panel_scroll() > 0.0, "scrolled {}", r.app.panel_scroll());
}

// ---- keyboard and pad ---------------------------------------------------------------------------------------------

#[test]
fn keyboard_and_pad_drive_the_panel_when_it_is_the_focus_target() {
    for pad in [false, true] {
        let mut r = rig();
        r.open(closed_with_dressing_room());
        assert_eq!(r.app.focus_target(), FocusTarget::Panel);
        let browser_focus = r.app.focus_index();
        // Up goes to the last control (wraps), not the browser grid
        r.keys(&[Key::Down], pad);
        assert_eq!(r.app.focus_index(), browser_focus, "the browser did not move");
        assert_eq!(r.app.panel_focus(), Target::Primary);
        // walk to the dressing room (selects it), then to the primary and enter
        let mut guard = 0;
        while r.app.panel_focus() != Target::Card(Environment::DressingRoom) {
            r.keys(&[Key::Up], pad);
            guard += 1;
            assert!(guard < 12);
        }
        assert_eq!(r.app.take_panel_actions(), vec![PanelAction::SelectEnvironment(Environment::DressingRoom)]);
        while r.app.panel_focus() != Target::Primary {
            r.keys(&[Key::Down], pad);
            guard += 1;
            assert!(guard < 30);
        }
        r.keys(&[Key::Accept], pad);
        // passing over the (available) Current Location card on the way selected it again
        assert_eq!(r.app.take_panel_actions(), vec![PanelAction::SelectEnvironment(Environment::CurrentLocation), PanelAction::Enter]);
        // discard by keyboard needs two accepts and starts on Keep
        let mut v = WorldStatusView::with_phase(PhaseView::RecoveryRequired);
        v.recovery = Some(recovery(true, true));
        r.app.set_world_status(v);
        r.step(|_| {});
        while r.app.panel_focus() != Target::Discard {
            r.keys(&[Key::Down], pad);
            guard += 1;
            assert!(guard < 60);
        }
        r.keys(&[Key::Accept], pad);
        assert_eq!(r.app.panel_focus(), Target::ConfirmKeep);
        assert!(r.app.take_panel_actions().is_empty());
        r.keys(&[Key::Down, Key::Accept], pad);
        assert_eq!(r.app.take_panel_actions(), vec![PanelAction::DiscardRecovery]);
    }
}

#[test]
fn focus_key_cycles_panel_camera_and_browser() {
    let mut r = rig();
    r.app.set_studio_active(true);
    r.step(|_| {});
    assert_eq!(r.app.focus_target(), FocusTarget::Browser);
    r.keys(&[Key::StudioFocus], false);
    assert_eq!(r.app.focus_target(), FocusTarget::Camera, "live camera is reachable");
    assert!(r.app.camera_focus().is_some());
    r.keys(&[Key::StudioFocus], false);
    assert_eq!(r.app.focus_target(), FocusTarget::Browser);
    // with the panel open the camera is covered: panel <-> browser
    r.app.set_studio_panel_open(true);
    assert_eq!(r.app.focus_target(), FocusTarget::Panel);
    r.keys(&[Key::StudioFocus], false);
    assert_eq!(r.app.focus_target(), FocusTarget::Browser);
    r.keys(&[Key::StudioFocus], false);
    assert_eq!(r.app.focus_target(), FocusTarget::Panel);
    // not live and no panel: nothing but the browser
    let mut q = rig();
    q.keys(&[Key::StudioFocus], false);
    assert_eq!(q.app.focus_target(), FocusTarget::Browser);
    // a click outside the panel returns the focus to the browser
    r.mouse = Some((r.app.tab_pos(cac_ui::app::Tab::Hair).0, r.app.tab_pos(cac_ui::app::Tab::Hair).1));
    r.step(|i| i.click = true);
    assert_eq!(r.app.focus_target(), FocusTarget::Browser);
}

// ---- M6, M7 -----------------------------------------------------------------------------------------------------------

#[test]
fn m6_camera_readout_says_requested_until_the_host_confirms() {
    let mut r = rig();
    r.app.set_studio_active(true);
    r.run_frames(30);
    assert!(!r.app.camera_applied(), "default: not confirmed");
    let ro = r.app.camera_readout();
    let t = camera_ui::readout_text_applied(&ro, r.app.camera_applied());
    assert!(t.starts_with("Camera requested") && !t.contains("applied"), "{t}");
    assert!(camera_ui::readout_text(&ro).starts_with("Camera requested"), "the plain readout never claims it was applied");
    r.app.set_camera_applied(true);
    let t = camera_ui::readout_text_applied(&ro, r.app.camera_applied());
    assert!(t.starts_with("Camera applied (read back)") && !t.contains("requested"), "{t}");
    // the drawn screen follows the flag
    let a = {
        r.run_frames(2);
        hash(&r)
    };
    r.app.set_camera_applied(false);
    r.run_frames(2);
    assert_ne!(hash(&r), a);
}

impl Rig {
    fn run_frames(&mut self, n: usize) {
        for _ in 0..n {
            self.step(|_| {});
        }
    }
}

#[test]
fn m7_camera_buttons_are_reachable_by_keyboard_and_pad_including_reset() {
    for pad in [false, true] {
        let mut r = rig();
        r.app.set_studio_active(true);
        r.run_frames(40);
        r.keys(&[Key::StudioFocus], pad);
        assert_eq!(r.app.focus_target(), FocusTarget::Camera);
        // walk until the focus is on the Face preset, then accept
        let target = CameraAction::View(ViewPreset::FaceCloseUp);
        let mut guard = 0;
        while r.app.camera_focus() != Some(target) {
            r.keys(&[Key::Down, Key::Right], pad);
            guard += 1;
            assert!(guard < 30, "focus never reached Face: {:?}", r.app.camera_focus());
        }
        r.keys(&[Key::Accept], pad);
        r.run_frames(80);
        assert_eq!(r.app.camera_readout().view, Some(ViewPreset::FaceCloseUp), "pad={pad}");
        // another preset by the same route
        let before = r.app.camera_readout().view;
        r.keys(&[Key::Left], pad);
        r.keys(&[Key::Accept], pad);
        r.run_frames(80);
        assert_ne!(r.app.camera_readout().view, before);
        // Reset drops the named view (the camera is free again) without touching the look
        let changed = r.app.status_view().committed.clone();
        r.keys(&[Key::Reset], pad);
        r.run_frames(80);
        assert_eq!(r.app.status_view().committed, changed, "camera reset is not the look reset");
        // Back returns to the browser; navigation keys no longer go to the camera
        r.keys(&[Key::Back], pad);
        assert_eq!(r.app.focus_target(), FocusTarget::Browser);
        assert_eq!(r.app.camera_focus(), None);
    }
}

#[test]
fn m7_hints_list_real_keys_and_avoid_jargon() {
    use camera_ui::{hint_for, HintFor};
    let m = hint_for(HintFor::Mouse, None);
    assert!(m.contains("Reset") && m.contains("Middle click"), "{m}");
    assert!(!m.contains("Never locked"));
    let p = hint_for(HintFor::Pad, None);
    assert!(p.contains("focuses the camera buttons") && !p.contains("Camera key") && !p.contains("Never locked"), "{p}");
    let k = hint_for(HintFor::Pad, Some("A D W S orbit, Q E zoom"));
    assert!(k.contains("A D W S orbit, Q E zoom"), "{k}");
    let f = hint_for(HintFor::PadFocused, None);
    assert!(f.contains("Reset") && f.contains("Accept") && f.contains("Back"), "{f}");
    assert!(!camera_ui::LOCKED_REASON.contains("arrive"), "no promise of a future");
    assert_eq!(camera_ui::LOCKED_REASON, "Camera controls are off: not tested in the game yet");
}

#[test]
fn camera_layout_steps_stay_on_known_buttons() {
    let l = camera_ui::layout(cac_ui::canvas::Rect::new(0.0, 0.0, 1100.0, 300.0));
    for (a, _) in &l.buttons {
        for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let n = l.step(*a, dx, dy).expect("a neighbour");
            assert!(l.buttons.iter().any(|(b, _)| *b == n));
        }
    }
    assert_eq!(l.step(CameraAction::ZoomIn, 1, 0).is_some(), true);
}

// ---- BRIDGE: Back with the panel focused never reaches the browser; docking; camera readout ----------------------------

use cac_core::TryOnStatus as S;

fn trial_rig() -> Rig {
    let catalog = Arc::new(Catalog::from_tsv("1\tU\tHats & Caps\tAlpha Hat\n6\tU\tJackets & Coats\tDenim Jacket\n").unwrap());
    let mut backend = MockBackend::new(catalog, &[6], Gender::Female);
    backend.game_mut().slow = false;
    let mut r = Rig { app: App::new(Box::new(backend), Text::embedded().expect("font"), Gender::Female), cv: Canvas::new(1920, 1080), mouse: None };
    r.app.camera_widget_shown = true; // buttons off by default (owner 12-10); these tests use them
    r.run_frames(10);
    r
}

fn start_trial(r: &mut Rig) {
    // keyboard focus on a card tries the piece on (no pointer involved)
    r.keys(&[Key::Right], true);
    r.run_frames(60);
    assert!(matches!(r.app.status_view().status, S::Previewing(_) | S::Loading(_)), "a trial is running: {:?}", r.app.status_view().status);
}

#[test]
fn back_in_the_focused_panel_never_discards_the_try_on_preview() {
    let mut r = trial_rig();
    start_trial(&mut r);
    r.app.set_world_status(WorldStatusView::closed());
    r.app.set_studio_panel_open(true);
    r.run_frames(3);
    assert_eq!(r.app.focus_target(), FocusTarget::Panel);
    let before = r.app.status_view().status.clone();
    // move the panel focus off the chosen environment, then Back: a step back inside the panel, trial untouched
    r.keys(&[Key::Down, Key::Down, Key::Down, Key::Down, Key::Down], false);
    assert_ne!(r.app.panel_focus(), Target::Card(r.app.selected_environment()));
    r.keys(&[Key::Back], false);
    r.run_frames(30);
    assert!(r.app.studio_panel_open(), "the first Back stepped back inside the panel");
    assert_eq!(r.app.panel_focus(), Target::Card(r.app.selected_environment()));
    assert_eq!(r.app.status_view().status, before, "the trial survived");
    // Back with nowhere left to go closes the panel, and still does not reach the browser Back
    r.keys(&[Key::Back], false);
    r.run_frames(30);
    assert!(!r.app.studio_panel_open());
    assert_eq!(r.app.focus_target(), FocusTarget::Browser);
    assert_eq!(r.app.status_view().status, before, "closing the panel did not discard the preview");
    assert!(r.app.take_panel_actions().is_empty(), "Back queues no action");
    // now the browser has the focus again: its own Back is the one that discards
    r.keys(&[Key::Back], false);
    r.run_frames(60);
    assert_eq!(r.app.status_view().status, S::Idle, "the browser Back still works for the browser");
}

#[test]
fn back_while_confirming_a_discard_only_cancels_the_confirm_and_keeps_the_preview() {
    let mut r = trial_rig();
    start_trial(&mut r);
    let before = r.app.status_view().status.clone();
    let mut v = WorldStatusView::with_phase(PhaseView::RecoveryRequired);
    v.recovery = Some(recovery(true, true));
    r.open(v);
    r.click_target(Target::Discard);
    assert!(r.app.take_panel_actions().is_empty());
    r.keys(&[Key::Back], true);
    r.run_frames(10);
    assert!(r.app.studio_panel_open(), "Back cancelled the confirm, it did not close the panel");
    assert!(r.app.take_panel_actions().is_empty(), "and it did not discard the record");
    assert_eq!(r.app.status_view().status, before);
}

#[test]
fn back_works_the_same_on_a_pad() {
    let mut r = trial_rig();
    start_trial(&mut r);
    let before = r.app.status_view().status.clone();
    r.open(WorldStatusView::closed());
    r.keys(&[Key::Back], true);
    r.run_frames(20);
    assert!(!r.app.studio_panel_open());
    assert_eq!(r.app.status_view().status, before);
}

#[test]
fn the_entry_button_text_follows_the_refusal_and_enter_is_not_queued_while_blocked() {
    let mut r = rig();
    let mut v = closed_with_dressing_room();
    v.refusal = Some(EntryRefusal::unverified("x", vec![UnverifiedSignal { name: "mission".into(), detail: None }]));
    r.open(v);
    r.click_target(Target::Primary);
    assert!(r.app.take_panel_actions().is_empty(), "a blocked button queues nothing");
    let blocked = hash(&r);
    r.app.set_entry_refusal(None);
    r.step(|_| {});
    assert_ne!(hash(&r), blocked, "the button text and banner change when the refusal clears");
    r.click_target(Target::Primary);
    assert_eq!(r.app.take_panel_actions(), vec![PanelAction::Enter]);
}

#[test]
fn the_stage_centre_column_stays_unobstructed_at_16_9_and_21_9() {
    for (w, h) in [(1920u32, 1080u32), (2560, 1080), (3440, 1440)] {
        let catalog = Arc::new(Catalog::from_tsv(CATALOG).unwrap());
        let mut backend = MockBackend::new(catalog, &[6], Gender::Female);
        backend.game_mut().slow = false;
        let mut r = Rig { app: App::new(Box::new(backend), Text::embedded().expect("font"), Gender::Female), cv: Canvas::new(w, h), mouse: None };
        r.app.camera_widget_shown = true; // buttons off by default (owner 12-10); these tests use them
        r.app.overlay = true;
        r.run_frames(5);
        let mut v = WorldStatusView::with_phase(PhaseView::RecoveryRequired);
        v.recovery = Some(recovery(true, true));
        v.facets = FacetName::ALL.iter().map(|f| FacetStatusView::new(*f, FacetAvail::Available)).collect();
        r.open(v);
        let area = r.app.studio_panel_area();
        let s = h as f32 / cac_ui::theme::DESIGN_H;
        let w_design = w as f32 / s;
        // ultrawide screens keep the shell in a centred 16:9 span (commit 5e892e3b3); the stage is inside it
        let (sx, sw) = cac_ui::theme::shell_bounds(w_design, h as f32 / s);
        let (rail, tabs_w) = (r.app.geo().rail.w, r.app.geo().panel.w);
        let centre_l = sx + rail;
        let centre_r = sx + sw - tabs_w;
        // the docked panel sits at the right of the stage and never reaches the middle column
        let mid = (centre_l + centre_r) / 2.0;
        assert!(area.x >= mid + (centre_r - centre_l) * 0.15, "{w}x{h}: panel starts at {} but the middle is {mid}", area.x);
        assert!(area.right() <= sx + sw + 0.5);
        // pixel check: in the overlay the stage is transparent, and with the panel open the middle column still is
        let (cx0, cx1) = (mid - (centre_r - centre_l) * 0.15, mid + (centre_r - centre_l) * 0.15);
        let (y0, y1) = (cac_ui::theme::TOP_BAR_H + 200.0, h as f32 / s - 300.0);
        let mut opaque = 0usize;
        let mut total = 0usize;
        for py in ((y0 * s) as u32..(y1 * s) as u32).step_by(7) {
            for px in ((cx0 * s) as u32..(cx1 * s) as u32).step_by(7) {
                total += 1;
                if r.cv.px[((py * w + px) * 4 + 3) as usize] != 0 {
                    opaque += 1;
                }
            }
        }
        assert!(total > 100);
        assert_eq!(opaque, 0, "{w}x{h}: {opaque} of {total} sampled pixels in the character's column are covered");
    }
}

#[test]
fn the_panel_wins_only_inside_its_own_dock_and_the_stage_stays_live_beside_it() {
    let mut r = rig();
    r.app.set_studio_active(true);
    r.run_frames(30);
    r.app.set_studio_panel_open(true);
    r.app.set_world_status(WorldStatusView::closed());
    r.run_frames(3);
    let a = r.app.studio_panel_area();
    let s = r.cv.h as f32 / cac_ui::theme::DESIGN_H;
    // the stage point (the character) is outside the dock
    let (x, y) = r.app.stage_point();
    assert!(!a.contains(x / s, y / s), "the character is not under the panel");
    // clicking the dock reaches the panel, never the browser behind it
    let p = r.app.panel_target_pos(Target::Primary).unwrap();
    assert!(a.contains(p.0 / s, p.1 / s));
}

#[test]
fn camera_readout_stays_requested_until_the_host_confirms_even_with_the_panel_docked() {
    let mut r = rig();
    r.app.set_studio_active(true);
    r.run_frames(30);
    r.app.set_studio_panel_open(true);
    r.run_frames(3);
    r.app.set_studio_panel_open(false);
    r.run_frames(3);
    assert!(!r.app.camera_applied());
    let ro = r.app.camera_readout();
    assert!(camera_ui::readout_text_applied(&ro, r.app.camera_applied()).starts_with("Camera requested"));
    // a pointer click on the stage or a panel interaction never flips it
    r.app.set_studio_panel_open(true);
    r.run_frames(3);
    r.click_target(Target::Primary);
    assert!(!r.app.camera_applied());
    r.app.set_camera_applied(true);
    assert!(camera_ui::readout_text_applied(&ro, r.app.camera_applied()).starts_with("Camera applied (read back)"));
    r.app.set_camera_applied(false);
    assert!(camera_ui::readout_text_applied(&ro, r.app.camera_applied()).starts_with("Camera requested"));
}

// ---- FIX: review findings H1, M1 to M5, L7 ------------------------------------------------------------------------------

fn recovery_view() -> WorldStatusView {
    let mut v = WorldStatusView::with_phase(PhaseView::RecoveryRequired);
    v.recovery = Some(recovery(true, true));
    v
}

#[test]
fn h1_a_double_click_on_discard_record_never_discards() {
    let mut r = rig();
    r.open(recovery_view());
    let p = r.app.panel_target_pos(Target::Discard).unwrap();
    // two clicks on the very same pixels, one frame apart (a double click)
    r.mouse = Some(p);
    r.step(|i| i.click = true);
    r.step(|_| {});
    r.step(|i| i.click = true);
    r.step(|_| {});
    assert!(r.app.take_panel_actions().is_empty(), "a double click on Discard record... queued {:?}", r.app.take_panel_actions());
    assert_eq!(r.app.panel_focus(), Target::ConfirmKeep, "the confirm is open with Keep focused");
    // a click on the confirm's Discard button just after it opened is ignored as well
    let c = r.app.panel_target_pos(Target::ConfirmDiscard).unwrap();
    r.click_at(c);
    assert!(r.app.take_panel_actions().is_empty());
    assert_eq!(r.app.panel_focus(), Target::ConfirmKeep, "the ignored click did not move the focus to Discard");
    // a later deliberate click discards
    r.run_frames(45);
    let c = r.app.panel_target_pos(Target::ConfirmDiscard).unwrap();
    r.click_at(c);
    assert_eq!(r.app.take_panel_actions(), vec![PanelAction::DiscardRecovery]);
}

#[test]
fn h1_the_guard_uses_the_apps_own_clock_not_wall_time() {
    let mut r = rig();
    r.open(recovery_view());
    r.click_target(Target::Discard);
    // 580 ms of frames (dt 16 each = 36 frames) is not enough, 700 ms is
    r.run_frames(33);
    let c = r.app.panel_target_pos(Target::ConfirmDiscard).unwrap();
    r.mouse = Some(c);
    r.step(|i| i.click = true);
    assert!(r.app.take_panel_actions().is_empty(), "still inside the guard");
    r.mouse = None;
    r.step(|i| i.dt_ms = 700);
    let c = r.app.panel_target_pos(Target::ConfirmDiscard).unwrap();
    r.click_at(c);
    assert_eq!(r.app.take_panel_actions(), vec![PanelAction::DiscardRecovery]);
}

#[test]
fn h1_keyboard_and_pad_behaviour_is_unchanged_keep_is_the_default_and_no_wait_is_needed() {
    for pad in [false, true] {
        let mut r = rig();
        r.open(recovery_view());
        while r.app.panel_focus() != Target::Discard {
            r.keys(&[Key::Down], pad);
        }
        r.keys(&[Key::Accept], pad);
        assert_eq!(r.app.panel_focus(), Target::ConfirmKeep);
        r.keys(&[Key::Accept], pad);
        assert!(r.app.take_panel_actions().is_empty(), "Accept on the default keeps the record");
        r.keys(&[Key::Accept], pad);
        r.keys(&[Key::Down, Key::Accept], pad);
        assert_eq!(r.app.take_panel_actions(), vec![PanelAction::DiscardRecovery], "a deliberate key press needs no wait");
    }
}

fn tab_click(r: &mut Rig, t: cac_ui::app::Tab) {
    let p = r.app.tab_pos(t);
    r.mouse = Some(p);
    r.step(|i| i.click = true);
    r.mouse = None;
    r.step(|_| {});
}

#[test]
fn m1_while_the_panel_has_the_focus_the_hidden_wardrobe_gets_no_key() {
    let keys = [
        Key::Left,
        Key::Right,
        Key::Save,
        Key::Undo,
        Key::Redo,
        Key::Reset,
        Key::TabNext,
        Key::TabPrev,
        Key::Fits,
        Key::VarNext,
        Key::VarPrev,
        Key::CatNext,
        Key::CatPrev,
        Key::Search,
        Key::Backspace,
    ];
    // control: with the panel closed these keys DO act (Save / Undo / Reset leave a note)
    for k in [Key::Save, Key::Undo, Key::Reset] {
        let mut c = rig();
        c.keys(&[k], true);
        assert!(c.app.note_text().is_some(), "{k:?} acts with the panel closed");
    }
    for pad in [false, true] {
        for k in keys {
            let mut r = rig();
            r.open(WorldStatusView::closed());
            assert_eq!(r.app.focus_target(), FocusTarget::Panel);
            let (tab, idx) = (r.app.tab, r.app.focus_index());
            r.keys(&[k], pad);
            r.run_frames(2);
            assert!(r.app.note_text().is_none(), "{k:?}: the hidden wardrobe acted ({:?})", r.app.note_text());
            assert_eq!((r.app.tab, r.app.focus_index()), (tab, idx), "{k:?}: the hidden wardrobe moved");
            assert!(r.app.take_panel_actions().is_empty(), "{k:?}: no panel action either");
            assert!(r.app.studio_panel_open() && r.app.focus_target() == FocusTarget::Panel);
        }
    }
}

#[test]
fn m1_pad_a_and_back_after_a_mouse_click_on_a_tab_touch_neither_the_covered_cards_nor_back() {
    let mut r = trial_rig();
    start_trial(&mut r);
    let before = r.app.status_view().status.clone();
    r.app.set_world_status(WorldStatusView::closed());
    r.app.set_studio_panel_open(true);
    r.run_frames(3);
    tab_click(&mut r, cac_ui::app::Tab::Clothing);
    assert_eq!(r.app.focus_target(), FocusTarget::Browser, "the click moved the focus off the panel");
    let idx = r.app.focus_index();
    r.keys(&[Key::Accept], true);
    r.keys(&[Key::Right, Key::Down], true);
    r.keys(&[Key::Back], true);
    r.run_frames(40);
    assert_eq!(r.app.focus_index(), idx, "no card focus moved");
    assert_eq!(r.app.status_view().status, before, "no try-on started, committed or discarded");
    assert!(r.app.take_panel_actions().is_empty());
    assert!(r.app.studio_panel_open(), "the first Back only returned the focus to the panel");
    assert_eq!(r.app.focus_target(), FocusTarget::Panel);
}

#[test]
fn m2_a_right_click_with_the_panel_open_never_discards_a_try_on() {
    // over the panel
    let mut r = trial_rig();
    start_trial(&mut r);
    let before = r.app.status_view().status.clone();
    r.open(recovery_view());
    let p = r.app.panel_target_pos(Target::Primary).unwrap();
    // `pad: true` keeps the device on the pad, so the pointer's hover cannot end the (keyboard-started) trial: only the
    // right click itself is under test
    r.mouse = Some(p);
    r.step(|i| {
        i.right_click = true;
        i.pad = true;
    });
    r.mouse = None;
    r.run_frames(40);
    assert_eq!(r.app.status_view().status, before, "right click over the panel kept the preview");
    assert!(r.app.studio_panel_open(), "recovery is pending: the right click did not close the panel");
    assert_eq!(r.app.note_text(), Some(cac_ui::app::PANEL_CLOSE_BLOCKED));
    // over the rest of the screen while the panel is open
    r.mouse = Some(r.app.tab_pos(cac_ui::app::Tab::Hair));
    r.step(|i| {
        i.right_click = true;
        i.pad = true;
    });
    r.mouse = None;
    r.run_frames(40);
    assert_eq!(r.app.status_view().status, before);
    // control: with the panel closed a right click is the browser Back and discards the preview
    r.app.set_studio_panel_open(false);
    r.mouse = Some(r.app.tab_pos(cac_ui::app::Tab::Hair));
    r.step(|i| {
        i.right_click = true;
        i.pad = true;
    });
    r.mouse = None;
    r.run_frames(60);
    assert_eq!(r.app.status_view().status, S::Idle);
}

#[test]
fn m2_a_right_click_is_the_panels_back_and_closes_it_when_nothing_is_pending() {
    let mut r = trial_rig();
    start_trial(&mut r);
    let before = r.app.status_view().status.clone();
    r.open(WorldStatusView::closed());
    r.mouse = r.app.panel_target_pos(Target::Primary);
    let right = |r: &mut Rig| {
        r.step(|i| {
            i.right_click = true;
            i.pad = true;
        });
        r.mouse = None;
        r.run_frames(30);
    };
    // move the panel focus off the chosen environment: the first right click is a step back inside the panel
    r.keys(&[Key::Down, Key::Down, Key::Down], true);
    assert_ne!(r.app.panel_focus(), Target::Card(r.app.selected_environment()));
    right(&mut r);
    assert!(r.app.studio_panel_open(), "the first Back stepped the focus back to the chosen environment");
    assert_eq!(r.app.panel_focus(), Target::Card(r.app.selected_environment()));
    right(&mut r);
    assert!(!r.app.studio_panel_open(), "nothing is pending, so the last step closes the panel");
    assert_eq!(r.app.status_view().status, before);
}

#[test]
fn m2_the_model_browser_and_its_confirm_card_keep_taking_the_right_click_as_back_never_a_try_on_discard() {
    let mut r = trial_rig();
    start_trial(&mut r);
    let before = r.app.status_view().status.clone();
    r.app.set_model_browser_open(true);
    r.run_frames(3);
    r.mouse = Some(r.app.stage_point());
    r.step(|i| {
        i.right_click = true;
        i.pad = true;
    });
    r.mouse = None;
    r.run_frames(40);
    assert!(!r.app.model_browser_open(), "the right click closed the browser");
    assert_eq!(r.app.status_view().status, before, "and did not discard the preview");
}

#[test]
fn m3_a_closed_panel_is_reopened_by_the_focus_key_when_the_world_needs_attention() {
    for (phase, record) in [(PhaseView::RecoveryRequired, true), (PhaseView::Failed, false), (PhaseView::Active, false), (PhaseView::Leaving, false)] {
        for pad in [false, true] {
            let mut r = rig();
            let mut v = WorldStatusView::with_phase(phase);
            if record {
                v.recovery = Some(recovery(true, true));
            }
            r.app.set_world_status(v);
            r.run_frames(3);
            assert!(!r.app.studio_panel_open());
            r.keys(&[Key::StudioFocus], pad);
            assert!(r.app.studio_panel_open(), "{phase:?}: V / L3 reopened the closed panel");
            assert_eq!(r.app.focus_target(), FocusTarget::Panel);
        }
    }
    // a calm, closed world does not pop the panel open
    let mut r = rig();
    r.app.set_world_status(WorldStatusView::closed());
    r.keys(&[Key::StudioFocus], true);
    assert!(!r.app.studio_panel_open());
    // an Off phase that still keeps a record counts as needing attention
    let mut v = WorldStatusView::with_phase(PhaseView::Off);
    v.recovery = Some(recovery(true, true));
    r.app.set_world_status(v);
    r.keys(&[Key::StudioFocus], true);
    assert!(r.app.studio_panel_open());
}

#[test]
fn m3_back_does_not_close_the_panel_while_recovery_or_a_failed_restore_needs_a_decision() {
    for phase in [PhaseView::RecoveryRequired, PhaseView::Failed] {
        for pad in [false, true] {
            let mut r = rig();
            let mut v = WorldStatusView::with_phase(phase);
            v.recovery = Some(recovery(true, true));
            r.open(v);
            // walk the focus off the card, then Back: a step back inside the panel
            r.keys(&[Key::Down, Key::Down, Key::Down, Key::Down, Key::Down], pad);
            r.keys(&[Key::Back], pad);
            assert!(r.app.studio_panel_open());
            assert_eq!(r.app.panel_focus(), Target::Card(r.app.selected_environment()));
            assert!(r.app.note_text().is_none(), "the step back says nothing");
            // the last step is a no-op with a visible hint
            r.keys(&[Key::Back], pad);
            assert!(r.app.studio_panel_open(), "{phase:?}: Back must not close the panel");
            assert_eq!(r.app.note_text(), Some("Choose Retry or Keep the record"));
            assert_eq!(r.app.focus_target(), FocusTarget::Panel);
            assert!(r.app.take_panel_actions().is_empty());
        }
    }
    // other phases still close on the last Back
    for phase in [PhaseView::Closed, PhaseView::Active] {
        let mut r = rig();
        r.open(WorldStatusView::with_phase(phase));
        r.keys(&[Key::Back], true);
        assert!(!r.app.studio_panel_open(), "{phase:?}");
    }
}

#[test]
fn m4_opening_the_panel_and_pressing_accept_never_queues_enter() {
    for pad in [false, true] {
        let mut r = rig();
        r.open(WorldStatusView::closed());
        assert_eq!(r.app.panel_focus(), Target::Card(Environment::CurrentLocation));
        r.keys(&[Key::Accept], pad);
        assert!(r.app.take_panel_actions().is_empty(), "Accept on the chosen card only selects it");
        r.keys(&[Key::Accept, Key::Accept], pad);
        assert!(r.app.take_panel_actions().is_empty());
        // a click on the chosen card does not enter either
        r.click_target(Target::Card(Environment::CurrentLocation));
        assert!(r.app.take_panel_actions().is_empty());
        // Enter comes only from the primary button
        r.click_target(Target::Primary);
        assert_eq!(r.app.take_panel_actions(), vec![PanelAction::Enter]);
    }
}

#[test]
fn l7_the_dock_and_panel_hold_together_at_4_3_1_1_and_portrait() {
    for (w, h) in [(1440u32, 1080u32), (1080, 1080), (1080, 1920), (800, 600)] {
        let catalog = Arc::new(Catalog::from_tsv(CATALOG).unwrap());
        let mut backend = MockBackend::new(catalog, &[6], Gender::Female);
        backend.game_mut().slow = false;
        let mut r = Rig { app: App::new(Box::new(backend), Text::embedded().expect("font"), Gender::Female), cv: Canvas::new(w, h), mouse: None };
        r.app.camera_widget_shown = true; // buttons off by default (owner 12-10); these tests use them
        r.run_frames(3);
        let mut v = recovery_view();
        v.facets = FacetName::ALL.iter().map(|f| FacetStatusView::new(*f, FacetAvail::Available)).collect();
        r.open(v);
        r.run_frames(3);
        // the window's width in design units (theme::fit: a narrow window gets a smaller scale, never overlapping columns)
        let w_design = r.app.fit(w, h).1;
        let a = r.app.studio_panel_area();
        assert!(a.w > 0.0 && a.h > 0.0 && a.x >= 0.0 && a.right() <= w_design + 0.5, "{w}x{h}: dock {a:?} in {w_design}");
        assert!(a.w <= cac_ui::theme::PANEL_W + w_design / 3.0, "{w}x{h}: dock {} is not wider than the panel plus a third of the stage", a.w);
        if w_design < cac_ui::theme::RAIL_W + cac_ui::theme::PANEL_W {
            assert!(a.w <= cac_ui::theme::PANEL_W + 0.5, "{w}x{h}: no stage left, so the dock is the panel alone");
        }
        for t in [Target::Card(Environment::CurrentLocation), Target::Primary, Target::Retry] {
            let p = r.app.panel_target_pos(t).unwrap_or_else(|| panic!("{w}x{h}: {t:?} not laid out"));
            assert!(p.0.is_finite() && p.1.is_finite());
        }
        // the panel still works at this aspect: the keyboard walks to Retry (the panel scrolls it into view) and accepts
        let mut guard = 0;
        while r.app.panel_focus() != Target::Retry {
            r.keys(&[Key::Down], true);
            guard += 1;
            assert!(guard < 20, "{w}x{h}: Retry unreachable");
        }
        r.run_frames(2);
        let p = r.app.panel_target_pos(Target::Retry).unwrap();
        assert!(p.1 >= 0.0 && p.1 <= h as f32, "{w}x{h}: the focused Retry button is scrolled into view");
        r.keys(&[Key::Accept], true);
        assert_eq!(r.app.take_panel_actions(), vec![PanelAction::RetryRecovery], "{w}x{h}");
    }
}
