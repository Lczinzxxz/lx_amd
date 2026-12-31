//! NSFWear bare-item gating and non-drawing variant hiding across grid, card chips, strip, and capture cache.

use std::sync::Arc;

use cac_core::{Catalog, Gender};
use cac_ui::app::{App, Input, Key, Tab};
use cac_ui::canvas::Canvas;
use cac_ui::capture_cache::{CaptureCache, NewCapture, Qc, Store, CARD_H, CARD_W};
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;

const BODY: u64 = 0x6b13_b6b4_3f95_9856;

fn frames(app: &mut App, cv: &mut Canvas, n: usize) {
    for _ in 0..n {
        app.frame(&Input { dt_ms: 16, ..Input::default() }, cv);
    }
}

fn listed(app: &App, item: u32) -> Option<usize> {
    (0..app.result_count()).find(|&i| app.card_items(i).unwrap_or(&[]).contains(&item))
}

#[test]
fn bare_items_stay_hidden_without_nsfwear_and_hidden_variants_are_skipped() {
    // 5555e524 = Long Sleeve Shrug (Black Lace) in villain-wear-bare.tsv (added 12-21).
    // 00000010 (broken/non-drawing) + 00000011 + 00000012 share one multi-variant Shirt card.
    // 00000020 (non-drawing) + 58427791 (bare) share one card -> zero visible variants -> whole card hidden.
    let catalog = "\
5555e524\tF\tJackets & Coats\tLong Sleeve Shrug\tBlack Lace\n\
00000010\tF\tShirts\tTest Shirt\tBlack\n\
00000011\tF\tShirts\tTest Shirt\tBlue\n\
00000012\tF\tShirts\tTest Shirt\tRed\n\
00000020\tF\tShirts\tDead Mixed\tBlack\n\
58427791\tF\tShirts\tDead Mixed\tWhite\n";

    // Also verify CaptureCache blocks a bare.tsv item even if its index.tsv row says Qc::Ok.
    let dir = std::env::temp_dir().join(format!("vw-bare-gate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut st, _, _) = Store::open(&dir).unwrap();
    let rgba: Vec<u8> = (0..CARD_W * CARD_H * 4).map(|i| (i * 11 % 251) as u8).collect();
    st.put(NewCapture {
        item: 0x5555_e524,
        pack: 0,
        body: BODY,
        view: "upper".into(),
        variation: None,
        crop: [0, 0, 960, 1200],
        fmt: 28,
        qc: Qc::Ok,
        captured: 1_800_000_000,
        w: CARD_W,
        h: CARD_H,
        rgba,
    })
    .unwrap();
    drop(st);
    let (cache, _) = CaptureCache::load_dir(&dir).unwrap();
    assert!(!cac_core::addon::is_loaded(), "precondition: NSFWear not loaded");
    assert!(!cache.has_ok((0x5555_e524, 0, BODY)), "bare.tsv item blocked in capture cache even with Qc::Ok");
    assert!(cache.picture_for((0x5555_e524, 0, BODY)).is_none(), "bare.tsv card image blocked without NSFWear");
    let _ = std::fs::remove_dir_all(&dir);

    // Without CaptureCache installed at all, bare cards still stay hidden and non-drawing variants are skipped.
    let c = Catalog::from_tsv(catalog).unwrap();
    let mut b = MockBackend::new(Arc::new(c), &[], Gender::Female);
    b.game_mut().slow = false;
    let mut app = App::new(Box::new(b), Text::embedded().expect("font"), Gender::Female);
    let mut cv = Canvas::new(1920, 1080);
    frames(&mut app, &mut cv, 3);
    let pos = app.tab_pos(Tab::Clothing);
    app.frame(&Input { mouse: Some(pos), dt_ms: 16, ..Input::default() }, &mut cv);
    app.frame(&Input { mouse: Some(pos), dt_ms: 16, click: true, ..Input::default() }, &mut cv);
    frames(&mut app, &mut cv, 3);
    app.choose_all_chip();
    frames(&mut app, &mut cv, 3);

    // Hide whichever variation landed at items[0] on Test Shirt (as non-drawing), and mark another unavailable.
    let shirt_idx0 = listed(&app, 0x0000_0011).expect("multi-variant shirt card");
    let orig_items = app.card_items(shirt_idx0).unwrap().to_vec();
    let hidden0 = orig_items[0];
    app.set_hidden_items(vec![hidden0, 0x0000_0020]);
    frames(&mut app, &mut cv, 3);

    assert!(listed(&app, 0x5555_e524).is_none(), "bare-only card hidden without NSFWear even without cards.pack");
    assert!(listed(&app, 0x0000_0020).is_none(), "mixed hidden+bare card hidden when no visible variant remains");

    let shirt_idx = listed(&app, orig_items[1]).expect("multi-variant shirt card stays visible");
    let remaining = app.card_items(shirt_idx).unwrap().to_vec();
    assert!(!remaining.contains(&hidden0), "non-drawing variation is pruned completely out of the card");
    assert_eq!(remaining.len(), 2, "both valid sibling variations remain");
    let (_, sel_item, _) = app.selected_variant(shirt_idx).expect("selected variant");
    assert_ne!(sel_item, hidden0, "default selection skips non-drawing item");

    // Also verify an unavailable items[0] on the remaining card is skipped by default selection and VarNext stepping.
    let unavail0 = remaining[0];
    app.set_unavailable([unavail0]);
    frames(&mut app, &mut cv, 3);
    let shirt_idx = listed(&app, remaining[1]).expect("card stays visible with 1 available variation");
    let (_, sel_avail, _) = app.selected_variant(shirt_idx).expect("selected available variant");
    assert_eq!(sel_avail, remaining[1], "default selection skips unavailable items[0]");
    app.frame(&Input { keys: vec![Key::VarNext], dt_ms: 16, ..Input::default() }, &mut cv);
    let (_, after_step, _) = app.selected_variant(shirt_idx).unwrap();
    assert_eq!(after_step, remaining[1], "VarNext never lands on unavailable variation");

    // Toggling Show unnamed still keeps bare-only cards gated behind NSFWear.
    let unnamed = app.toggle_pos(2).expect("Show unnamed toggle");
    app.frame(&Input { mouse: Some(unnamed), dt_ms: 16, ..Input::default() }, &mut cv);
    app.frame(&Input { mouse: Some(unnamed), dt_ms: 16, click: true, ..Input::default() }, &mut cv);
    frames(&mut app, &mut cv, 3);
    assert!(listed(&app, 0x5555_e524).is_none(), "Show unnamed does not bypass NSFWear bare gate");
}
