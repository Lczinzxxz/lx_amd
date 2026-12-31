//! Settings, Cards per row: three, four or five clothing cards side by side, the pictures growing and shrinking with
//! them. Skipped when the system fonts are missing. Writes PNGs to `<temp_dir>/villain-wear-shots`.

use std::sync::Arc;

use cac_core::menu_settings::{self as ms, Values, CARDS_PER_ROW};
use cac_core::{Catalog, Gender};
use cac_ui::app::{card_plate, App, Input, Tab};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;

fn frames(app: &mut App, cv: &mut Canvas, n: usize) {
    for _ in 0..n {
        app.frame(&Input { dt_ms: 16, ..Input::default() }, cv);
    }
}

#[test]
fn the_grid_follows_the_cards_per_row_setting() {
    assert_eq!(Values::default().get(CARDS_PER_ROW), 4.0);
    assert_eq!([3.0, 4.0, 5.0].map(|v| ms::shown(CARDS_PER_ROW, v)), ["3 wide", "4 wide", "5 wide"]);
    let mut v = Values::default();
    v.read("cards_per_row = 9");
    assert_eq!(v.get(CARDS_PER_ROW), 5.0, "kept within three to five");

    let Ok(tx) = Text::load_system() else { return };
    ms::install(Values::default());
    let tsv: String = (0..90u32).map(|i| format!("{:X}\tU\tShoes\tHigh Top Leather Trainers {:02}, {}\n", i + 1, i / 6, ["Red", "Black", "White", "Navy", "Green", "Pink"][i as usize % 6])).collect();
    let mut backend = MockBackend::new(Arc::new(Catalog::from_tsv(&tsv).unwrap()), &[], Gender::Female);
    backend.game_mut().slow = false;
    let mut app = App::new(Box::new(backend), tx, Gender::Female);
    let mut cv = Canvas::new(2560, 1440);
    frames(&mut app, &mut cv, 3);
    let p = app.tab_pos(Tab::Clothing);
    app.frame(&Input { mouse: Some(p), dt_ms: 16, ..Input::default() }, &mut cv);
    app.frame(&Input { mouse: Some(p), click: true, dt_ms: 16, ..Input::default() }, &mut cv);
    frames(&mut app, &mut cv, 3);
    let mut sides = Vec::new();
    for want in [3usize, 4, 5] {
        ms::ui_set(CARDS_PER_ROW, want as f32);
        frames(&mut app, &mut cv, 3);
        let g = app.geo();
        assert_eq!(g.cols, want);
        let first = g.cards[0].1;
        assert_eq!(g.cards.iter().filter(|(_, r)| r.y == first.y).count(), want, "a full first row");
        for (_, r) in &g.cards {
            assert!(r.right() <= g.grid.right() + 0.5, "{want} wide: inside the panel");
            let plate = card_plate(*r);
            assert!(plate.w >= plate.h && plate.bottom() + 100.0 < r.bottom(), "{want} wide: the picture, then its text");
        }
        sides.push(app.card_picture_rect(0).unwrap().w);
        let dir = std::env::temp_dir().join("villain-wear-shots");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("cards-{want}-wide.png")), cac_ui::png::encode(cv.w, cv.h, &cv.px)).unwrap();
    }
    assert!(sides[0] > sides[1] && sides[1] > sides[2], "fewer cards, larger pictures: {sides:?}");
    ms::install(Values::default());
}
