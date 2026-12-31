//! The Studio panel and its WORLD STATUS section on the software canvas: every phase renders, locked reasons are
//! verbatim, actual values are shown only when read back, recovery actions never act by themselves, keyboard / pad
//! / click navigation, odd canvas sizes and determinism.

use cac_core::{Availability, Environment};
use cac_ui::canvas::{Canvas, Rect};
use cac_ui::environment::{EntryRefusal, RefusalKind, UnverifiedSignal, REFUSAL_MESSAGE, UNSAFE_FALLBACK};
use cac_ui::gfx::Gfx;
use cac_ui::studio_panel::*;
use cac_ui::text::Text;
use cac_ui::theme::*;
use cac_ui::world_status::*;

struct R {
    tx: Text,
    cv: Canvas,
}

fn rig(w: u32, h: u32) -> R {
    R { tx: Text::embedded().expect("embedded font"), cv: Canvas::new(w, h) }
}

impl R {
    fn s(&self) -> f32 {
        self.cv.h as f32 / DESIGN_H
    }
    fn area(&self) -> Rect {
        Rect::new(0.0, 0.0, self.cv.w as f32 / self.s(), DESIGN_H)
    }
    fn draw(&mut self, p: &mut StudioPanel, v: &WorldStatusView) -> PanelLayout {
        let s = self.s();
        let a = self.area();
        let mut g = Gfx { cv: &mut self.cv, tx: &mut self.tx, s };
        g.clear(GRAPHITE);
        p.draw(&mut g, v, a, None)
    }
    fn hash(&self) -> u64 {
        self.cv.px.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3))
    }
    fn lit(&self, r: Rect) -> usize {
        let s = self.s();
        let (x0, y0, x1, y1) = ((r.x.max(0.0) * s) as u32, (r.y.max(0.0) * s) as u32, ((r.right() * s) as u32).min(self.cv.w), ((r.bottom() * s) as u32).min(self.cv.h));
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

fn facet(f: FacetName) -> FacetStatusView {
    FacetStatusView::new(f, FacetAvail::Unverified("No run-time evidence yet that the game accepts this change".into()))
}

fn recovery(retry: bool, discard: bool) -> RecoveryView {
    RecoveryView { message: "The saved record is kept.".into(), unresolved: vec![FacetName::Clock, FacetName::Input], can_retry: retry, can_discard: discard, retry_note: None }
}

fn full_view(phase: PhaseView) -> WorldStatusView {
    let mut clock = FacetStatusView::new(FacetName::Clock, FacetAvail::Available);
    clock.original = Some("9:41 AM".into());
    clock.studio = Some("frozen at 9:41 AM".into());
    clock.actual = Some("frozen at 9:41 AM".into());
    clock.read_back = ReadBack::Matches;
    let weather = FacetStatusView::new(FacetName::Weather, FacetAvail::Unsupported("No verified 'clear' weather id exists yet".into()));
    WorldStatusView { phase, facets: vec![clock, weather, facet(FacetName::Entities), facet(FacetName::Input)], notes: vec!["Time scale is never touched.".into()], ..WorldStatusView::with_phase(phase) }
}

// ---- wording --------------------------------------------------------------------------------------------------

#[test]
fn actual_value_needs_a_read_back_flag_and_a_value() {
    let mut f = facet(FacetName::Clock);
    f.studio = Some("12:00 PM".into());
    assert_eq!(f.verdict(), Verdict::NotVerified);
    assert_eq!(f.actual_text(), "not verified");
    // an actual string without a read-back flag is still not verified, never "12:00 PM"
    f.actual = Some("12:00 PM".into());
    assert_eq!(f.verdict(), Verdict::NotVerified);
    assert_eq!(f.actual_text(), "not verified");
    // a flag without a value is not verified either
    f.actual = None;
    f.read_back = ReadBack::Matches;
    assert_eq!(f.verdict(), Verdict::NotVerified);
    assert_eq!(f.actual_text(), "not verified");
    f.actual = Some("12:00 PM".into());
    assert_eq!(f.verdict(), Verdict::Matches);
    assert_eq!(f.actual_text(), "12:00 PM");
    f.actual = Some("3:15 PM".into());
    f.read_back = ReadBack::Differs;
    assert_eq!(f.verdict(), Verdict::Differs);
    assert_eq!(f.actual_text(), "3:15 PM");
    assert!(f.verdict_text().contains("DIFFERS"));
}

#[test]
fn missing_values_have_plain_words() {
    let f = facet(FacetName::Weather);
    assert_eq!(f.original_text(), "not recorded");
    assert_eq!(f.studio_text(), "not set");
    assert_eq!(f.actual_text(), "not verified");
}

#[test]
fn recovery_headline_lists_the_facets() {
    let r = recovery(true, true);
    assert_eq!(r.headline(), "Some world settings could not be restored: Clock, Input.");
    let none = RecoveryView { unresolved: vec![], ..r };
    assert_eq!(none.headline(), "The saved world record could not be checked.");
}

#[test]
fn phase_rules() {
    for p in PhaseView::ALL {
        assert!(!p.label().is_empty());
    }
    assert!(PhaseView::Closed.can_enter());
    for p in PhaseView::ALL {
        if p != PhaseView::Closed {
            assert!(!p.can_enter(), "{p:?}");
        }
    }
    assert!(PhaseView::Active.can_leave() && PhaseView::Yielded.can_leave() && PhaseView::Entering.can_leave());
    assert!(!PhaseView::Closed.can_leave() && !PhaseView::Leaving.can_leave() && !PhaseView::RecoveryRequired.can_leave());
}

// ---- rendering ------------------------------------------------------------------------------------------------

#[test]
fn every_phase_renders_wide_and_narrow() {
    for (w, h) in [(2560, 1440), (1280, 720), (720, 1280)] {
        for ph in PhaseView::ALL {
            let mut r = rig(w, h);
            let mut p = StudioPanel::new(None);
            let mut v = full_view(ph);
            if ph == PhaseView::RecoveryRequired {
                v.recovery = Some(recovery(true, true));
            }
            let before = {
                let mut blank = rig(w, h);
                blank.cv.clear(GRAPHITE);
                blank.hash()
            };
            let l = r.draw(&mut p, &v);
            assert_ne!(r.hash(), before, "{ph:?} {w}x{h} drew something");
            assert_eq!(l.facets.len(), 4);
            assert_eq!(l.cards.len(), Environment::ALL.len());
            assert!(r.lit(l.phase) > 50, "{ph:?} phase row has content");
        }
    }
}

#[test]
fn phases_draw_differently() {
    let mut hashes = vec![];
    for ph in PhaseView::ALL {
        let mut r = rig(1280, 720);
        let mut p = StudioPanel::new(None);
        r.draw(&mut p, &full_view(ph));
        hashes.push(r.hash());
    }
    let mut d = hashes.clone();
    d.sort();
    d.dedup();
    assert_eq!(d.len(), hashes.len(), "each phase is visibly distinct");
}

#[test]
fn locked_reasons_are_verbatim_from_core_and_current_location_is_the_only_available() {
    let p = StudioPanel::new(None);
    assert_eq!(p.selected(), Environment::CurrentLocation);
    let mut avail = 0;
    for e in Environment::ALL {
        match e.availability() {
            Availability::Available => {
                avail += 1;
                assert_eq!(e, Environment::CurrentLocation);
            }
            Availability::Locked(reason) => {
                assert!(!reason.is_empty());
                let entry = cac_ui::environment::entries().into_iter().find(|x| x.env == e).unwrap();
                assert_eq!(entry.reason(), Some(reason));
            }
        }
    }
    assert_eq!(avail, 1);
    assert_eq!(cac_ui::environment::entries()[0].env, Environment::DressingRoom);
    assert!(cac_ui::environment::entries()[0].role.label().contains("Preferred"));
}

#[test]
fn a_mismatch_is_highlighted_and_unverified_is_not_painted_as_success() {
    let mut r = rig(1280, 720);
    let mut p = StudioPanel::new(None);
    let mut v = full_view(PhaseView::Active);
    let l = r.draw(&mut p, &v);
    let clock = l.facets[0].1;
    let ok_hash = r.hash();
    let danger_px = |r: &R, rect: Rect| {
        let s = r.s();
        let mut n = 0;
        for y in (rect.y * s) as u32..((rect.bottom() * s) as u32).min(r.cv.h) {
            for x in (rect.x * s) as u32..((rect.right() * s) as u32).min(r.cv.w) {
                let i = ((y * r.cv.w + x) * 4) as usize;
                let (pr, pg, pb) = (r.cv.px[i] as i32, r.cv.px[i + 1] as i32, r.cv.px[i + 2] as i32);
                if (pr - 0xD0).abs() < 12 && (pg - 0x60).abs() < 12 && (pb - 0x5E).abs() < 12 {
                    n += 1;
                }
            }
        }
        n
    };
    let before = danger_px(&r, clock);
    v.facets[0].actual = Some("3:15 PM".into());
    v.facets[0].read_back = ReadBack::Differs;
    let mut r2 = rig(1280, 720);
    r2.draw(&mut p, &v);
    assert_ne!(r2.hash(), ok_hash);
    assert!(danger_px(&r2, clock) > before + 200, "mismatch row has danger border and text");
}

#[test]
fn refusal_banner_shows_and_specific_reason_fits() {
    let mut v = full_view(PhaseView::Closed);
    v.refusal = Some(EntryRefusal::unsafe_state("Get out of the vehicle first."));
    let mut r = rig(1280, 720);
    let mut p = StudioPanel::new(None);
    let l = r.draw(&mut p, &v);
    let b = l.banner.expect("banner");
    assert!(r.lit(b) > 500);
    assert!(l.cards[0].1.y >= b.bottom(), "cards sit below the banner");
    assert_eq!(REFUSAL_MESSAGE, "Unable to enter Wardrobe Studio: game state could not be verified.");
    // many signals do not overflow into the cards
    let signals = (0..9).map(|i| UnverifiedSignal { name: format!("signal {i}"), detail: Some("not available".into()) }).collect();
    v.refusal = Some(EntryRefusal::unverified("Mission state is not known.", signals));
    let l2 = r.draw(&mut p, &v);
    assert!(l2.cards[0].1.y >= l2.banner.unwrap().bottom());
    assert!(l2.banner.unwrap().h > b.h);
}

#[test]
fn determinism() {
    let mut v = full_view(PhaseView::RecoveryRequired);
    v.recovery = Some(recovery(true, true));
    v.refusal = Some(EntryRefusal::unverified("x", vec![]));
    let mut a = rig(1280, 720);
    let mut b = rig(1280, 720);
    a.draw(&mut StudioPanel::new(None), &v);
    b.draw(&mut StudioPanel::new(None), &v);
    assert_eq!(a.hash(), b.hash());
    let mut p = StudioPanel::new(None);
    a.draw(&mut p, &v);
    let h = a.hash();
    a.draw(&mut p, &v);
    assert_eq!(a.hash(), h, "redraw of the same state is identical");
}

#[test]
fn odd_canvas_sizes_never_panic() {
    let mut v = full_view(PhaseView::RecoveryRequired);
    v.recovery = Some(recovery(true, true));
    v.refusal = Some(EntryRefusal::unverified(&"a long reason ".repeat(20), vec![]));
    v.notes = vec!["a very long note ".repeat(30)];
    for (w, h) in [(1, 1), (2, 2), (16, 9), (97, 61), (320, 180), (3001, 77), (77, 3001), (640, 4000), (4000, 300)] {
        let mut r = rig(w, h);
        let mut p = StudioPanel::new(None);
        for confirm in [false, true] {
            if confirm {
                p.key(&v, PanelKey::Down);
            }
            r.draw(&mut p, &v);
        }
        let l = r.draw(&mut p, &v);
        assert!(l.content_h.is_finite());
        p.scroll_by(1.0e6);
        r.draw(&mut p, &v);
        assert!(p.scroll.is_finite());
    }
}

#[test]
fn layout_has_no_overlaps_and_fits_when_wide() {
    let p = StudioPanel::new(None);
    let mut v = full_view(PhaseView::RecoveryRequired);
    v.recovery = Some(recovery(true, true));
    let area = Rect::new(0.0, 0.0, 2560.0, DESIGN_H);
    let l = p.layout(None, &v, area);
    let mut rects: Vec<Rect> = l.cards.iter().map(|c| c.1).chain(l.facets.iter().map(|c| c.1)).collect();
    rects.push(l.primary);
    rects.push(l.phase);
    rects.extend(l.recovery);
    for (i, a) in rects.iter().enumerate() {
        for b in rects.iter().skip(i + 1) {
            let i = a.intersect(b);
            assert!(i.w <= 0.5 || i.h <= 0.5, "overlap {a:?} {b:?}");
        }
    }
    assert!(l.content_h <= DESIGN_H, "wide layout fits one screen: {}", l.content_h);
}

#[test]
fn narrow_layout_scrolls_and_keeps_the_focus_visible() {
    let mut v = full_view(PhaseView::RecoveryRequired);
    v.recovery = Some(recovery(true, true));
    let mut r = rig(540, 960);
    let mut p = StudioPanel::new(None);
    let l0 = r.draw(&mut p, &v);
    assert!(l0.content_h > DESIGN_H, "narrow layout is taller than the screen");
    for _ in 0..3 {
        p.key(&v, PanelKey::Down);
    }
    assert_eq!(p.focus(), Target::Discard);
    let l = r.draw(&mut p, &v);
    assert!(p.scroll > 0.0);
    let f = l.rect_of(p.focus()).unwrap();
    assert!(f.y >= l.area.y && f.bottom() <= l.area.bottom() + 0.5, "focus {f:?} inside {:?}", l.area);
}

// ---- actions --------------------------------------------------------------------------------------------------

#[test]
fn closed_panel_enters_only_after_a_deliberate_second_accept() {
    let v = full_view(PhaseView::Closed);
    let mut p = StudioPanel::new(None);
    // the card only SELECTS its environment; the entry is raised only from the primary button
    assert_eq!(p.key(&v, PanelKey::Accept), None, "Accept on the chosen card never enters");
    assert_eq!(p.primary(&v), Ok(PanelAction::Enter));
    p.key(&v, PanelKey::Down);
    let mut guard = 0;
    while p.focus() != Target::Primary {
        assert_ne!(p.key(&v, PanelKey::Down), Some(PanelAction::Enter));
        guard += 1;
        assert!(guard < 12);
    }
    assert_eq!(p.key(&v, PanelKey::Accept), Some(PanelAction::Enter), "the primary button enters");
}

#[test]
fn locked_cards_are_focusable_but_never_selectable_or_enterable() {
    let v = full_view(PhaseView::Closed);
    let mut p = StudioPanel::new(None);
    let mut seen_locked = vec![];
    for _ in 0..Environment::ALL.len() {
        let a = p.key(&v, PanelKey::Down);
        if let Target::Card(e) = p.focus() {
            if e.availability() != Availability::Available {
                seen_locked.push(e);
                assert_eq!(a, None, "{e:?}");
                assert_eq!(p.key(&v, PanelKey::Accept), None, "accept on locked {e:?}");
                assert_eq!(p.selected(), Environment::CurrentLocation);
            }
        }
    }
    assert_eq!(seen_locked.len(), 4, "all four locked cards were focused");
    // click on every locked card
    let mut r = rig(2560, 1440);
    let l = r.draw(&mut p, &v);
    for (e, rect) in &l.cards {
        if e.availability() != Availability::Available {
            let (x, y) = centre(rect);
            assert_eq!(p.click(&v, &l, x, y), None);
            assert_eq!(p.focus(), Target::Card(*e));
            assert_eq!(p.selected(), Environment::CurrentLocation);
        }
    }
}

#[test]
fn enter_is_blocked_while_recovery_is_owed_or_the_phase_is_not_closed() {
    let mut v = full_view(PhaseView::Closed);
    v.recovery = Some(recovery(true, true));
    let p = StudioPanel::new(None);
    assert!(p.primary(&v).is_err());
    for ph in [PhaseView::Leaving, PhaseView::RecoveryRequired, PhaseView::Off] {
        let v = WorldStatusView::with_phase(ph);
        assert!(p.primary(&v).is_err(), "{ph:?}");
    }
    // RecoveryRequired without a RecoveryView still blocks entry
    assert!(p.primary(&WorldStatusView::with_phase(PhaseView::RecoveryRequired)).is_err());
}

#[test]
fn leave_is_offered_while_active_yielded_or_entering() {
    for ph in [PhaseView::Active, PhaseView::Yielded, PhaseView::Entering] {
        let v = full_view(ph);
        let mut p = StudioPanel::new(None);
        let mut r = rig(2560, 1440);
        let l = r.draw(&mut p, &v);
        let (x, y) = centre(&l.primary);
        assert_eq!(p.click(&v, &l, x, y), Some(PanelAction::Leave), "{ph:?}");
    }
}

#[test]
fn recovery_buttons_only_return_actions() {
    let mut v = full_view(PhaseView::RecoveryRequired);
    v.recovery = Some(recovery(true, true));
    let mut p = StudioPanel::new(None);
    let mut r = rig(2560, 1440);
    let l = r.draw(&mut p, &v);
    let (x, y) = centre(&l.retry.unwrap());
    assert_eq!(p.click(&v, &l, x, y), Some(PanelAction::RetryRecovery));
    // the view is untouched: the panel never acted
    assert!(v.recovery.is_some());
    // retry disabled
    v.recovery = Some(recovery(false, true));
    let l = r.draw(&mut p, &v);
    let (x, y) = centre(&l.retry.unwrap());
    assert_eq!(p.click(&v, &l, x, y), None);
    // discard not offered
    v.recovery = Some(recovery(true, false));
    let l = r.draw(&mut p, &v);
    assert!(l.discard.is_none());
    assert!(!p.targets(&v).contains(&Target::Discard));
}

#[test]
fn discard_needs_a_confirm_step_by_click() {
    let mut v = full_view(PhaseView::RecoveryRequired);
    v.recovery = Some(recovery(true, true));
    let mut p = StudioPanel::new(None);
    let mut r = rig(2560, 1440);
    let l = r.draw(&mut p, &v);
    let (x, y) = centre(&l.discard.unwrap());
    assert_eq!(p.click(&v, &l, x, y), None, "first click only asks to confirm");
    assert!(p.confirming());
    let l = r.draw(&mut p, &v);
    assert!(l.retry.is_none() && l.discard.is_none(), "retry and discard are replaced by the confirm buttons");
    // keep cancels
    let (kx, ky) = centre(&l.keep.unwrap());
    assert_eq!(p.click(&v, &l, kx, ky), None);
    assert!(!p.confirming());
    // again, then confirm
    let l = r.draw(&mut p, &v);
    let (x, y) = centre(&l.discard.unwrap());
    p.click(&v, &l, x, y);
    let l = r.draw(&mut p, &v);
    let (cx, cy) = centre(&l.confirm_discard.unwrap());
    assert_eq!(p.click(&v, &l, cx, cy), None, "a click inside the first 600 ms is ignored");
    assert!(p.confirming());
    p.advance(CONFIRM_CLICK_GUARD_MS);
    assert_eq!(p.click(&v, &l, cx, cy), Some(PanelAction::DiscardRecovery));
    assert!(!p.confirming());
}

#[test]
fn discard_confirm_by_keyboard_defaults_to_keep_and_back_cancels() {
    let mut v = full_view(PhaseView::RecoveryRequired);
    v.recovery = Some(recovery(true, true));
    let mut p = StudioPanel::new(None);
    // walk to Discard
    let mut guard = 0;
    while p.focus() != Target::Discard {
        assert_eq!(p.key(&v, PanelKey::Down).filter(|a| *a == PanelAction::DiscardRecovery), None);
        guard += 1;
        assert!(guard < 20);
    }
    assert_eq!(p.key(&v, PanelKey::Accept), None);
    assert!(p.confirming());
    assert_eq!(p.focus(), Target::ConfirmKeep, "safe default");
    assert_eq!(p.key(&v, PanelKey::Accept), None, "accept on Keep cancels");
    assert!(!p.confirming());
    // again: Back cancels
    p.key(&v, PanelKey::Accept);
    assert!(p.confirming());
    p.key(&v, PanelKey::Back);
    assert!(!p.confirming());
    // again: move to Discard in the confirm and accept
    p.key(&v, PanelKey::Accept);
    assert!(p.confirming());
    p.key(&v, PanelKey::Down);
    assert_eq!(p.focus(), Target::ConfirmDiscard);
    assert_eq!(p.key(&v, PanelKey::Accept), Some(PanelAction::DiscardRecovery));
}

#[test]
fn confirm_disappears_when_recovery_goes_away() {
    let mut v = full_view(PhaseView::RecoveryRequired);
    v.recovery = Some(recovery(true, true));
    let mut p = StudioPanel::new(None);
    while p.focus() != Target::Discard {
        p.key(&v, PanelKey::Down);
    }
    p.key(&v, PanelKey::Accept);
    assert!(p.confirming());
    v.recovery = None;
    v.phase = PhaseView::Closed;
    let a = p.key(&v, PanelKey::Down);
    assert_ne!(a, Some(PanelAction::DiscardRecovery));
    assert!(!p.confirming());
    assert!(!p.targets(&v).contains(&Target::ConfirmDiscard));
}

#[test]
fn focus_order_wraps_and_includes_status_buttons() {
    let mut v = full_view(PhaseView::RecoveryRequired);
    v.recovery = Some(recovery(true, true));
    let p = StudioPanel::new(None);
    let t = p.targets(&v);
    assert_eq!(t.len(), Environment::ALL.len() + 3);
    assert_eq!(*t.last().unwrap(), Target::Discard);
    let mut p = StudioPanel::new(None);
    let start = p.focus();
    for _ in 0..t.len() {
        p.key(&v, PanelKey::Down);
    }
    assert_eq!(p.focus(), start, "a full loop returns to the start");
    while p.focus() != Target::Card(Environment::DressingRoom) {
        p.key(&v, PanelKey::Up);
    }
    p.key(&v, PanelKey::Up);
    assert_eq!(p.focus(), Target::Discard, "up from the first wraps to the last, no panic");
}

#[test]
fn selection_is_ignored_while_the_studio_is_not_closed() {
    // only Current Location is available, so nothing can change; moving must emit no SelectEnvironment
    let v = full_view(PhaseView::Active);
    let mut p = StudioPanel::new(None);
    for _ in 0..12 {
        assert!(!matches!(p.key(&v, PanelKey::Down), Some(PanelAction::SelectEnvironment(_))));
    }
    assert_eq!(p.selected(), Environment::CurrentLocation);
}

#[test]
fn clicks_outside_the_area_or_on_nothing_do_nothing() {
    let v = full_view(PhaseView::Closed);
    let mut p = StudioPanel::new(None);
    let mut r = rig(1280, 720);
    let l = r.draw(&mut p, &v);
    assert_eq!(p.click(&v, &l, -5.0, -5.0), None);
    assert_eq!(p.click(&v, &l, 1.0e6, 1.0e6), None);
    assert_eq!(p.click(&v, &l, 2.0, 2.0), None);
}

#[test]
fn focus_ring_shows_after_keys_and_hides_after_a_click() {
    let v = full_view(PhaseView::Closed);
    let mut p = StudioPanel::new(None);
    let mut r = rig(1280, 720);
    r.draw(&mut p, &v);
    let plain = r.hash();
    p.key(&v, PanelKey::Down);
    r.draw(&mut p, &v);
    assert_ne!(r.hash(), plain, "ring and focus move are visible");
    let l = r.draw(&mut p, &v);
    let (x, y) = centre(&l.cards[4].1);
    p.click(&v, &l, x, y);
    assert!(!p.focus_visible);
}

// ---- AI safety review items (H2, H4, M8, M10, L1, L2) ------------------------------------------------------------

#[test]
fn h2_failed_phase_offers_a_labelled_retry_and_shows_the_reason() {
    let mut v = full_view(PhaseView::Failed);
    v.fail_reason = Some("The game stopped answering.".into());
    let p = StudioPanel::new(None);
    assert_eq!(p.primary(&v), Ok(PanelAction::Leave), "Failed offers Close as the retry");
    assert_eq!(RETRY_RESTORE_LABEL, "Retry putting the world back");
    assert!(v.normalized().notes[0].contains("The game stopped answering."), "reason is the first note");
    let mut r = rig(1920, 1080);
    let mut p = StudioPanel::new(None);
    let l = r.draw(&mut p, &v);
    assert!(l.notes.is_some());
    let (x, y) = centre(&l.primary);
    assert_eq!(p.click(&v, &l, x, y), Some(PanelAction::Leave));
    // by keyboard too: walk to Primary and accept
    let mut p = StudioPanel::new(None);
    while p.focus() != Target::Primary {
        p.key(&v, PanelKey::Down);
    }
    assert_eq!(p.key(&v, PanelKey::Accept), Some(PanelAction::Leave));
    // Failed with no reason still works
    assert_eq!(StudioPanel::new(None).primary(&full_view(PhaseView::Failed)), Ok(PanelAction::Leave));
    // other non-active phases are unchanged
    for ph in [PhaseView::Leaving, PhaseView::Off] {
        assert!(StudioPanel::new(None).primary(&full_view(ph)).is_err(), "{ph:?}");
    }
}

#[test]
fn h2_recovery_required_without_a_view_still_has_retry() {
    let v = WorldStatusView::with_phase(PhaseView::RecoveryRequired);
    let mut p = StudioPanel::new(None);
    assert!(p.targets(&v).contains(&Target::Retry), "never stranded");
    assert!(!p.targets(&v).contains(&Target::Discard), "no discard without a described record");
    let mut r = rig(1920, 1080);
    let l = r.draw(&mut p, &v);
    let (x, y) = centre(&l.retry.expect("retry drawn"));
    assert_eq!(p.click(&v, &l, x, y), Some(PanelAction::RetryRecovery));
    assert!(p.primary(&v).is_err(), "entry stays blocked");
}

#[test]
fn l2_disabled_retry_is_not_focusable_and_silent() {
    let mut v = full_view(PhaseView::RecoveryRequired);
    v.recovery = Some(recovery(false, true));
    let mut p = StudioPanel::new(None);
    assert!(!p.targets(&v).contains(&Target::Retry));
    for _ in 0..p.targets(&v).len() * 2 {
        p.key(&v, PanelKey::Down);
        assert_ne!(p.focus(), Target::Retry);
        assert_ne!(p.key(&v, PanelKey::Accept), Some(PanelAction::RetryRecovery));
        // accept may have opened the discard confirm: close it again
        p.key(&v, PanelKey::Back);
    }
    // enabled: focusable and acts
    v.recovery = Some(recovery(true, true));
    assert!(p.targets(&v).contains(&Target::Retry));
    // neither retry nor discard: only the primary remains
    v.recovery = Some(recovery(false, false));
    let t = p.targets(&v);
    assert!(!t.contains(&Target::Retry) && !t.contains(&Target::Discard));
}

#[test]
fn l1_retry_note_gives_feedback_and_stays_out_of_the_confirm() {
    let mut v = full_view(PhaseView::RecoveryRequired);
    v.recovery = Some(recovery(true, true));
    let p = StudioPanel::new(None);
    let area = Rect::new(0.0, 0.0, 2560.0, DESIGN_H);
    let h0 = p.layout(None, &v, area).recovery.unwrap().h;
    let mut rec = recovery(true, true);
    rec.retry_note = Some("The game is not ready. Try again in a moment.".into());
    v.recovery = Some(rec);
    let h1 = p.layout(None, &v, area).recovery.unwrap().h;
    assert!(h1 > h0, "the note takes room");
    let mut a = rig(2560, 1440);
    let mut b = rig(2560, 1440);
    let mut v0 = v.clone();
    v0.recovery.as_mut().unwrap().retry_note = None;
    a.draw(&mut StudioPanel::new(None), &v0);
    b.draw(&mut StudioPanel::new(None), &v);
    assert_ne!(a.hash(), b.hash(), "the note is drawn");
}

#[test]
fn h4_refusal_kinds_have_different_wording() {
    let u = EntryRefusal::unsafe_state("Get out of the vehicle first.");
    assert_eq!(u.headline(), "Get out of the vehicle first.", "known-unsafe shows only the reason");
    assert_ne!(u.headline(), REFUSAL_MESSAGE);
    let v = EntryRefusal::unverified("Mission state is not known.", vec![UnverifiedSignal { name: "player present".into(), detail: None }]);
    assert_eq!(v.headline(), REFUSAL_MESSAGE);
    assert_eq!(EntryRefusal::default().kind, RefusalKind::Unverified, "fail-closed default");
    assert_eq!(EntryRefusal::unsafe_state("").headline(), UNSAFE_FALLBACK);
    // heights: an unsafe banner has no signal list or "No signal list was given." line
    let hu = cac_ui::environment::refusal_height(Some(&u), None, 900.0);
    let hv = cac_ui::environment::refusal_height(Some(&EntryRefusal::unverified("x", vec![])), None, 900.0);
    assert!(hu < hv, "{hu} < {hv}");
    // signals on an Unsafe refusal are ignored, not listed
    let mut u2 = u.clone();
    u2.signals = vec![UnverifiedSignal { name: "a".into(), detail: None }; 3];
    assert_eq!(cac_ui::environment::refusal_height(Some(&u2), None, 900.0), hu);
    // both draw, differently, and stay above the cards
    let mut r1 = rig(1280, 720);
    let mut r2 = rig(1280, 720);
    let mut pv = full_view(PhaseView::Closed);
    pv.refusal = Some(u);
    let l1 = r1.draw(&mut StudioPanel::new(None), &pv);
    pv.refusal = Some(v);
    let l2 = r2.draw(&mut StudioPanel::new(None), &pv);
    assert_ne!(r1.hash(), r2.hash());
    assert!(l1.banner.unwrap().h < l2.banner.unwrap().h);
    assert!(l1.cards[0].1.y >= l1.banner.unwrap().bottom());
}

#[test]
fn m8_pose_and_camera_can_be_listed_and_the_discard_warning_never_points_at_nothing() {
    assert_eq!(FacetName::ALL.len(), 6);
    assert!(FacetName::ALL.contains(&FacetName::Pose) && FacetName::ALL.contains(&FacetName::Camera));
    let mut rec = recovery(true, true);
    rec.unresolved = vec![FacetName::Pose, FacetName::Camera];
    assert_eq!(rec.headline(), "Some world settings could not be restored: Player position, Camera.");
    assert!(DISCARD_WARNING.contains("listed above"));
    assert_eq!(discard_warning(&rec), DISCARD_WARNING);
    rec.unresolved.clear();
    assert!(!discard_warning(&rec).contains("listed above"), "nothing is listed");
    assert!(discard_warning(&rec).contains("could not be checked"));
    // the empty-list confirm draws and cannot be confused with the listed one
    let mut v = full_view(PhaseView::RecoveryRequired);
    v.recovery = Some(rec);
    let mut p = StudioPanel::new(None);
    while p.focus() != Target::Discard {
        p.key(&v, PanelKey::Down);
    }
    p.key(&v, PanelKey::Accept);
    assert!(p.confirming());
    let mut r = rig(1920, 1080);
    let l = r.draw(&mut p, &v);
    assert!(l.keep.is_some() && l.confirm_discard.is_some());
}

#[test]
fn m10_wording_does_not_over_promise() {
    use cac_ui::environment::{card_status, purpose, EntryState};
    let t = purpose(Environment::CurrentLocation);
    assert!(!t.contains("noon"), "{t}");
    assert!(t.contains("Freezes the clock") && t.contains("time of day unchanged"), "{t}");
    // default (host says nothing) is shown as not verified, never "Available. Selected"
    assert_eq!(EntryState::from_host(None), EntryState::NotVerified);
    assert_eq!(EntryState::from_host(Some(false)), EntryState::WillBeRefused);
    assert_eq!(EntryState::from_host(Some(true)), EntryState::Verified);
    assert!(card_status(true, EntryState::NotVerified).contains("not verified"));
    assert!(card_status(true, EntryState::WillBeRefused).contains("Enter will be refused until game state can be verified"));
    assert_eq!(card_status(true, EntryState::Verified), "Available. Selected");
    assert_eq!(card_status(false, EntryState::WillBeRefused), "Available");
    assert_eq!(WorldStatusView::closed().entry_available, None);
    // the three states draw differently on the selected card
    let mut hs = vec![];
    for e in [None, Some(false), Some(true)] {
        let mut v = full_view(PhaseView::Closed);
        v.entry_available = e;
        let mut r = rig(1920, 1080);
        r.draw(&mut StudioPanel::new(None), &v);
        hs.push(r.hash());
    }
    hs.sort();
    hs.dedup();
    assert_eq!(hs.len(), 3);
}

#[test]
fn m10_host_availability_overrides_the_static_table() {
    let mut v = full_view(PhaseView::Closed);
    // default: core's table
    assert_eq!(v.env_lock(Environment::CurrentLocation), None);
    assert!(v.env_lock(Environment::DressingRoom).is_some());
    v.env_availability = vec![(Environment::DressingRoom, None), (Environment::CurrentLocation, Some("Not safe here".into()))];
    assert_eq!(v.env_lock(Environment::DressingRoom), None);
    assert_eq!(v.env_lock(Environment::CurrentLocation).as_deref(), Some("Not safe here"));
    let mut p = StudioPanel::new(None);
    // the selected environment was locked by the host: the panel moves to an available one
    p.key(&v, PanelKey::Down);
    assert_eq!(p.selected(), Environment::DressingRoom);
    assert_eq!(p.primary(&v), Ok(PanelAction::Enter));
    // and an overridden card is selectable by click
    v.env_availability = vec![(Environment::DogIsland, None)];
    let mut p = StudioPanel::new(None);
    let mut r = rig(2560, 1440);
    let l = r.draw(&mut p, &v);
    let rect = l.cards.iter().find(|c| c.0 == Environment::DogIsland).unwrap().1;
    let (x, y) = centre(&rect);
    assert_eq!(p.click(&v, &l, x, y), Some(PanelAction::SelectEnvironment(Environment::DogIsland)));
    assert_eq!(p.selected(), Environment::DogIsland);
    // an empty reason from the host still reads as a lock
    v.env_availability = vec![(Environment::DogIsland, Some(String::new()))];
    assert_eq!(v.env_lock(Environment::DogIsland).as_deref(), Some("Not available"));
}

// ---- BRIDGE: entry button, recovery buttons, Back ---------------------------------------------------------------------

fn closed_ready() -> WorldStatusView {
    WorldStatusView::closed()
}

#[test]
fn entry_button_is_enabled_without_a_refusal_and_never_claims_entry_when_refused() {
    let p = StudioPanel::new(None);
    assert_eq!(p.primary(&closed_ready()), Ok(PanelAction::Enter));
    // Unsafe: the gate's own reason
    let mut v = closed_ready();
    v.refusal = Some(EntryRefusal::unsafe_state("Get out of the vehicle first."));
    assert_eq!(p.primary(&v), Err("Entry blocked: Get out of the vehicle first.".to_string()));
    // Unverified: the first blocking gate, and how many more
    let sig = |n: &str| UnverifiedSignal { name: n.into(), detail: None };
    v.refusal = Some(EntryRefusal::unverified("x", vec![sig("mission")]));
    assert_eq!(p.primary(&v), Err("Entry blocked: mission not verified".to_string()));
    v.refusal = Some(EntryRefusal::unverified("x", vec![sig("mission"), sig("cutscene"), sig("phone")]));
    assert_eq!(p.primary(&v), Err("Entry blocked: mission not verified (and 2 more)".to_string()));
    v.refusal = Some(EntryRefusal::unverified("x", vec![]));
    assert_eq!(p.primary(&v), Err("Entry blocked: game state not verified".to_string()));
    // an Unsafe refusal with no reason still never reads as possible
    v.refusal = Some(EntryRefusal::unsafe_state(""));
    assert!(p.primary(&v).unwrap_err().starts_with(ENTRY_BLOCKED_PREFIX));
}

#[test]
fn a_blocked_entry_button_cannot_raise_enter_by_key_or_click() {
    let mut p = StudioPanel::new(None);
    let mut v = closed_ready();
    v.refusal = Some(EntryRefusal::unsafe_state("The police are after you: lose the wanted level first"));
    for _ in 0..8 {
        // walk the focus over every target and press Accept on each: Enter is never raised
        assert_ne!(p.key(&v, PanelKey::Accept), Some(PanelAction::Enter));
        p.key(&v, PanelKey::Down);
    }
    let mut r = rig(1920, 1080);
    let l = r.draw(&mut p, &v);
    let (x, y) = centre(&l.primary);
    assert_eq!(p.click(&v, &l, x, y), None);
    // a card on the already selected environment also cannot start an entry
    let (x, y) = centre(&l.cards.iter().find(|(e, _)| *e == p.selected()).unwrap().1);
    assert_ne!(p.click(&v, &l, x, y), Some(PanelAction::Enter));
    // the banner is also drawn; the button text differs from the enabled one
    let blocked = r.hash();
    let mut r2 = rig(1920, 1080);
    r2.draw(&mut StudioPanel::new(None), &closed_ready());
    assert_ne!(blocked, r2.hash());
}

#[test]
fn retry_and_discard_are_distinct_in_label_order_colour_and_default_focus() {
    assert_ne!(RETRY_LABEL, DISCARD_LABEL);
    assert_ne!(CONFIRM_KEEP_LABEL, CONFIRM_DISCARD_LABEL);
    assert!(!RETRY_LABEL.contains("Discard") && !DISCARD_LABEL.contains("Retry"));
    let mut v = WorldStatusView::with_phase(PhaseView::RecoveryRequired);
    v.recovery = Some(recovery(true, true));
    let mut p = StudioPanel::new(None);
    let t = p.targets(&v);
    let (ri, di) = (t.iter().position(|x| *x == Target::Retry).unwrap(), t.iter().position(|x| *x == Target::Discard).unwrap());
    assert!(ri < di, "Retry comes first in the focus order");
    assert_ne!(p.focus(), Target::Discard);
    assert_ne!(p.focus(), Target::ConfirmDiscard);
    // layout: Retry left, Discard right
    let mut r = rig(1920, 1080);
    let l = r.draw(&mut p, &v);
    assert!(l.retry.unwrap().x < l.discard.unwrap().x);
    // the two buttons are painted in different colours
    let s = r.s();
    let px = |rc: Rect| {
        let (x, y) = (((rc.x + 10.0) * s) as u32, ((rc.y + 8.0) * s) as u32);
        let i = ((y * r.cv.w + x) * 4) as usize;
        [r.cv.px[i], r.cv.px[i + 1], r.cv.px[i + 2]]
    };
    assert_ne!(px(l.retry.unwrap()), px(l.discard.unwrap()), "different colour roles");
    // the confirm step never starts on Discard: default is Keep, and Back from it keeps the record
    let mut p = StudioPanel::new(None);
    let l = {
        let mut r = rig(1920, 1080);
        r.draw(&mut p, &v)
    };
    let (x, y) = centre(&l.discard.unwrap());
    assert_eq!(p.click(&v, &l, x, y), None);
    assert!(p.confirming());
    assert_eq!(p.focus(), Target::ConfirmKeep, "default focus of the confirm step is Keep");
    assert_eq!(p.key(&v, PanelKey::Accept), None, "Accept on the default keeps the record");
    assert!(!p.confirming());
    // Back out of the confirm step queues nothing
    p.key(&v, PanelKey::Down);
    p.key(&v, PanelKey::Down);
    let mut p = StudioPanel::new(None);
    let mut r = rig(1920, 1080);
    let l = r.draw(&mut p, &v);
    let (x, y) = centre(&l.discard.unwrap());
    p.click(&v, &l, x, y);
    assert_eq!(p.key(&v, PanelKey::Back), None);
    assert!(!p.confirming());
}

#[test]
fn back_steps_inside_the_panel_and_reports_when_there_is_nowhere_left_to_go() {
    let v = closed_ready();
    let mut p = StudioPanel::new(None);
    assert!(p.at_top(), "focus starts on the chosen environment");
    p.key(&v, PanelKey::Down); // moves toward the primary button
    p.key(&v, PanelKey::Down);
    p.key(&v, PanelKey::Down);
    p.key(&v, PanelKey::Down);
    p.key(&v, PanelKey::Down);
    assert!(!p.at_top());
    assert_eq!(p.key(&v, PanelKey::Back), None, "Back never raises an action");
    assert!(p.at_top(), "one step back inside the panel");
    // during a discard confirm: Back is "keep it", not "leave"
    let mut rc = WorldStatusView::with_phase(PhaseView::RecoveryRequired);
    rc.recovery = Some(recovery(true, true));
    let mut p = StudioPanel::new(None);
    let mut r = rig(1920, 1080);
    let l = r.draw(&mut p, &rc);
    let (x, y) = centre(&l.discard.unwrap());
    p.click(&rc, &l, x, y);
    assert!(p.confirming() && !p.at_top());
    p.key(&rc, PanelKey::Back);
    assert!(!p.confirming());
}

// ---- FIX: H1 layout, M6 ------------------------------------------------------------------------------------------------

fn overlaps(a: &Rect, b: &Rect) -> bool {
    a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
}

#[test]
fn h1_the_confirm_buttons_never_occupy_the_pixels_of_the_original_discard_button() {
    for (w, note) in [(1000.0f32, false), (1000.0, true), (720.0, false), (720.0, true), (560.0, true), (1243.0, false), (2560.0, true)] {
        let mut v = full_view(PhaseView::RecoveryRequired);
        let mut rec = recovery(true, true);
        if note {
            rec.retry_note = Some("The game is not ready. Try again in a moment, then press Retry again please.".into());
        }
        v.recovery = Some(rec);
        let area = Rect::new(0.0, 0.0, w, DESIGN_H);
        let mut p = StudioPanel::new(None);
        let l0 = p.layout(None, &v, area);
        let (retry, discard) = (l0.retry.unwrap(), l0.discard.unwrap());
        // open the confirm (keyboard: walk to Discard, accept)
        while p.focus() != Target::Discard {
            p.key(&v, PanelKey::Down);
        }
        p.key(&v, PanelKey::Accept);
        assert!(p.confirming());
        let l1 = p.layout(None, &v, area);
        let (keep, yes) = (l1.keep.unwrap(), l1.confirm_discard.unwrap());
        for (name, r) in [("Keep", keep), ("Yes, discard it", yes)] {
            assert!(!overlaps(&r, &discard), "{w}: {name} {r:?} overlaps the original Discard button {discard:?}");
            assert!(!overlaps(&r, &retry), "{w}: {name} {r:?} overlaps the original Retry button {retry:?}");
        }
        assert!(!overlaps(&keep, &yes), "{w}: the two confirm buttons do not overlap each other");
        // and a click on the old Discard pixels, with the confirm open and long after, cannot discard
        p.advance(10_000);
        let (x, y) = centre(&discard);
        assert_ne!(p.click(&v, &l1, x, y), Some(PanelAction::DiscardRecovery), "{w}: the old pixels discarded");
    }
}

#[test]
fn h1_the_click_guard_counts_only_the_panels_own_dt_and_only_while_confirming() {
    let mut v = full_view(PhaseView::RecoveryRequired);
    v.recovery = Some(recovery(true, true));
    let area = Rect::new(0.0, 0.0, 1000.0, DESIGN_H);
    let mut p = StudioPanel::new(None);
    p.advance(5_000); // time spent while not confirming does not pre-pay the guard
    let l = p.layout(None, &v, area);
    let (x, y) = centre(&l.discard.unwrap());
    assert_eq!(p.click(&v, &l, x, y), None);
    assert!(p.confirming() && p.confirm_click_guarded());
    let l = p.layout(None, &v, area);
    let (cx, cy) = centre(&l.confirm_discard.unwrap());
    p.advance(CONFIRM_CLICK_GUARD_MS - 1);
    assert_eq!(p.click(&v, &l, cx, cy), None, "one millisecond short");
    assert_eq!(p.focus(), Target::ConfirmKeep, "an ignored click does not move the focus");
    p.advance(1);
    assert!(!p.confirm_click_guarded());
    assert_eq!(p.click(&v, &l, cx, cy), Some(PanelAction::DiscardRecovery));
    // re-opening the confirm starts the guard again
    let l = p.layout(None, &v, area);
    let (x, y) = centre(&l.discard.unwrap());
    p.click(&v, &l, x, y);
    assert!(p.confirm_click_guarded());
    // the keyboard is not guarded
    p.key(&v, PanelKey::Down);
    assert_eq!(p.key(&v, PanelKey::Accept), Some(PanelAction::DiscardRecovery));
}

#[test]
fn m6_the_clock_row_never_claims_the_time_of_day_was_compared() {
    let mut clock = FacetStatusView::new(FacetName::Clock, FacetAvail::Available);
    clock.original = Some("3:41:23 PM, running".into());
    clock.actual = Some("4:10:00 PM, running".into());
    clock.read_back = ReadBack::Matches;
    clock.compared_to = CompareTo::Original;
    let t = clock.verdict_text();
    assert_eq!(t, "Frozen state matches the original; time of day not compared");
    assert!(!t.contains("(put back)"), "{t}");
    // the same verdict on a facet that was fully compared keeps its plain wording
    let mut input = FacetStatusView::new(FacetName::Input, FacetAvail::Available);
    input.actual = Some("not blocked".into());
    input.read_back = ReadBack::Matches;
    input.compared_to = CompareTo::Original;
    assert_eq!(input.verdict_text(), "Read back: matches the original (put back)");
    // a differing clock and the studio comparison are unchanged
    clock.read_back = ReadBack::Differs;
    assert_eq!(clock.verdict_text(), "Read back: DIFFERS from the original (not put back)");
    clock.read_back = ReadBack::Matches;
    clock.compared_to = CompareTo::Studio;
    assert_eq!(clock.verdict_text(), "Read back: matches the studio value");
}
