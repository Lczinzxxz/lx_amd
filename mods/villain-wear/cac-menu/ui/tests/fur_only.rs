//! Fur items show only on the Fur tab (owner 12-11 run 37: "the fur masks are still appearing in the regular masks
//! tab"): no other tab (Clothing, Hair, Headwear, Accessories, Tattoos, Addon) lists a card holding a fur item, not
//! even in a search there. Skipped when the system fonts are missing.

use std::sync::Arc;

use cac_core::{Catalog, Gender};
use cac_core::models::LUCIA_KEY;
use cac_ui::app::{App, Input, Key, Tab};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;

const CATALOG: &str = "1\tU\tMasks\tPlain Mask\n2\tU\tMasks\tRabbit mask\n3\tU\tTails\tTail A\n4\tU\tShoes\tShoes\n5\tU\tAnimal Suits\tSuit\n6\tU\tGloves\tNovelty gloves\n\
7\tU\tHairstyles\tRabbit ears hair\n8\tU\tHairstyles\tPlain bob\n9\tU\tArm Tattoos\tRabbit tattoo\na\tU\tArm Tattoos\tRose tattoo\n\
b\tU\tExt Props\tRabbit fur prop\nc\tU\tExt Props\tPlain prop\nd\tU\tHats & Caps\tRabbit hat\n";

fn frames(app: &mut App, cv: &mut Canvas, n: usize) {
    for _ in 0..n {
        app.frame(&Input { dt_ms: 16, ..Input::default() }, cv);
    }
}

#[test]
fn fur_items_are_listed_on_the_fur_tab_only() {
    let Ok(tx) = Text::load_system() else { return };
    cac_core::addon::register(cac_core::addon::AddonTab {
        label: "Extras".into(),
        categories: vec![("Ext Props".into(), "Props".into())],
        items: vec![],
        hidden_strip_ids: vec![],
        unlock_extra_anims: false,
        gate: Box::new(|model, _, _| if model != 0 { Ok(()) } else { Err("unknown".into()) }),
        is_preset: Box::new(|_| false),
        is_protected_item: Box::new(|_| false),
        fit_anchor: Box::new(|id| id),
        preset_look: Box::new(|_, _, _, _| None),
        tab_strip_cat: Box::new(|_| false),
        preview_strip_cat: Box::new(|_, _| false),
        category_view: Box::new(|_| None),
    });
    cac_core::menu_settings::ui_set(cac_core::menu_settings::NSFW, 1.0); // off by default
    let c = Catalog::from_tsv(CATALOG).unwrap();
    let mut backend = MockBackend::new(Arc::new(c), &[], Gender::Female);
    backend.game_mut().slow = false;
    let mut app = App::new(Box::new(backend), tx, Gender::Female);
    let mut cv = Canvas::new(1920, 1080);
    // fur (catalog ids are hex): the rabbit mask, tail, suit, gloves, plus fur pieces filed under hair, tattoos, addon
    // and hats
    app.set_fur(vec![2, 3, 5, 6, 7, 9, 0xb, 0xd]);
    app.set_addon(true);
    app.set_addon_model(Some(LUCIA_KEY));
    frames(&mut app, &mut cv, 3);
    assert!(app.addon_visible(), "the Addon tab is on the rail for this test");
    let mut seen_fur = Vec::new();
    let check = |app: &App, tab: Tab, what: &str, seen: &mut Vec<u32>| {
        for i in 0..app.result_count() {
            for &item in app.card_items(i).unwrap_or(&[]) {
                if app.fur_items().contains(&item) {
                    assert_eq!(tab, Tab::Fur, "fur item {item:x} listed on {tab:?} ({what})");
                    seen.push(item);
                }
            }
        }
    };
    for tab in [Tab::Clothing, Tab::Hair, Tab::Headwear, Tab::Accessories, Tab::Tattoos, Tab::Addon, Tab::Fur] {
        let p = app.tab_pos(tab);
        app.frame(&Input { mouse: Some(p), dt_ms: 16, ..Input::default() }, &mut cv);
        app.frame(&Input { mouse: Some(p), click: true, dt_ms: 16, ..Input::default() }, &mut cv);
        frames(&mut app, &mut cv, 4);
        assert_eq!(app.tab, tab);
        app.choose_all_chip();
        frames(&mut app, &mut cv, 2);
        check(&app, tab, "grid", &mut seen_fur);
        // a search there for a word only the fur items carry ("Rabbit") still lists none of them
        app.frame(&Input { keys: vec![Key::Search], dt_ms: 16, ..Input::default() }, &mut cv);
        app.frame(&Input { typed: "rabbit".into(), dt_ms: 16, ..Input::default() }, &mut cv);
        frames(&mut app, &mut cv, 4);
        check(&app, tab, "search", &mut seen_fur);
        if tab == Tab::Fur {
            assert_eq!(app.result_count(), 5, "the search ran: the five rabbit fur cards");
        }
        for _ in 0..6 {
            app.frame(&Input { keys: vec![Key::Backspace], dt_ms: 16, ..Input::default() }, &mut cv);
        }
        frames(&mut app, &mut cv, 2);
    }
    for fur in [2u32, 7, 9, 0xb, 0xd] {
        assert!(seen_fur.contains(&fur), "the Fur tab lists {fur:x}");
    }
    assert!(!seen_fur.is_empty(), "the Fur tab lists them");
}
