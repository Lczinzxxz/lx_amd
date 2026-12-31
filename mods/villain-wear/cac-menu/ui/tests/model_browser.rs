//! The model browser on the software canvas: both protagonists first, filters, search, vehicles never selectable,
//! Apply gating for every verdict level and mechanism, the Actual state never filled from the other two, key and pad
//! navigation over every control, layout containment at several sizes, the action queue, and no world access.

use cac_core::models::{Level, Mechanism, ModelCatalog, Protagonist, Verdict, JASON_KEY, LUCIA_KEY, VICKI_KEY};
use cac_ui::canvas::{Canvas, Rect};
use cac_ui::gfx::Gfx;
use cac_ui::model_browser::*;
use cac_ui::text::{Text, Weight};
use cac_ui::theme::*;

const CATALOG: &str = "# c\n\
    0x63073d1ee4a0783a\tcs_vicki\tVicki\tped\tnpc\tkerosene,menyoo\n\
    0x6b13b6b43f959856\tplayer_story000_00\tLucia\tplayer\tplayer\tkerosene,menyoo\n\
    0xfbf1dae41545b75d\tplayer_story000_01\tJason\tplayer\tplayer\tmenyoo\n\
    0x9546_0bfdb3907738\tcs_mandy\tMandy\tped\tnpc\tkerosene\n\
    0xb829b6f94cbeb681\t\tActivity NPC (M) #B829\tped\tnpc\tmenyoo\n\
    0x0000000000000042\t\t\tped\tnpc\tmenyoo\n\
    0x0000000000000043\ta_m_y_beach_00\tBeach Guy\tped\tnpc\tmenyoo\n\
    0x0000000000000044\tcrm_dog_01\tDog\tanimal\tAnimals/Mammals/Land\tmenyoo\n\
    0x0000000000000045\tcs_zed\tZed\tped\tnpc\tmenyoo\n\
    0x00408eadca42bef4\t\tHulls Seacab\tvehicle\tvehicle\tmenyoo\n";
const ANIMAL: u64 = 0x44;
const VEHICLE: u64 = 0x00408eadca42bef4;
const ZED: u64 = 0x45;

fn small() -> ModelBrowser {
    let mut b = ModelBrowser::new(&ModelCatalog::from_tsv(&CATALOG.replace("0x9546_0bfdb3907738", "0x95460bfdb3907738")).unwrap());
    b.set_view(view(Protagonist::Lucia));
    b
}

fn big(n: usize) -> ModelBrowser {
    let mut t = String::from(CATALOG.replace("0x9546_0bfdb3907738", "0x95460bfdb3907738").as_str());
    for i in 0..n {
        t.push_str(&format!("0x{:016x}\ta_m_y_filler{i:04}_00\tFiller person number {i}\tped\tnpc\tmenyoo\n", 0x1000 + i));
    }
    let mut b = ModelBrowser::new(&ModelCatalog::from_tsv(&t).unwrap());
    b.set_view(view(Protagonist::Lucia));
    b
}

fn view(p: Protagonist) -> ModelBrowserView {
    ModelBrowserView { protagonist: p, state: AppearanceStateView::default() }
}

fn names(b: &ModelBrowser) -> Vec<String> {
    b.visible().iter().map(|e| e.name.clone()).collect()
}

fn goto(b: &mut ModelBrowser, t: Target) {
    for _ in 0..40 {
        b.key(BrowserKey::Prev);
    }
    for _ in 0..40 {
        if b.focus() == t {
            return;
        }
        b.key(BrowserKey::Next);
    }
    panic!("cannot reach {t:?}");
}

fn select(b: &mut ModelBrowser, key: u64) {
    b.set_query("");
    let i = b.visible().iter().position(|e| e.key == key).expect("visible");
    for _ in 0..40 {
        b.key(BrowserKey::Prev);
    }
    goto(b, Target::Row);
    while b.cursor() < i {
        b.key(BrowserKey::Down);
    }
    while b.cursor() > i {
        b.key(BrowserKey::Up);
    }
    b.key(BrowserKey::Accept);
}

struct R {
    tx: Text,
    cv: Canvas,
}

fn rig(w: u32, h: u32) -> R {
    R { tx: Text::embedded().expect("embedded font"), cv: Canvas::new(w, h) }
}

impl R {
    /// Draws over a design area of `aw` x `ah` units fitted to this canvas.
    fn draw(&mut self, b: &mut ModelBrowser, aw: f32, ah: f32) -> BrowserLayout {
        let s = (self.cv.w as f32 / aw).min(self.cv.h as f32 / ah);
        let mut g = Gfx { cv: &mut self.cv, tx: &mut self.tx, s };
        g.clear(GRAPHITE);
        b.draw(&mut g, Rect::new(0.0, 0.0, aw, ah), None)
    }
    fn hash(&self) -> u64 {
        self.cv.px.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3))
    }
}

fn centre(r: &Rect) -> (f32, f32) {
    (r.x + r.w / 2.0, r.y + r.h / 2.0)
}

// ---- listing, filters, search -------------------------------------------------------------------------------------

#[test]
fn both_protagonists_come_first_even_without_a_catalog_row() {
    let b = small();
    let e = b.entries();
    assert_eq!((e[0].key, e[0].name.as_str()), (LUCIA_KEY, "Lucia"));
    assert_eq!((e[1].key, e[1].name.as_str()), (JASON_KEY, "Jason"));
    assert_eq!(b.visible()[0].key, LUCIA_KEY);
    assert_eq!(b.visible()[1].key, JASON_KEY);
    let empty = ModelBrowser::new(&ModelCatalog::new());
    assert_eq!(empty.entries().len(), 2);
    assert_eq!((empty.entries()[0].key, empty.entries()[1].key), (LUCIA_KEY, JASON_KEY));
    assert_eq!(empty.entries()[0].name, "Lucia");
}

#[test]
fn default_list_hides_unnamed_and_vehicles() {
    let b = small();
    let n = names(&b);
    assert!(!n.iter().any(|x| x.contains("Seacab")));
    assert!(!b.visible().iter().any(|e| !e.named));
    assert_eq!(b.vehicle_count(), 1);
    assert!(n.contains(&"Vicki".to_string()) && n.contains(&"Dog".to_string()));
}

#[test]
fn kind_filters() {
    let mut b = small();
    b.set_kind_filter(KindFilter::Story);
    let n = names(&b);
    assert!(n.contains(&"Lucia".to_string()) && n.contains(&"Vicki".to_string()) && n.contains(&"Zed".to_string()));
    assert!(!n.contains(&"Dog".to_string()) && !n.contains(&"Beach Guy".to_string()));
    b.set_kind_filter(KindFilter::Ambient);
    assert_eq!(names(&b), vec!["Beach Guy".to_string()]);
    b.set_kind_filter(KindFilter::Animal);
    assert_eq!(names(&b), vec!["Dog".to_string()]);
    b.set_kind_filter(KindFilter::Other);
    assert_eq!(names(&b), vec!["Activity NPC (M) #B829".to_string()], "no name pattern to read, unnamed key rows hidden");
    b.set_show_unnamed(true);
    assert_eq!(b.visible_len(), 2);
}

#[test]
fn level_filters_use_the_current_protagonist_and_mechanism() {
    let mut b = small();
    b.set_level_filter(LevelFilter::Only(Level::Works));
    assert_eq!(names(&b), vec!["Vicki".to_string()]);
    b.set_level_filter(LevelFilter::Only(Level::Likely));
    assert_eq!(b.visible_len(), 0, "unmeasured data never gives Likely");
    b.set_level_filter(LevelFilter::Only(Level::Blocked));
    assert_eq!(names(&b), vec!["Dog".to_string()], "animals are blocked for appearance replacement");
    b.set_level_filter(LevelFilter::Only(Level::Experimental));
    assert!(!names(&b).contains(&"Vicki".to_string()) && names(&b).contains(&"Lucia".to_string()));
    // another protagonist: nothing is proven
    b.set_level_filter(LevelFilter::Only(Level::Works));
    b.set_view(view(Protagonist::Jason));
    assert_eq!(b.visible_len(), 0);
    // entity swap: never Works, an animal is no longer blocked
    b.set_view(view(Protagonist::Lucia));
    assert_eq!(b.visible_len(), 1);
    b.key(BrowserKey::Back); // focus is Search: Back with an empty query closes
    b.set_level_filter(LevelFilter::Only(Level::Blocked));
    b.set_show_vehicles(true);
    assert_eq!(b.visible_len(), 2, "animal and vehicle");
}

#[test]
fn text_search_matches_every_word_in_name_model_or_category() {
    let mut b = small();
    b.set_query("vicki");
    assert_eq!(names(&b), vec!["Vicki".to_string()]);
    b.set_query("STORY000");
    assert_eq!(names(&b), vec!["Lucia".to_string(), "Jason".to_string()], "model names are searched too");
    b.set_query("mammals dog");
    assert_eq!(names(&b), vec!["Dog".to_string()]);
    b.set_query("vicki dog");
    assert_eq!(b.visible_len(), 0);
    b.set_query("");
    assert!(b.visible_len() > 5);
    // typed text goes only to the search field
    b.key(BrowserKey::Next);
    b.type_text("x");
    assert_eq!(b.query(), "");
    let mut b = small();
    b.type_text("vi\u{0}cki\n");
    assert_eq!(b.query(), "vicki");
    b.backspace();
    assert_eq!(b.query(), "vick");
    b.type_text(&"z".repeat(500));
    assert!(b.query().chars().count() <= 48);
}

#[test]
fn search_agrees_with_the_catalog_helper_for_catalogued_models() {
    let cat = ModelCatalog::from_tsv(&CATALOG.replace("0x9546_0bfdb3907738", "0x95460bfdb3907738")).unwrap();
    let mut b = small();
    for q in ["a", "cs", "npc", "animals", "beach", "zed", "m"] {
        b.set_query(q);
        let mut mine: Vec<u64> = b.visible().iter().map(|e| e.key).filter(|k| *k != LUCIA_KEY && *k != JASON_KEY).collect();
        mine.sort();
        let mut theirs: Vec<u64> = cat.search(None, None, false, q).iter().map(|m| m.key).filter(|k| *k != LUCIA_KEY && *k != JASON_KEY).collect();
        theirs.sort();
        assert_eq!(mine, theirs, "query {q:?}");
    }
}

// ---- vehicles, selection and verdicts -------------------------------------------------------------------------------

#[test]
fn vehicles_are_listed_blocked_and_never_selectable() {
    let mut b = small();
    b.set_show_vehicles(true);
    let last = b.visible().last().map(|e| e.key).unwrap();
    assert_eq!(last, VEHICLE);
    let v = b.verdict_of(b.entry(VEHICLE).unwrap());
    assert_eq!(v.level, Level::Blocked);
    // direct: cursor on the vehicle, accept, click
    let mut c = small();
    c.set_show_vehicles(true);
    let mut r = rig(1280, 720);
    let l = r.draw(&mut c, 2560.0, 1440.0);
    let i = c.visible().len() - 1;
    let (_, row) = l.rows.iter().find(|(k, _)| *k == i).copied().expect("vehicle row visible");
    let (x, y) = centre(&row);
    c.click(&l, x, y);
    assert_eq!(c.selected(), None);
    c.key(BrowserKey::Accept);
    assert_eq!(c.selected(), None);
    assert!(c.drain_actions().is_empty());
    assert!(c.apply_state().is_err());
    c.set_kind_filter(KindFilter::Story);
    assert!(!c.visible().iter().any(|e| e.key == VEHICLE));
}

#[test]
fn works_only_for_lucia_and_vicki() {
    let mut b = small();
    for p in [Protagonist::Lucia, Protagonist::Jason, Protagonist::Unknown] {
        b.set_view(view(p));
        for m in [Mechanism::AppearanceReplacement, Mechanism::EntitySwap] {
            b.set_kind_filter(KindFilter::All);
            let _ = m;
            for e in b.entries() {
                let v = b.verdict_of(e);
                if v.level == Level::Works {
                    assert!(p == Protagonist::Lucia && e.key == VICKI_KEY && b.mechanism() == Mechanism::AppearanceReplacement);
                }
                assert_ne!(v.level, Level::Likely);
                assert!(!v.reason.is_empty());
            }
        }
    }
}

#[test]
fn apply_gate_for_every_level() {
    let v = |level| Verdict { level, reason: "r" };
    assert_eq!(gate_reason(v(Level::Works), false), Ok(()));
    assert_eq!(gate_reason(v(Level::Likely), false), Ok(()));
    assert!(gate_reason(v(Level::Experimental), false).unwrap_err().contains("Allow experimental"));
    assert_eq!(gate_reason(v(Level::Experimental), true), Ok(()));
    assert_eq!(gate_reason(v(Level::Blocked), false), Err("r"));
    assert_eq!(gate_reason(v(Level::Blocked), true), Err("r"), "Blocked never applies, toggle or not");
}

#[test]
fn apply_through_the_widget_per_level_and_mechanism() {
    let apply = |b: &mut ModelBrowser| {
        b.drain_actions();
        goto(b, Target::Apply);
        b.key(BrowserKey::Accept);
        b.drain_actions()
    };
    // Works: Lucia x Vicki, appearance replacement, no toggle
    let mut b = small();
    select(&mut b, VICKI_KEY);
    assert_eq!(b.selected_verdict().unwrap().level, Level::Works);
    assert_eq!(b.apply_state(), Ok((VICKI_KEY, Mechanism::AppearanceReplacement)));
    let a = apply(&mut b);
    assert_eq!(a, vec![BrowserAction::Apply { key: VICKI_KEY, mechanism: Mechanism::AppearanceReplacement, protagonist: Protagonist::Lucia }]);
    // Become this model (entity swap) on a character model: Likely, no toggle needed
    let mut b = small();
    select(&mut b, VICKI_KEY);
    goto(&mut b, Target::Mechanism(Mechanism::EntitySwap));
    b.key(BrowserKey::Accept);
    assert_eq!(b.mechanism(), Mechanism::EntitySwap);
    assert_eq!(b.selected_verdict().unwrap().level, Level::Likely);
    assert_eq!(b.apply_state(), Ok((VICKI_KEY, Mechanism::EntitySwap)));
    assert_eq!(apply(&mut b).len(), 1, "Likely: Apply allowed without the toggle");
    // Unmeasured Experimental under A: another model, same gating
    let mut b = small();
    select(&mut b, ZED);
    assert_eq!(b.selected_verdict().unwrap().level, Level::Experimental);
    assert_eq!(apply(&mut b).len(), 1, "Experimental applies: the browser starts with experimental on and has no toggle");
    // Blocked: an animal under A never applies, experimental on or not
    let mut b = small();
    select(&mut b, ANIMAL);
    assert_eq!(b.selected_verdict().unwrap().level, Level::Blocked);
    assert!(b.experimental());
    assert!(b.apply_state().is_err());
    assert!(apply(&mut b).is_empty());
    // Jason's model on Lucia is a cross-protagonist swap: Experimental, never Works
    let mut b = small();
    select(&mut b, JASON_KEY);
    assert_eq!(b.selected_verdict().unwrap().level, Level::Experimental);
    // her own model is not applied: Switch back is the way
    let mut b = small();
    select(&mut b, LUCIA_KEY);
    assert!(b.apply_state().unwrap_err().contains("Switch back"));
    // nothing selected
    assert!(small().apply_state().is_err());
    // an unidentified protagonist is Experimental even for Vicki
    let mut b = small();
    b.set_view(view(Protagonist::Unknown));
    select(&mut b, VICKI_KEY);
    assert_eq!(b.selected_verdict().unwrap().level, Level::Experimental);
    assert!(b.apply_state().is_ok(), "Experimental applies now: no toggle");
}

#[test]
fn entity_swap_never_shows_works() {
    let mut b = small();
    b.set_view(view(Protagonist::Lucia));
    b.key(BrowserKey::Next);
    goto(&mut b, Target::Mechanism(Mechanism::EntitySwap));
    b.key(BrowserKey::Accept);
    for e in b.entries() {
        assert!(b.verdict_of(e).level >= Level::Likely, "{}", e.name);
    }
    assert_eq!(mechanism_label(Mechanism::EntitySwap), "Become this model");
}

// ---- appearance state ---------------------------------------------------------------------------------------------

#[test]
fn actual_is_never_filled_from_displayed_or_committed() {
    let mut b = small();
    let line = |p| AppearanceLine { model: Some(VICKI_KEY), pieces: p };
    let mut v = view(Protagonist::Lucia);
    v.state = AppearanceStateView { committed: Some(line(3)), displayed: Some(line(4)), actual: None };
    b.set_view(v);
    let t = b.state_texts();
    assert_eq!(t[0], "Vicki, 3 pieces");
    assert_eq!(t[1], "Vicki, 4 pieces");
    assert_eq!(t[2], NOT_READ_BACK);
    v.state.actual = Some(line(1));
    b.set_view(v);
    assert_eq!(b.state_texts()[2], "Vicki, 1 piece");
    assert_ne!(b.state_texts()[2], b.state_texts()[1]);
    // nothing at all
    v.state = AppearanceStateView::default();
    b.set_view(v);
    assert_eq!(b.state_texts(), [NOTHING_SAVED.to_string(), NO_PREVIEW.to_string(), NOT_READ_BACK.to_string()]);
    // the own model reads as the original
    v.state.displayed = Some(AppearanceLine { model: None, pieces: 0 });
    b.set_view(v);
    assert_eq!(b.state_texts()[1], "Original (Lucia), 0 pieces");
    assert_eq!(b.state_texts()[2], NOT_READ_BACK);
    // the three states look different when they differ
    let mut r = rig(1280, 720);
    v.state = AppearanceStateView { committed: Some(line(3)), displayed: Some(line(4)), actual: None };
    b.set_view(v);
    r.draw(&mut b, 2560.0, 1440.0);
    let h1 = r.hash();
    v.state.actual = Some(line(4));
    b.set_view(v);
    r.draw(&mut b, 2560.0, 1440.0);
    assert_ne!(h1, r.hash());
}

// ---- switch back ----------------------------------------------------------------------------------------------------

#[test]
fn switch_back_is_always_visible_and_acts_only_for_a_known_protagonist() {
    for (p, label) in [(Protagonist::Lucia, "Lucia"), (Protagonist::Jason, "Jason"), (Protagonist::Unknown, "original")] {
        let mut b = small();
        b.set_view(view(p));
        for (aw, ah) in [(2560.0, 1440.0), (3360.0, 1440.0), (810.0, 1440.0), (420.0, 500.0), (1000.0, 720.0)] {
            let l = b.layout(None, Rect::new(0.0, 0.0, aw, ah));
            assert!(l.switch_back.y >= 0.0 && l.switch_back.bottom() <= ah, "visible at {aw}x{ah}: {:?}", l.switch_back);
        }
        let mut r = rig(1280, 720);
        let l = r.draw(&mut b, 2560.0, 1440.0);
        let (x, y) = centre(&l.switch_back);
        b.click(&l, x, y);
        let a = b.drain_actions();
        if p == Protagonist::Unknown {
            assert!(a.is_empty());
        } else {
            assert_eq!(a, vec![BrowserAction::SwitchBack]);
        }
        let _ = label;
    }
}

// ---- navigation -------------------------------------------------------------------------------------------------

#[test]
fn down_reaches_every_control_and_up_comes_back() {
    let mut b = small();
    let all = b.targets();
    let mut seen = vec![b.focus()];
    for _ in 0..200 {
        b.key(BrowserKey::Down);
        if seen.last() != Some(&b.focus()) {
            seen.push(b.focus());
        }
    }
    assert_eq!(seen, all, "Down walks every control in order, the list once");
    assert_eq!(b.focus(), Target::Apply);
    let mut back = vec![b.focus()];
    for _ in 0..200 {
        b.key(BrowserKey::Up);
        if back.last() != Some(&b.focus()) {
            back.push(b.focus());
        }
    }
    back.reverse();
    assert_eq!(back, all);
    // pad shoulders and left/right skip through the list in one step
    let mut b = big(300);
    let mut n = 0;
    while b.focus() != Target::Apply {
        b.key(BrowserKey::Next);
        n += 1;
        assert!(n < 100);
    }
    assert_eq!(n, b.targets().len() - 1);
    for _ in 0..n {
        b.key(BrowserKey::Prev);
    }
    assert_eq!(b.focus(), Target::Search);
    assert!(b.focus_visible);
}

#[test]
fn every_control_can_be_activated_from_the_keyboard() {
    let mut b = small();
    let mut acted = 0;
    for t in b.targets() {
        goto(&mut b, t);
        let before = (b.kind_filter(), b.level_filter(), b.shows_unnamed(), b.shows_vehicles(), b.mechanism(), b.experimental(), b.selected(), b.pending_actions());
        b.key(BrowserKey::Accept);
        let after = (b.kind_filter(), b.level_filter(), b.shows_unnamed(), b.shows_vehicles(), b.mechanism(), b.experimental(), b.selected(), b.pending_actions());
        match t {
            Target::Search | Target::Apply => {}
            Target::Mechanism(Mechanism::AppearanceReplacement) => {}
            Target::Kind(KindFilter::All) | Target::Level(LevelFilter::All) => {}
            _ => assert_ne!(before, after, "{t:?} did nothing"),
        }
        if before != after {
            acted += 1;
        }
        // put the filters back so the list stays navigable
        b.set_kind_filter(KindFilter::All);
        b.set_level_filter(LevelFilter::All);
    }
    assert!(acted >= 10);
}

#[test]
fn back_clears_search_then_closes_and_page_keys_move_the_cursor() {
    let mut b = big(50);
    b.type_text("filler");
    b.key(BrowserKey::Back);
    assert_eq!(b.query(), "");
    assert!(b.drain_actions().is_empty());
    b.key(BrowserKey::Back);
    assert_eq!(b.drain_actions(), vec![BrowserAction::Close]);
    b.key(BrowserKey::Accept); // search -> list
    assert_eq!(b.focus(), Target::Row);
    let start = b.cursor();
    b.key(BrowserKey::PageDown);
    assert_eq!(b.cursor(), start + 6);
    for _ in 0..4 {
        b.key(BrowserKey::PageUp);
    }
    assert_eq!(b.cursor(), 0);
    b.key(BrowserKey::Up);
    assert_eq!(b.focus(), Target::ShowVehicles, "Up from the first row leaves the list");
    // an empty list has no list stop
    b.set_query("zzzzzz");
    assert!(!b.targets().contains(&Target::Row));
}

#[test]
fn pointer_selects_and_toggles() {
    let mut b = small();
    let mut r = rig(1280, 720);
    let l = r.draw(&mut b, 2560.0, 1440.0);
    // a mechanism, the toggle, a filter chip, a row
    let (_, m) = l.mechs[1];
    let (x, y) = centre(&m);
    b.click(&l, x, y);
    assert_eq!(b.mechanism(), Mechanism::EntitySwap);
    assert!(b.experimental(), "always on, no toggle target");
    let (_, c) = l.kinds[3];
    let (x, y) = centre(&c);
    b.click(&l, x, y);
    assert_eq!(b.kind_filter(), KindFilter::Animal);
    assert_eq!(b.drain_actions(), vec![BrowserAction::SetMechanism(Mechanism::EntitySwap)]);
    assert!(!b.focus_visible, "a click hides the focus ring");
    b.set_kind_filter(KindFilter::All);
    let l = r.draw(&mut b, 2560.0, 1440.0);
    let (_, row) = l.rows[2];
    let (x, y) = centre(&row);
    b.click(&l, x, y);
    assert_eq!(b.selected(), Some(b.visible()[2].key));
    assert_eq!(b.drain_actions(), vec![BrowserAction::Select(b.visible()[2].key)]);
    // outside the area: nothing
    b.click(&l, -5.0, -5.0);
    assert!(b.drain_actions().is_empty());
}

#[test]
fn wheel_scrolls_the_list_and_the_cursor_stays_on_screen() {
    let mut b = big(400);
    let mut r = rig(1280, 720);
    let l = r.draw(&mut b, 2560.0, 1440.0);
    assert!(l.max_list_scroll > 0.0);
    let (x, y) = centre(&l.list);
    b.scroll_by(&l, x, y, 500.0);
    assert_eq!(b.list_scroll, 500.0);
    b.scroll_by(&l, x, y, 1.0e9);
    assert_eq!(b.list_scroll, l.max_list_scroll);
    b.scroll_by(&l, x, y, -1.0e9);
    assert_eq!(b.list_scroll, 0.0);
    // moving down the list scrolls it
    b.key(BrowserKey::Accept);
    for _ in 0..30 {
        b.key(BrowserKey::Down);
        let l = r.draw(&mut b, 2560.0, 1440.0);
        let row = l.rect_of(Target::Row, b.cursor()).expect("cursor row is laid out");
        assert!(row.y >= l.list.y - 0.5 && row.bottom() <= l.list.bottom() + 0.5, "cursor row {row:?} in {:?}", l.list);
    }
    assert!(b.list_scroll > 0.0);
}

// ---- layout -------------------------------------------------------------------------------------------------------

fn overlaps(rects: &[Rect]) {
    for (i, a) in rects.iter().enumerate() {
        for b2 in rects.iter().skip(i + 1) {
            let o = a.intersect(b2);
            assert!(o.w <= 0.5 || o.h <= 0.5, "overlap {a:?} {b2:?}");
        }
    }
}

#[test]
fn layout_is_contained_and_overlap_free_at_many_sizes() {
    // 16:9, 21:9, narrow, small windows, the wide minimum
    let sizes = [(2560.0, 1440.0), (3360.0, 1440.0), (1920.0, 1080.0), (1000.0, 720.0), (810.0, 1440.0), (640.0, 360.0), (480.0, 800.0), (320.0, 480.0), (1200.0, 900.0)];
    let mut tx = Text::embedded().unwrap();
    for (aw, ah) in sizes {
        for exp in [false, true] {
            let mut b = big(40);
            b.set_show_vehicles(true);
            if exp {
                b.set_query("cs");
            }
            let mut cv = Canvas::new(aw as u32, ah as u32);
            let mut g = Gfx { cv: &mut cv, tx: &mut tx, s: 1.0 };
            let area = Rect::new(0.0, 0.0, aw, ah);
            let l = b.draw(&mut g, area, None);
            let max = b.max_page_scroll(Some(&g), area);
            let ctrls = l.controls();
            overlaps(&ctrls);
            // horizontally always inside the area
            for r in ctrls.iter().chain(l.state_rows.iter()).chain([&l.title, &l.mech_label, &l.apply_note, &l.state_header, &l.state_note]) {
                assert!(r.x >= -0.5 && r.right() <= aw + 0.5, "{aw}x{ah}: {r:?} horizontally outside");
            }
            if l.wide {
                for r in [&l.search, &l.list, &l.strip, &l.show_unnamed, &l.show_vehicles] {
                    assert!(r.y >= 0.0 && r.bottom() <= ah + 0.5, "{aw}x{ah}: {r:?}");
                }
                for r in l.kinds.iter().map(|c| &c.1).chain(l.levels.iter().map(|c| &c.1)) {
                    assert!(r.y >= 0.0 && r.bottom() <= ah + 0.5, "{aw}x{ah} chip {r:?}");
                }
            }
            if max == 0.0 {
                for r in ctrls.iter().chain(l.state_rows.iter()).chain([&l.state_note, &l.apply_note]) {
                    assert!(r.y >= -0.5 && r.bottom() <= ah + 0.5, "{aw}x{ah}: fits without scroll: {r:?}");
                }
            } else {
                // scrolled to the end: the last block is on screen and the page height is honest
                b.page_scroll = max;
                let l2 = b.draw(&mut g, area, None);
                assert!(l2.state_note.bottom() <= ah + 0.5 && l2.state_note.bottom() >= ah - 40.0, "{aw}x{ah}: end {:?}", l2.state_note);
            }
            // chip text fits its chip (unless the chip itself was squeezed to the width)
            for (k, r) in &l.kinds {
                assert!(g.text_w(k.label(), 18.0, Weight::Semibold) <= r.w, "{aw}x{ah}: {} in {r:?}", k.label());
            }
            for (k, r) in &l.levels {
                assert!(g.text_w(k.label(), 18.0, Weight::Semibold) <= r.w, "{aw}x{ah}: {} in {r:?}", k.label());
            }
            for (m, r) in &l.mechs {
                assert!(g.text_w(mechanism_label(*m), 20.0, Weight::Semibold) <= r.w, "{aw}x{ah}: {m:?}");
            }
        }
    }
}

#[test]
fn rows_have_room_for_name_and_chip() {
    let mut b = big(30);
    let mut tx = Text::embedded().unwrap();
    let mut cv = Canvas::new(810, 1440);
    let mut g = Gfx { cv: &mut cv, tx: &mut tx, s: 1.0 };
    let l = b.draw(&mut g, Rect::new(0.0, 0.0, 810.0, 1440.0), None);
    assert!(!l.rows.is_empty());
    for (_, r) in &l.rows {
        assert!(r.w > 126.0 + 100.0, "row {r:?}");
        assert!(r.x >= l.list.x && r.right() <= l.list.right());
    }
}

#[test]
fn drawing_is_deterministic_and_never_panics_on_odd_canvases() {
    let mut r1 = rig(1280, 720);
    let mut r2 = rig(1280, 720);
    let (mut a, mut b) = (big(60), big(60));
    r1.draw(&mut a, 2560.0, 1440.0);
    r2.draw(&mut b, 2560.0, 1440.0);
    assert_eq!(r1.hash(), r2.hash());
    for (w, h) in [(1, 1), (7, 3), (3, 7), (160, 90), (333, 777), (4000, 300)] {
        let mut r = rig(w, h);
        let mut b = big(20);
        for _ in 0..3 {
            b.key(BrowserKey::Down);
        }
        r.draw(&mut b, w as f32 * 2.0, h as f32 * 2.0);
        r.draw(&mut b, 2560.0, 1440.0);
        assert!(b.page_scroll.is_finite() && b.list_scroll.is_finite());
    }
}

#[test]
fn verdict_chips_and_reasons_render_differently() {
    let mut r = rig(1280, 720);
    let mut b = small();
    r.draw(&mut b, 2560.0, 1440.0);
    let h0 = r.hash();
    select(&mut b, VICKI_KEY);
    r.draw(&mut b, 2560.0, 1440.0);
    let h1 = r.hash();
    select(&mut b, ANIMAL);
    r.draw(&mut b, 2560.0, 1440.0);
    let h2 = r.hash();
    assert!(h0 != h1 && h1 != h2 && h0 != h2);
}

// ---- queue and world ---------------------------------------------------------------------------------------------

#[test]
fn queue_drains_in_order_and_dedups_repeated_apply() {
    let mut b = small();
    select(&mut b, VICKI_KEY);
    goto(&mut b, Target::Apply);
    b.key(BrowserKey::Accept);
    b.key(BrowserKey::Accept);
    b.key(BrowserKey::Accept);
    let a = b.drain_actions();
    assert_eq!(a.len(), 2, "Select once, Apply once, repeats dropped: {a:?}");
    assert!(matches!(a[0], BrowserAction::Select(VICKI_KEY)) && matches!(a[1], BrowserAction::Apply { .. }));
    assert_eq!(b.pending_actions(), 0);
    assert!(b.drain_actions().is_empty());
    // the queue is bounded
    let mut b = small();
    b.key(BrowserKey::Right);
    goto(&mut b, Target::ShowVehicles);
    for _ in 0..500 {
        b.key(BrowserKey::Accept);
    }
    assert!(b.pending_actions() <= 64);
}

#[test]
fn the_widget_has_no_world_handle() {
    // Behavioural: the constructor takes only a catalog and nothing it does returns or needs a world. Structural:
    // the source names no world, game or live-memory type outside comments.
    let src = include_str!("../src/model_browser.rs");
    let code: String = src.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
    for banned in ["StudioWorld", "LiveGame", "dyn Game", "WorldInput", "FileRecordStore", "std::fs", "unsafe", "Engine", "&mut World", "dyn World"] {
        assert!(!code.contains(banned), "model_browser.rs must not use {banned}");
    }
}

#[test]
fn real_catalog_smoke() {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("catalog-models.tsv");
    let Ok(text) = std::fs::read_to_string(p) else { return };
    let cat = ModelCatalog::from_tsv(&text).unwrap();
    let mut b = ModelBrowser::new(&cat);
    b.set_view(view(Protagonist::Lucia));
    assert_eq!(b.entries()[0].key, LUCIA_KEY);
    assert_eq!(b.entries()[1].key, JASON_KEY);
    assert_eq!(b.entries().len(), cat.len());
    let mut works = 0;
    for e in b.entries() {
        let v = b.verdict_of(e);
        assert_ne!(v.level, Level::Likely);
        if v.level == Level::Works {
            works += 1;
            assert_eq!(e.key, VICKI_KEY);
        }
        assert_eq!(e.selectable(), e.class() != cac_core::model_facts::ModelClass::Vehicle);
    }
    assert_eq!(works, 1);
    b.set_show_vehicles(true);
    b.set_show_unnamed(true);
    assert_eq!(b.visible_len(), cat.len());
    let mut r = rig(640, 360);
    for _ in 0..10 {
        b.key(BrowserKey::PageDown);
    }
    b.key(BrowserKey::Accept);
    r.draw(&mut b, 2560.0, 1440.0);
    r.draw(&mut b, 810.0, 1440.0);
}

// ---- FIX: L1, L2, L3, M7 ----------------------------------------------------------------------------------------------

#[test]
fn l1_a_non_finite_wheel_delta_is_ignored_and_never_empties_the_list() {
    let mut b = big(200);
    let mut r = rig(1920, 1080);
    let l = r.draw(&mut b, 1300.0, 900.0);
    let (x, y) = centre(&l.list);
    b.scroll_by(&l, x, y, 300.0);
    let before = b.list_scroll;
    assert!(before > 0.0);
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        b.scroll_by(&l, x, y, bad);
        assert_eq!(b.list_scroll, before, "{bad} must be ignored");
        assert!(!b.list_scroll.is_nan());
        let l2 = r.draw(&mut b, 1300.0, 900.0);
        assert!(!l2.rows.is_empty(), "rows stay visible after a {bad} wheel");
    }
    // the page scroll (outside the list) too
    let page = b.page_scroll;
    b.scroll_by(&l, l.list.x - 5.0, l.list.y - 5.0, f32::NAN);
    assert_eq!(b.page_scroll, page);
}

#[test]
fn l3_the_query_words_are_lowercased_once_and_match_like_before() {
    let mut b = small();
    b.set_query("  ZED  ");
    assert_eq!(names(&b), vec!["Zed"]);
    b.set_query("zEd cs_");
    assert_eq!(names(&b), vec!["Zed"]);
    b.set_query("cs_ ZED nomatch");
    assert!(names(&b).is_empty());
    b.set_query("");
    assert!(b.visible_len() >= 2);
    // typing and backspace keep the words in step with the query
    goto(&mut b, Target::Search);
    b.type_text("ZE");
    assert_eq!(b.query(), "ZE");
    assert_eq!(names(&b), vec!["Zed"]);
    b.backspace();
    b.backspace();
    assert_eq!(b.query(), "");
    assert!(b.visible_len() >= 2);
}

#[test]
fn l2_vehicle_count_is_cached_and_a_draw_returns_the_final_layout() {
    let b = small();
    assert_eq!(b.vehicle_count(), 1);
    assert_eq!(b.vehicle_count(), b.entries().iter().filter(|e| !e.selectable()).count());
    let mut b = big(300);
    let mut r = rig(1280, 720);
    for scroll in [0.0f32, 500.0, 5_000_000.0] {
        b.list_scroll = scroll;
        b.page_scroll = scroll;
        let l = r.draw(&mut b, 1000.0, 800.0);
        // the layout of the state `draw` left behind (same text engine and scale, so the same widths)
        let s = (r.cv.w as f32 / 1000.0).min(r.cv.h as f32 / 800.0);
        let g = Gfx { cv: &mut r.cv, tx: &mut r.tx, s };
        let after = b.layout(Some(&g), Rect::new(0.0, 0.0, 1000.0, 800.0));
        let rows = |l: &BrowserLayout| l.rows.iter().map(|(i, r)| (*i, r.x, r.y)).collect::<Vec<_>>();
        assert!(!l.rows.is_empty());
        assert_eq!(rows(&l), rows(&after), "scroll {scroll}: the drawn layout is the layout of the final scroll state");
        assert_eq!((l.list, l.apply, l.content_h), (after.list, after.apply, after.content_h));
    }
}

#[test]
fn m7_apply_and_switch_back_stay_disabled_until_the_host_answers() {
    let mut b = small();
    b.set_view(view(Protagonist::Lucia));
    // Apply: pick a model that may be applied (experimental is always on, which covers Zed)
    select(&mut b, ZED);
    b.drain_actions();
    goto(&mut b, Target::Apply);
    b.key(BrowserKey::Accept);
    let first = b.drain_actions();
    assert_eq!(first.iter().filter(|a| matches!(a, BrowserAction::Apply { .. })).count(), 1);
    // the App marks it in flight when it hands it to the host
    b.set_pending(PendingOp::Apply, true);
    assert!(b.pending(PendingOp::Apply));
    b.key(BrowserKey::Accept);
    b.key(BrowserKey::Accept);
    assert!(b.drain_actions().is_empty(), "a second Apply while one is in flight queues nothing, even after a drain");
    assert!(b.apply_note().contains("Waiting"), "the note says why");
    b.clear_pending();
    b.key(BrowserKey::Accept);
    assert_eq!(b.drain_actions().iter().filter(|a| matches!(a, BrowserAction::Apply { .. })).count(), 1);
    // Switch back the same way
    goto(&mut b, Target::SwitchBack);
    b.key(BrowserKey::Accept);
    assert_eq!(b.drain_actions(), vec![BrowserAction::SwitchBack]);
    b.set_pending(PendingOp::SwitchBack, true);
    b.key(BrowserKey::Accept);
    assert!(b.drain_actions().is_empty());
    b.set_pending(PendingOp::SwitchBack, false);
    b.key(BrowserKey::Accept);
    assert_eq!(b.drain_actions(), vec![BrowserAction::SwitchBack]);
}

// ---- model change in flight ---------------------------------------------------------------------------------------

#[test]
fn applied_card_reads_loading_and_apply_waits_while_the_swap_runs() {
    let mut b = small();
    select(&mut b, VICKI_KEY);
    goto(&mut b, Target::Apply);
    b.key(BrowserKey::Accept);
    b.drain_actions();
    assert!(!b.is_loading(VICKI_KEY), "not before the host says it is busy");
    b.set_swap_busy(true);
    b.clear_pending();
    assert!(b.is_loading(VICKI_KEY));
    assert!(!b.is_loading(ZED));
    select(&mut b, ZED);
    assert_eq!(b.apply_state(), Err("Still loading the previous model...".to_string()), "Apply of any other model is greyed");
    assert!(b.apply_note().starts_with("Still loading"));
    goto(&mut b, Target::Apply);
    b.key(BrowserKey::Accept);
    assert!(b.drain_actions().iter().all(|a| !matches!(a, BrowserAction::Apply { .. })));
    b.set_swap_busy(false);
    assert!(!b.is_loading(VICKI_KEY));
    assert!(b.apply_state().is_ok());
}

#[test]
fn favourites_filter_star_toggle_and_save() {
    let mut b = small();
    b.set_kind_filter(KindFilter::Favourites);
    assert!(b.visible().is_empty());
    b.toggle_favourite(ZED);
    assert_eq!(b.visible().iter().map(|e| e.key).collect::<Vec<_>>(), vec![ZED]);
    assert_eq!(b.take_favourites(), Some(vec![ZED]));
    assert_eq!(b.take_favourites(), None);
    b.key(BrowserKey::Favourite); // cursor on Zed: unstars it
    assert!(b.visible().is_empty());
    assert_eq!(b.take_favourites(), Some(vec![]));
    b.set_favourites([ANIMAL]);
    assert_eq!(b.visible().len(), 1);
}

#[test]
fn starred_models_head_the_list_by_default() {
    let mut b = small();
    let before: Vec<u64> = b.visible().iter().map(|e| e.key).collect();
    assert_ne!(before.first(), Some(&ZED), "fixture: Zed is not first unstarred");
    b.toggle_favourite(ZED);
    assert_eq!(b.visible().first().map(|e| e.key), Some(ZED), "owner 12-13: favourites at the top");
    assert_eq!(b.visible().len(), before.len());
}

#[test]
fn a_changed_filter_returns_the_list_to_its_top() {
    let mut b = big(400);
    let mut r = rig(1280, 720);
    let l = r.draw(&mut b, 2560.0, 1440.0);
    let (x, y) = centre(&l.list);
    b.scroll_by(&l, x, y, 500.0);
    assert!(b.list_scroll > 0.0);
    b.set_query("filler");
    assert_eq!(b.list_scroll, 0.0, "query");
    b.scroll_by(&l, x, y, 500.0);
    b.set_kind_filter(KindFilter::People);
    assert_eq!(b.list_scroll, 0.0, "kind");
    b.scroll_by(&l, x, y, 500.0);
    b.set_level_filter(LevelFilter::All);
    assert_eq!(b.list_scroll, 0.0, "level");
    b.scroll_by(&l, x, y, 500.0);
    b.set_show_unnamed(true);
    assert_eq!(b.list_scroll, 0.0, "unnamed");
}
