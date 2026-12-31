//! Wear styles (findings/CS-wear-styles.md): the open strip's Style row offers the selected variation's styles
//! (tucked, open, hood up, ...); hovering a style tries the piece on in it, a click or A keeps it; the kept piece keeps
//! its style through Keep, Undo / Redo / Reset and the look the host saves and wears. Embedded font: these never skip.

use std::sync::Arc;

use cac_core::{Catalog, Gender, Piece, StyleTable, TryOnStatus as S, DEFAULT_PACK};
use cac_ui::app::{App, Input, Key, Zone};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;

const TUCKED: u32 = 0x7374_b376;
const ROLLED: u32 = 0x8b0d_4335;
const CLOSED: u32 = 0x668e_b5c3;

const CATALOG: &str = "00000010\tU\tT-Shirts & Tops\tCrew Tee\tRed\tkerosene\n\
00000011\tU\tT-Shirts & Tops\tCrew Tee\tBlue\tkerosene\n\
00000020\tU\tJackets & Coats\tBomber\tOlive\tkerosene\n\
00000030\tU\tPants\tSlacks\tCharcoal\tkerosene\n";

fn styles_tsv() -> String {
    let mut s = String::from("# item\tvar\tlabel\tdrawable\tsource\n");
    for item in ["00000010", "00000011"] {
        s.push_str(&format!("{item}\t44e21c90\tbase\ttshirtcrewneck_fr1_000_slim_cc_un_long_full\tr\n"));
        s.push_str(&format!("{item}\t7374b376\ttucked_long_tshirt\ttshirtcrewneck_fr1_000_slim_cc_tu_long_full\tr\n"));
        s.push_str(&format!("{item}\t8b0d4335\tuntucked_rolled_tshirt\ttshirtcrewneck_fr1_000_slim_cc_un_roll_full\tr\n"));
    }
    s.push_str("00000020\t44e21c90\tbase\tjacketbomber_fr1_000_regular_o_hl_long_full\tr\n");
    s.push_str("00000020\t668eb5c3\t\tjacketbomber_fr1_000_regular_c_hl_long_full\tr\n");
    s
}

struct Rig {
    app: App,
    cv: Canvas,
    mouse: Option<(f32, f32)>,
}

impl Rig {
    fn new(with_styles: bool) -> Rig {
        let mut c = Catalog::from_tsv(CATALOG).unwrap();
        if with_styles {
            c.set_styles(StyleTable::from_tsv(&styles_tsv()).unwrap());
        }
        let mut b = MockBackend::new(Arc::new(c), &[], Gender::Female);
        b.game_mut().slow = false;
        let app = App::new(Box::new(b), Text::embedded().expect("font"), Gender::Female);
        let mut r = Rig { app, cv: Canvas::new(1920, 1080), mouse: None };
        r.idle(100);
        r
    }
    fn frames(&mut self, ms: u32, f: impl Fn(&mut Input)) {
        let mut left = ms;
        while left > 0 {
            let dt = left.min(16);
            let mut i = Input { mouse: self.mouse, dt_ms: dt, ..Input::default() };
            f(&mut i);
            self.app.frame(&i, &mut self.cv);
            left -= dt;
        }
    }
    fn idle(&mut self, ms: u32) {
        self.frames(ms, |_| {});
    }
    fn once(&mut self, f: impl Fn(&mut Input)) {
        let mut i = Input { mouse: self.mouse, dt_ms: 16, ..Input::default() };
        f(&mut i);
        self.app.frame(&i, &mut self.cv);
    }
    fn click(&mut self) {
        self.once(|i| i.click = true);
        self.idle(50);
    }
    fn key(&mut self, k: Key) {
        self.once(move |i| {
            i.pad = true;
            i.keys.push(k);
        });
    }
    fn status(&self) -> S {
        self.app.status_view().status.clone()
    }
    fn worn(&self) -> Vec<Piece> {
        self.app.status_view().committed.outfit.pieces().to_vec()
    }
    fn card_holding(&self, item: u32) -> usize {
        (0..self.app.result_count()).find(|&i| self.app.card_items(i).is_some_and(|v| v.contains(&item))).unwrap_or_else(|| panic!("no card for {item:x}"))
    }
    /// Clicks the card holding `item`: its strip opens under its row.
    fn open(&mut self, item: u32) -> usize {
        let i = self.card_holding(item);
        self.mouse = self.app.card_pos(i);
        self.idle(50);
        self.click();
        // the pointer moves a little: the hold after opening ends
        self.mouse = self.mouse.map(|(x, y)| (x + 8.0, y));
        self.idle(50);
        i
    }
    fn pill(&mut self, k: usize) {
        self.mouse = self.app.style_pill_pos(k);
        assert!(self.mouse.is_some(), "style pill {k} is not laid out");
        self.idle(700);
    }
}

#[test]
fn the_strip_offers_the_styles_with_readable_labels() {
    let mut r = Rig::new(true);
    let i = r.open(0x10);
    let (item, labels, cur) = r.app.style_row(i).expect("a Style row under the tee's colours");
    assert_eq!(item, 0x10);
    assert_eq!(labels, vec!["Untucked, long", "Tucked, long", "Untucked, rolled sleeves"]);
    assert_eq!(cur, 0, "nothing chosen or worn: the default style");
    // a card without styles has no row
    r.mouse = None;
    let j = r.open(0x30);
    assert!(r.app.style_row(j).is_none(), "the slacks have one version and no styles: no strip");
}

#[test]
fn hovering_a_style_previews_it_and_a_click_keeps_it() {
    let mut r = Rig::new(true);
    r.open(0x10);
    r.pill(1);
    assert_eq!(r.status(), S::Previewing(Piece { item: 0x10, pack: TUCKED }), "hover tries the tee on tucked");
    r.click();
    r.idle(300);
    assert!(r.worn().contains(&Piece { item: 0x10, pack: TUCKED }), "kept tucked: {:?}", r.worn());
    assert_eq!(r.app.take_kept_styled(), vec![(0x10, Some(TUCKED))], "the host hears the style with the keep");
    // the other colour of the card is tried in the same style
    let blue = r.app.swatch_pos(1).expect("Blue swatch");
    r.mouse = Some(blue);
    r.idle(700);
    assert_eq!(r.status(), S::Previewing(Piece { item: 0x11, pack: TUCKED }));
}

#[test]
fn a_worn_piece_changes_style_instead_of_coming_off_and_undo_brings_the_old_one() {
    let mut r = Rig::new(true);
    let i = r.open(0x10);
    r.pill(1);
    r.click();
    r.idle(300);
    assert!(r.worn().contains(&Piece { item: 0x10, pack: TUCKED }));
    r.app.take_kept_styled();
    // rolled sleeves on the worn tee: kept in the new style, not taken off
    r.pill(2);
    assert_eq!(r.status(), S::Previewing(Piece { item: 0x10, pack: ROLLED }));
    r.click();
    r.idle(300);
    assert!(r.worn().contains(&Piece { item: 0x10, pack: ROLLED }), "{:?}", r.worn());
    assert!(!r.worn().iter().any(|p| p.item == 0x10 && p.pack == TUCKED), "one tee, in one style");
    assert_eq!(r.app.take_kept_styled(), vec![(0x10, Some(ROLLED))]);
    // the row shows the worn style as current
    assert_eq!(r.app.style_row(i).map(|x| x.2), Some(2));
    // the default style is a choice too
    r.pill(0);
    r.click();
    r.idle(300);
    assert!(r.worn().contains(&Piece { item: 0x10, pack: DEFAULT_PACK }));
    assert_eq!(r.app.take_kept_styled(), vec![(0x10, Some(DEFAULT_PACK))]);
    // Undo: rolled again; Undo: tucked; Redo: rolled; Reset: nothing
    r.mouse = None;
    r.key(Key::Undo);
    r.idle(300);
    assert!(r.worn().contains(&Piece { item: 0x10, pack: ROLLED }), "{:?}", r.worn());
    r.key(Key::Undo);
    r.idle(300);
    assert!(r.worn().contains(&Piece { item: 0x10, pack: TUCKED }), "{:?}", r.worn());
    r.key(Key::Redo);
    r.idle(300);
    assert!(r.worn().contains(&Piece { item: 0x10, pack: ROLLED }));
    // a hover of the worn tee (no style chosen since the undo) goes out in the style it is worn in
    let c = r.card_holding(0x10);
    r.mouse = r.app.card_pos(c);
    r.idle(700);
    assert_eq!(r.status(), S::Previewing(Piece { item: 0x10, pack: ROLLED }));
}

#[test]
fn a_single_version_with_styles_opens_its_strip_and_keeps_a_style() {
    let mut r = Rig::new(true);
    let i = r.open(0x20);
    assert!(!r.worn().iter().any(|p| p.item == 0x20), "a click on the card opens the styles, it does not keep: {:?}", r.worn());
    let (_, labels, _) = r.app.style_row(i).expect("the bomber's styles");
    assert_eq!(labels, vec!["Open", "Closed"]);
    r.pill(1);
    assert_eq!(r.status(), S::Previewing(Piece { item: 0x20, pack: CLOSED }));
    r.click();
    r.idle(300);
    assert!(r.worn().contains(&Piece { item: 0x20, pack: CLOSED }));
}

#[test]
fn the_pad_walks_into_the_style_row_and_keeps_a_style() {
    let mut r = Rig::new(true);
    let c = r.card_holding(0x10);
    while r.app.zone_now() != Zone::Grid {
        r.key(Key::Down);
    }
    while r.app.focus_index() != c {
        r.key(if r.app.focus_index() < c { Key::Right } else { Key::Left });
    }
    r.key(Key::Accept); // keeps the shown colour and opens the strip
    r.idle(300);
    assert_eq!(r.app.zone_now(), Zone::Variants);
    r.key(Key::Down); // from the only swatch row: into the Style row
    assert!(r.app.style_row(c).is_some());
    r.key(Key::Right);
    r.idle(700);
    assert_eq!(r.status(), S::Previewing(Piece { item: 0x10, pack: TUCKED }), "focus on a style tries it on");
    r.key(Key::Up);
    r.key(Key::Down);
    r.key(Key::Right);
    r.key(Key::Right);
    r.idle(700);
    assert_eq!(r.status(), S::Previewing(Piece { item: 0x10, pack: ROLLED }));
    r.key(Key::Accept);
    r.idle(300);
    assert_eq!(r.app.zone_now(), Zone::Grid);
    assert!(r.worn().contains(&Piece { item: 0x10, pack: ROLLED }), "{:?}", r.worn());
}

#[test]
fn without_a_style_table_nothing_changes() {
    let mut r = Rig::new(false);
    let i = r.open(0x10);
    assert!(r.app.style_row(i).is_none());
    // the bomber has one version and no styles: a click keeps it as before
    r.mouse = None;
    r.idle(50);
    let b = r.card_holding(0x20);
    r.mouse = r.app.card_pos(b);
    r.idle(700);
    r.click();
    r.idle(300);
    assert!(r.worn().contains(&Piece::new(0x20)));
}
