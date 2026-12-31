//! The camera widget and the environment selector, rendered on the software canvas: layout, hit testing, states
//! and the fail-closed entry message. Uses the bundled font, so it always runs.

use cac_core::camera::{CameraKeys, ViewPreset};
use cac_core::presenter::{Focus, StagePresenter};
use cac_core::{Availability, Environment};
use cac_ui::camera_ui::{self, CameraAction, CameraWidget, Orbit};
use cac_ui::canvas::{Canvas, Rect};
use cac_ui::environment::*;
use cac_ui::gfx::Gfx;
use cac_ui::text::Text;
use cac_ui::theme::*;

struct R {
    tx: Text,
    cv: Canvas,
}

fn rig(w: u32, h: u32) -> R {
    R { tx: Text::embedded().expect("embedded font"), cv: Canvas::new(w, h) }
}

impl R {
    fn gfx(&mut self) -> Gfx<'_> {
        let s = self.cv.h as f32 / DESIGN_H;
        Gfx { cv: &mut self.cv, tx: &mut self.tx, s }
    }
    fn area(&self) -> Rect {
        let s = self.cv.h as f32 / DESIGN_H;
        Rect::new(0.0, 0.0, self.cv.w as f32 / s, DESIGN_H)
    }
    fn hash(&self) -> u64 {
        self.cv.px.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3))
    }
    fn lit(&self, r: Rect) -> usize {
        let s = self.cv.h as f32 / DESIGN_H;
        let (x0, y0, x1, y1) = ((r.x * s) as u32, (r.y * s) as u32, ((r.right() * s) as u32).min(self.cv.w), ((r.bottom() * s) as u32).min(self.cv.h));
        let mut n = 0;
        for y in y0..y1 {
            for x in x0..x1 {
                let i = ((y * self.cv.w + x) * 4) as usize;
                if self.cv.px[i + 3] != 0 && (self.cv.px[i] as u32 + self.cv.px[i + 1] as u32 + self.cv.px[i + 2] as u32) > 0 {
                    n += 1;
                }
            }
        }
        n
    }
}

fn centre(r: &Rect) -> (f32, f32) {
    (r.x + r.w / 2.0, r.y + r.h / 2.0)
}

// ---- camera widget -------------------------------------------------------------------------------------------

#[test]
fn locked_camera_draws_the_reason_and_returns_no_action() {
    let mut r = rig(1280, 720);
    let area = Rect::new(400.0, 600.0, 1000.0, 300.0);
    let l = camera_ui::layout(area);
    let w = CameraWidget::locked(camera_ui::LOCKED_REASON);
    r.gfx().clear(GRAPHITE);
    let blank = r.hash();
    let mut g = r.gfx();
    camera_ui::draw(&mut g, &l, &w, None, false, false);
    assert_ne!(r.hash(), blank, "something was drawn");
    for (a, rect) in &l.buttons {
        let (x, y) = centre(rect);
        assert_eq!(l.hit(&w, x, y), None, "{a:?} is not clickable while locked");
    }
    assert!(!w.is_ready());
}

#[test]
fn ready_camera_hits_every_button_and_marks_the_active_view() {
    let mut r = rig(1280, 720);
    let l = camera_ui::layout(Rect::new(300.0, 600.0, 1100.0, 300.0));
    let mut w = CameraWidget { avail: camera_ui::CameraAvail::Ready, active: None, moving: false };
    for (a, rect) in &l.buttons {
        let (x, y) = centre(rect);
        assert_eq!(l.hit(&w, x, y), Some(*a));
    }
    assert_eq!(l.hit(&w, -5.0, -5.0), None);
    // every view of the table that the widget exposes is a distinct button
    let views: Vec<ViewPreset> = l.buttons.iter().filter_map(|(a, _)| if let CameraAction::View(v) = a { Some(*v) } else { None }).collect();
    for v in [ViewPreset::Front, ViewPreset::SideLeft, ViewPreset::SideRight, ViewPreset::Rear, ViewPreset::ThreeQuarter, ViewPreset::FullBody, ViewPreset::UpperBody, ViewPreset::FaceCloseUp, ViewPreset::FeetInspection] {
        assert_eq!(views.iter().filter(|x| **x == v).count(), 1, "{v:?}");
    }
    assert!(l.buttons.iter().any(|(a, _)| *a == CameraAction::Reset));
    // the active view changes the picture, only there
    r.gfx().clear(GRAPHITE);
    camera_ui::draw(&mut r.gfx(), &l, &w, None, false, false);
    let plain = r.hash();
    w.active = Some(ViewPreset::FaceCloseUp);
    r.gfx().clear(GRAPHITE);
    camera_ui::draw(&mut r.gfx(), &l, &w, None, false, false);
    assert_ne!(r.hash(), plain);
    // determinism
    let a = r.hash();
    r.gfx().clear(GRAPHITE);
    camera_ui::draw(&mut r.gfx(), &l, &w, None, false, false);
    assert_eq!(r.hash(), a);
}

#[test]
fn held_buttons_map_to_the_keyboard_equivalents() {
    assert_eq!(CameraAction::Orbit(Orbit::Left).held(), Some(CameraKeys { orbit_left: true, ..Default::default() }));
    assert_eq!(CameraAction::ZoomIn.held().unwrap().to_input().zoom_trigger, 1.0);
    assert_eq!(CameraAction::ZoomOut.held().unwrap().to_input().zoom_trigger, -1.0);
    assert_eq!(CameraAction::View(ViewPreset::Rear).held(), None);
    assert_eq!(CameraAction::Reset.held(), None);
}

#[test]
fn widget_follows_the_presenter_readout() {
    let mut p = StagePresenter::new();
    p.select_view(ViewPreset::FeetInspection);
    let w = CameraWidget::from_readout(&p.readout());
    assert!(w.is_ready() && w.moving);
    assert_eq!(w.active, Some(ViewPreset::FeetInspection));
    p.frame(16.0, &cac_core::CameraInput { drag_dx: 5.0, ..Default::default() });
    assert_eq!(CameraWidget::from_readout(&p.readout()).active, None, "a manual drag leaves the preset");
    assert_eq!(p.readout().focus, Focus::Body);
}

// ---- environment selector ------------------------------------------------------------------------------------

#[test]
fn availability_is_the_evidence_based_one_and_roles_follow_the_spec() {
    let e = entries();
    assert_eq!(e.len(), Environment::ALL.len());
    let by = |x: Environment| e.iter().find(|v| v.env == x).unwrap();
    // Dressing Room: preferred default but locked, with a reason; never available on invention
    assert_eq!(by(Environment::DressingRoom).role, Role::PreferredDefault);
    assert!(!by(Environment::DressingRoom).available() && by(Environment::DressingRoom).reason().is_some());
    assert_eq!(by(Environment::DogIsland).role, Role::Scenic);
    assert!(!by(Environment::DogIsland).available());
    assert_eq!(by(Environment::CharacterStudio).role, Role::NeutralStage);
    assert!(!by(Environment::CharacterStudio).available());
    assert_eq!(by(Environment::FloatingPlatform).role, Role::Fallback);
    assert!(!by(Environment::FloatingPlatform).available());
    assert_eq!(by(Environment::CurrentLocation).role, Role::DevelopmentOnly);
    assert!(by(Environment::CurrentLocation).available());
    assert_eq!(e.iter().filter(|v| v.available()).count(), 1);
    for v in &e {
        assert_eq!(v.availability, v.env.availability(), "single source of truth");
        if let Some(r) = v.reason() {
            assert!(r.len() > 10 && !r.chars().any(|c| c.is_ascii_digit()), "reason is plain words, no invented numbers: {r}");
        }
        assert!(!purpose(v.env).is_empty());
    }
}

#[test]
fn default_choice_is_the_first_available_and_locked_entries_cannot_be_chosen() {
    let mut s = EnvironmentScreen::new(None);
    assert_eq!(s.selected(), Environment::CurrentLocation, "Dressing Room is preferred but locked");
    assert!(s.can_enter());
    for e in [Environment::DressingRoom, Environment::DogIsland, Environment::CharacterStudio, Environment::FloatingPlatform] {
        let err = s.select(e).unwrap_err();
        assert_eq!(Environment::availability(e), Availability::Locked(err));
        assert_eq!(s.selected(), Environment::CurrentLocation, "unchanged");
    }
    // a remembered locked choice is ignored; a remembered available one is kept
    assert_eq!(EnvironmentScreen::new(Some(Environment::DogIsland)).selected(), Environment::CurrentLocation);
    assert_eq!(EnvironmentScreen::new(Some(Environment::CurrentLocation)).selected(), Environment::CurrentLocation);
}

#[test]
fn keyboard_and_pad_navigation() {
    let mut s = EnvironmentScreen::new(None);
    // Up from Current Location (last) lands on the platform: locked, reported, selection unchanged
    assert_eq!(s.key(EnvKey::Up), Some(EnvEvent::LockedFocus(Environment::FloatingPlatform)));
    assert_eq!(s.focused(), Environment::FloatingPlatform);
    assert_eq!(s.selected(), Environment::CurrentLocation);
    // accept on a locked row never enters
    assert_eq!(s.key(EnvKey::Accept), Some(EnvEvent::LockedFocus(Environment::FloatingPlatform)));
    assert_eq!(s.key(EnvKey::Down), Some(EnvEvent::Selected(Environment::CurrentLocation)));
    assert_eq!(s.key(EnvKey::Accept), Some(EnvEvent::Enter(Environment::CurrentLocation)));
    // wraps around
    for _ in 0..Environment::ALL.len() {
        s.key(EnvKey::Down);
    }
    assert_eq!(s.focused(), Environment::CurrentLocation);
}

#[test]
fn clicks_select_available_report_locked_and_enter() {
    let mut r = rig(1920, 1080);
    let mut s = EnvironmentScreen::new(None);
    let area = Rect::new(0.0, 0.0, 720.0, 1100.0);
    let l = s.draw(&mut r.gfx(), area, None, false);
    let card = |e: Environment| l.cards.iter().find(|(x, _)| *x == e).unwrap().1;
    let (x, y) = centre(&card(Environment::DressingRoom));
    assert_eq!(s.click(&l, x, y), Some(EnvEvent::LockedFocus(Environment::DressingRoom)));
    assert_eq!(s.selected(), Environment::CurrentLocation);
    let (x, y) = centre(&card(Environment::CurrentLocation));
    assert_eq!(s.click(&l, x, y), Some(EnvEvent::Selected(Environment::CurrentLocation)));
    let (x, y) = centre(&l.enter);
    assert_eq!(s.click(&l, x, y), Some(EnvEvent::Enter(Environment::CurrentLocation)));
    assert_eq!(s.click(&l, -1.0, -1.0), None);
    // cards are inside the area, in order, without overlap
    let mut prev = f32::MIN;
    for (_, c) in &l.cards {
        assert!(c.x >= area.x && c.right() <= area.right() && c.y >= prev);
        prev = c.bottom();
    }
    assert!(l.enter.bottom() <= area.bottom());
}

#[test]
fn rendering_changes_with_state_and_is_deterministic() {
    let mut r = rig(1280, 720);
    let area = Rect::new(0.0, 0.0, 720.0, 1100.0);
    let s = EnvironmentScreen::new(None);
    r.gfx().clear(SLATE);
    s.draw(&mut r.gfx(), area, None, false);
    let base = r.hash();
    r.gfx().clear(SLATE);
    s.draw(&mut r.gfx(), area, None, false);
    assert_eq!(r.hash(), base, "deterministic");
    r.gfx().clear(SLATE);
    s.draw(&mut r.gfx(), area, Some(Environment::DogIsland), false);
    assert_ne!(r.hash(), base, "hover shows");
    r.gfx().clear(SLATE);
    s.draw(&mut r.gfx(), area, None, true);
    assert_ne!(r.hash(), base, "pad hints and focus ring show");
}

fn refusal(n: usize) -> EntryRefusal {
    EntryRefusal {
        kind: RefusalKind::Unverified,
        reason: "The gate could not read these values from the game.".into(),
        signals: (0..n).map(|i| UnverifiedSignal { name: format!("signal {i}"), detail: if i % 2 == 0 { Some("no reading yet".into()) } else { None } }).collect(),
    }
}

#[test]
fn refusal_message_is_verbatim_and_the_banner_lists_the_unverified_signals() {
    assert_eq!(REFUSAL_MESSAGE, "Unable to enter Wardrobe Studio: game state could not be verified.");
    let mut r = rig(1920, 1080);
    let area = Rect::new(0.0, 0.0, 720.0, 1440.0);
    let mut s = EnvironmentScreen::new(None);
    r.gfx().clear(SLATE);
    let l0 = s.draw(&mut r.gfx(), area, None, false);
    assert!(l0.banner.is_none());
    let plain = r.hash();
    s.set_refusal(Some(refusal(3)));
    r.gfx().clear(SLATE);
    let l = s.draw(&mut r.gfx(), area, None, false);
    let b = l.banner.expect("banner when refused");
    assert_ne!(r.hash(), plain);
    assert!(b.bottom() <= l.cards[0].1.y, "banner above the cards");
    assert!(l.enter.bottom() <= area.bottom(), "everything still fits");
    assert!(r.lit(b) > 1000, "banner has content");
    // more signals: taller banner, capped list, same cards pushed down; the screen stays inside the area
    let mut heights = vec![];
    for n in [0usize, 1, 3, MAX_SIGNALS_SHOWN, MAX_SIGNALS_SHOWN + 5, 200] {
        s.set_refusal(Some(refusal(n)));
        let l = s.layout(None, area);
        heights.push(l.banner.unwrap().h);
        assert!(l.enter.bottom() <= area.bottom(), "n={n}: {:?}", l.enter);
    }
    assert!(heights[2] > heights[1] && heights[3] > heights[2]);
    assert!((heights[5] - heights[4]).abs() < 1e-3, "the list is capped, 'and N more' is one line");
    // clearing it by choosing an available entry
    s.set_refusal(Some(refusal(2)));
    let l = s.layout(None, area);
    let (x, y) = centre(&l.cards.iter().find(|(e, _)| *e == Environment::CurrentLocation).unwrap().1);
    s.click(&l, x, y);
    assert!(s.refusal.is_none());
    // a refusal with no reason or no list still renders the message
    s.set_refusal(Some(EntryRefusal::default()));
    r.gfx().clear(SLATE);
    let l = s.draw(&mut r.gfx(), area, None, false);
    assert!(r.lit(l.banner.unwrap()) > 500);
}

#[test]
fn the_banner_text_wraps_inside_a_narrow_panel() {
    let mut r = rig(1280, 720);
    let area = Rect::new(0.0, 0.0, 420.0, 1440.0);
    let mut s = EnvironmentScreen::new(None);
    s.set_refusal(Some(EntryRefusal { reason: "x ".repeat(120), signals: refusal(9).signals, ..EntryRefusal::default() }));
    let l = s.draw(&mut r.gfx(), area, None, false);
    assert!(l.enter.bottom() <= area.bottom());
    assert!(l.cards.iter().all(|(_, c)| c.right() <= area.right()));
}

#[test]
fn every_state_draws_at_odd_sizes() {
    for (w, h) in [(640u32, 360u32), (1366, 768), (2560, 1440), (801, 599)] {
        let mut r = rig(w, h);
        let area = r.area();
        let mut s = EnvironmentScreen::new(None);
        for refusal in [None, Some(refusal(7))] {
            s.set_refusal(refusal);
            r.gfx().clear(GRAPHITE);
            let a = Rect::new(area.x, area.y, area.w.min(720.0), area.h);
            s.draw(&mut r.gfx(), a, Some(Environment::DogIsland), true);
        }
        let l = camera_ui::layout(Rect::new(area.w / 4.0, area.h - 300.0, area.w / 2.0, 300.0));
        camera_ui::draw(&mut r.gfx(), &l, &CameraWidget::locked("x"), None, true, true);
    }
}
