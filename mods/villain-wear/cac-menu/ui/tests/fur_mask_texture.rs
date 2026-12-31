//! Fur masks whose zones and painted eyes are drawn into their texture (cac_core::mat_override::TEX_SPECS): the
//! cards get a Zones pill and open the free-RGB part panel.

use std::sync::Arc;

use cac_core::{Catalog, Gender};
use cac_ui::app::{App, Input, Tab};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;

const M6: u32 = 0x73a6_2cb1;
const M7: u32 = 0x86d1_eaad;
const FOUR: u32 = 0xb6f2_da7a;
const CATALOG: &str = "73a62cb1\tU\tMasks\tGerman Shepherd\n86d1eaad\tU\tMasks\tTintable Canine\nb6f2da7a\tU\tMasks\tDark Canine\n";

fn frames(app: &mut App, cv: &mut Canvas, n: usize) {
    for _ in 0..n {
        app.frame(&Input { dt_ms: 16, ..Input::default() }, cv);
    }
}

#[test]
fn texture_drawn_masks_get_a_zones_pill_and_open_the_part_panel() {
    let Ok(tx) = Text::load_system() else { return };
    let mut backend = MockBackend::new(Arc::new(Catalog::from_tsv(CATALOG).unwrap()), &[], Gender::Male);
    backend.game_mut().slow = false;
    let mut app = App::new(Box::new(backend), tx, Gender::Male);
    let mut cv = Canvas::new(1920, 1080);
    app.set_fur(vec![M6, M7, FOUR]);
    frames(&mut app, &mut cv, 3);
    let (x, y) = app.tab_pos(Tab::Fur);
    for down in [false, true, false] {
        app.frame(&Input { mouse: Some((x, y)), mouse_down: down, click: down, dt_ms: 16, ..Input::default() }, &mut cv);
    }
    app.choose_all_chip();
    frames(&mut app, &mut cv, 3);
    for item in [M6, M7, FOUR] {
        let idx = (0..app.result_count())
            .find(|&i| app.card_items(i).is_some_and(|items| items.contains(&item)))
            .unwrap_or_else(|| panic!("{item:08x} card on the Fur tab"));
        assert!(app.card_zones_pos(idx).is_some(), "{item:08x} Zones pill");
        assert!(app.open_fur_colour_picker(idx), "{item:08x} panel opens");
        assert_eq!(app.fur_colour_panel().open_item(), Some(item));
        app.close_fur_colour_picker();
    }
}
