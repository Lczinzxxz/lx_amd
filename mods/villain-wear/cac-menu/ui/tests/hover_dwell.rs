//! Hover dwell (owner 12-13): a mouse hover previews a card only after resting on it for the dwell. The rest must be
//! timed from when the pointer reached that card, not from an earlier pass over it.

use std::sync::Arc;

use cac_core::{Catalog, Gender, TryOnStatus as S};
use cac_ui::app::{App, Input};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;

const CATALOG: &str = "00000001\tU\tHats & Caps\tCap\n00000002\tU\tHats & Caps\tBeanie\n00000003\tU\tHats & Caps\tFedora\n";
const DWELL: u64 = 400;

fn idle(app: &mut App, cv: &mut Canvas, mouse: Option<(f32, f32)>, ms: u32) {
    let mut left = ms;
    while left > 0 {
        let dt = left.min(16);
        app.frame(&Input { mouse, dt_ms: dt, ..Input::default() }, cv);
        left -= dt;
    }
}

fn on(app: &App, item: u32) -> bool {
    matches!(&app.status_view().status, S::Previewing(p) | S::Loading(p) if p.item == item)
}

#[test]
fn an_earlier_pass_over_a_card_does_not_count_as_its_rest() {
    let c = Catalog::from_tsv(CATALOG).unwrap();
    let mut b = MockBackend::new(Arc::new(c), &[], Gender::Female);
    b.game_mut().slow = false;
    let mut app = App::new(Box::new(b), Text::embedded().expect("font"), Gender::Female);
    app.choose_all_chip();
    app.set_hover_dwell_ms(DWELL);
    let mut cv = Canvas::new(1920, 1080);
    idle(&mut app, &mut cv, None, 200);
    let tab = app.tab_pos(cac_ui::app::Tab::Headwear);
    idle(&mut app, &mut cv, Some(tab), 50);
    app.frame(&Input { mouse: Some(tab), dt_ms: 16, click: true, ..Input::default() }, &mut cv);
    idle(&mut app, &mut cv, None, 100);
    app.choose_all_chip();
    idle(&mut app, &mut cv, None, 100);
    let n = app.result_count();
    assert!(n >= 3, "three hats");
    let pos: Vec<(f32, f32)> = (0..n).filter_map(|i| app.card_pos(i)).collect();
    let (a, bpos) = (pos[0], pos[1]);
    let item_a = app.card_items(0).unwrap()[0];
    // move pointer from neutral area onto A so hover_hold releases on real motion
    idle(&mut app, &mut cv, Some((1.0, 1.0)), 32);
    // rest on A long enough: it previews
    idle(&mut app, &mut cv, Some(a), 1500);
    assert!(on(&app, item_a), "{:?}", app.status_view().status);
    // sweep across B for one frame batch (well under the dwell) and back onto A; B never previews
    idle(&mut app, &mut cv, Some(bpos), 100);
    idle(&mut app, &mut cv, Some(a), 2000);
    // now arrive on B: the pass from 2 s ago is no rest, the full dwell starts again
    idle(&mut app, &mut cv, Some(bpos), 300);
    let item_b = app.card_items(1).unwrap()[0];
    assert!(!on(&app, item_b), "B previewed after 300 ms of rest (dwell {DWELL} ms)");
    idle(&mut app, &mut cv, Some(bpos), 1500);
    assert!(on(&app, item_b), "{:?}", app.status_view().status);
}
