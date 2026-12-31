//! Targeted tests for the Fur tab zone colourway picker panel (findings/DX-colour-zones-live.md):
//! picker open/close, swatch selection across zones, wheel snap to nearest palette row, reset,
//! per-lead isolation, NPC refusal notice, and keyboard/pad navigation.

use std::sync::Arc;

use cac_core::colourway::{Colourway, Lead};
use cac_core::fur_palette::{oklab_dist2, PaletteTable, DECK_DEDUP_DELTA};
use cac_core::{Catalog, Gender};
use cac_ui::app::{App, Input, Key, Tab};
use cac_ui::canvas::{Canvas, Rect};
use cac_ui::fur_colour_panel::{Focus, NPC_NOTICE};
use cac_ui::gfx;
use cac_ui::mock::MockBackend;
use cac_ui::spectrum_wheel::SwatchDeck;
use cac_ui::text::Text;

const APEX_BODY: u32 = 0x6df7_e091;
const APEX_TAIL: u32 = 0x918a_3c27;
const VIBRANT_PAL: u32 = 0x1a5e_6fbf;

const BAKED_HEAD: u32 = 0x0bad_0f01;
const CLEAN_PAL: u32 = 0x2451_ecaf;
const HAIR_PAL: u32 = 0x1e64_f584;

const CATALOG: &str = "6df7e091\tU\tAnimal Suits\tApex Body\n918a3c27\tU\tTails\tApex Tail\n0bad0f01\tU\tMasks\tBaked Mascot Head\n00000001\tU\tShirts\tPlain Tee\n";

const PALETTE: &str = "\
ped_tint_garment_vibrant\t1a5e6fbf\t00\t141414\t0b0b0b\t575757\tblack\tBlack\t6df7e091,918a3c27\n\
ped_tint_garment_vibrant\t1a5e6fbf\t06\td7d7d7\t535353\te3e3e3\twhite\tWhite\t\n\
ped_tint_garment_vibrant\t1a5e6fbf\t39\td66013\t553c3c\te2bdbd\tcopper\tOrange\t\n\
ped_tint_garment_vibrant\t1a5e6fbf\te9\td4b040\t553c3c\te2bdbd\tgolden\tGold\t\n\
ped_tint_garment_vibrant\t1a5e6fbf\t14\t1f5bd6\t0d265a\t6992e6\tblue\tBlue\t\n\
ped_tint_garment_clean\t2451ecaf\t20\t1f5bd6\t0d265a\t6992e6\tblue\tBlue\t\n\
ped_tint_garment_clean\t2451ecaf\t21\td66013\t553c3c\te2bdbd\tcopper\tOrange\t\n\
ped_tint_hair\t1e64f584\t08\t4b3222\t20140d\t7c5842\tbrown\tBrown\t\n\
ped_tint_hair\t1e64f584\t10\tdc3a3a\t5a1010\te86a6a\tred\tRed\t\n";

fn frames(app: &mut App, cv: &mut Canvas, n: usize) {
    for _ in 0..n {
        app.frame(&Input { dt_ms: 16, ..Input::default() }, cv);
    }
}

/// The colourway book the host would get once the picks have settled (`COLOURWAY_SETTLE_MS`).
fn settled_take(app: &mut App, cv: &mut Canvas) -> Option<cac_core::colourway::ColourwayBook> {
    for _ in 0..3 {
        app.frame(&Input { dt_ms: 250, ..Input::default() }, cv);
    }
    app.take_colourways()
}

fn click_at(app: &mut App, cv: &mut Canvas, pos: (f32, f32)) {
    app.frame(&Input { mouse: Some(pos), dt_ms: 16, ..Input::default() }, cv);
    app.frame(&Input { mouse: Some(pos), mouse_down: true, click: true, dt_ms: 16, ..Input::default() }, cv);
    app.frame(&Input { mouse: Some(pos), dt_ms: 16, ..Input::default() }, cv);
}

fn click_design(app: &mut App, cv: &mut Canvas, x: f32, y: f32) {
    let s = app.scale();
    click_at(app, cv, (x * s, y * s));
}

fn click_rect(app: &mut App, cv: &mut Canvas, r: cac_ui::canvas::Rect) {
    click_design(app, cv, r.x + r.w / 2.0, r.y + r.h / 2.0);
}

fn setup(lead: Option<Lead>) -> Option<(App, Canvas)> {
    let tx = Text::load_system().ok()?;
    let c = Catalog::from_tsv(CATALOG).unwrap();
    let mut backend = MockBackend::new(Arc::new(c), &[], Gender::Male);
    backend.game_mut().slow = false;
    let mut app = App::new(Box::new(backend), tx, Gender::Male);
    let mut cv = Canvas::new(1920, 1080);
    app.set_fur(vec![APEX_BODY, APEX_TAIL, BAKED_HEAD]);
    let (table, bad) = PaletteTable::parse(PALETTE);
    assert!(bad.is_empty());
    app.set_fur_palettes(table);
    app.set_colourway_lead(lead);
    frames(&mut app, &mut cv, 3);
    // Switch to Fur tab
    let tab_pos = app.tab_pos(Tab::Fur);
    click_at(&mut app, &mut cv, tab_pos);
    frames(&mut app, &mut cv, 3);
    assert_eq!(app.tab, Tab::Fur);
    app.choose_all_chip();
    frames(&mut app, &mut cv, 3);
    Some((app, cv))
}

fn apex_card_idx(app: &App) -> usize {
    (0..app.result_count())
        .find(|&i| app.card_items(i).is_some_and(|items| items.contains(&APEX_BODY)))
        .expect("Apex Body card on Fur tab")
}

#[test]
fn fur_picker_open_swatch_select_and_reset_per_lead() {
    let Some((mut app, mut cv)) = setup(Some(Lead::Jason)) else { return };
    let idx = apex_card_idx(&app);

    // Click "Zones" button on Apex Body card
    let zones_btn = app.card_zones_pos(idx).expect("Zones button laid out on Fur card");
    click_at(&mut app, &mut cv, zones_btn);
    frames(&mut app, &mut cv, 2);
    assert!(app.fur_colour_shown());
    assert_eq!(app.fur_colour_open_item(), Some(APEX_BODY));

    let view = app.geo().grid;
    // Zone 0: select Orange (0x39) swatch
    let orange_rect = {
        let (_, groups) = app.zone_picker(APEX_BODY).unwrap();
        app.fur_colour_panel().swatch_rect(view, &groups, VIBRANT_PAL, 0x39).expect("orange swatch rect")
    };
    click_rect(&mut app, &mut cv, orange_rect);
    assert_eq!(app.colourway_of(APEX_BODY), Some(Colourway { palette: VIBRANT_PAL, rows: [0x39, 0x00, 0x00] }));
    assert!(app.take_colourways().is_none(), "a pick waits for the colours to settle before the suit is re-dressed");
    let book = settled_take(&mut app, &mut cv).expect("dirty after zone 0 pick");
    assert_eq!(book.get(Lead::Jason, APEX_BODY), Some(Colourway { palette: VIBRANT_PAL, rows: [0x39, 0x00, 0x00] }));
    assert!(settled_take(&mut app, &mut cv).is_none(), "dirty flag cleared after take");

    // Switch to Zone 1 pill and select White (0x06) swatch
    let z1 = app.fur_colour_panel().zone_rect(view, 1);
    click_rect(&mut app, &mut cv, z1);
    assert_eq!(app.fur_colour_panel().active_zone(), 1);

    let white_rect = {
        let (_, groups) = app.zone_picker(APEX_BODY).unwrap();
        app.fur_colour_panel().swatch_rect(view, &groups, VIBRANT_PAL, 0x06).expect("white swatch rect")
    };
    click_rect(&mut app, &mut cv, white_rect);
    assert_eq!(app.colourway_of(APEX_BODY), Some(Colourway { palette: VIBRANT_PAL, rows: [0x39, 0x06, 0x00] }));
    assert!(settled_take(&mut app, &mut cv).is_some());

    // Switch lead to Lucia: Jason's colourway stays untouched, Lucia picks Gold (0xe9) on Zone 0
    app.set_colourway_lead(Some(Lead::Lucia));
    frames(&mut app, &mut cv, 1);
    assert_eq!(app.colourway_of(APEX_BODY), None);
    let z0 = app.fur_colour_panel().zone_rect(view, 0);
    click_rect(&mut app, &mut cv, z0);
    let gold_rect = {
        let (_, groups) = app.zone_picker(APEX_BODY).unwrap();
        app.fur_colour_panel().swatch_rect(view, &groups, VIBRANT_PAL, 0xe9).expect("gold swatch rect")
    };
    click_rect(&mut app, &mut cv, gold_rect);
    let book = settled_take(&mut app, &mut cv).expect("dirty after Lucia pick");
    assert_eq!(book.get(Lead::Jason, APEX_BODY), Some(Colourway { palette: VIBRANT_PAL, rows: [0x39, 0x06, 0x00] }));
    assert_eq!(book.get(Lead::Lucia, APEX_BODY), Some(Colourway { palette: VIBRANT_PAL, rows: [0xe9, 0x00, 0x00] }));

    // Click Reset on Lucia: clears Lucia only, Jason intact
    let reset_r = app.fur_colour_panel().reset_rect(view);
    click_rect(&mut app, &mut cv, reset_r);
    assert_eq!(app.colourway_of(APEX_BODY), None);
    let book = settled_take(&mut app, &mut cv).expect("dirty after reset");
    assert_eq!(book.get(Lead::Lucia, APEX_BODY), None);
    assert_eq!(book.get(Lead::Jason, APEX_BODY), Some(Colourway { palette: VIBRANT_PAL, rows: [0x39, 0x06, 0x00] }));

    // Click Back to close picker
    let back_r = app.fur_colour_panel().back_rect(view);
    click_rect(&mut app, &mut cv, back_r);
    assert!(!app.fur_colour_shown());
}

#[test]
fn fur_picker_wheel_snaps_to_nearest_palette_row() {
    let Some((mut app, mut cv)) = setup(Some(Lead::Jason)) else { return };
    let idx = apex_card_idx(&app);
    assert!(app.open_fur_colour_picker(idx));
    frames(&mut app, &mut cv, 2);

    let view = app.geo().grid;
    // Click the hue ring near blue (~220 degrees): snaps to Blue row (0x14)
    let (rx, ry) = app.fur_colour_panel().wheel_ring_pos(view, 220.0);
    click_design(&mut app, &mut cv, rx, ry);
    assert_eq!(app.colourway_of(APEX_BODY), Some(Colourway { palette: VIBRANT_PAL, rows: [0x14, 0x00, 0x00] }));
    assert!(settled_take(&mut app, &mut cv).is_some());

    // Drag inside the S/V square to top-left (s=0, v=1 -> pure white): snaps to White row (0x06)
    let (sx, sy) = app.fur_colour_panel().wheel_square_pos(view, 0.0, 1.0);
    click_design(&mut app, &mut cv, sx, sy);
    assert_eq!(app.colourway_of(APEX_BODY), Some(Colourway { palette: VIBRANT_PAL, rows: [0x06, 0x00, 0x00] }));
    assert!(settled_take(&mut app, &mut cv).is_some());

    // Click the hue ring near orange (~24 degrees): neutral bumps to vibrant and snaps to Orange row (0x39)
    let (ox, oy) = app.fur_colour_panel().wheel_ring_pos(view, 24.0);
    click_design(&mut app, &mut cv, ox, oy);
    assert_eq!(app.colourway_of(APEX_BODY), Some(Colourway { palette: VIBRANT_PAL, rows: [0x39, 0x00, 0x00] }));
}

#[test]
fn fur_picker_npc_target_shows_refusal_note_and_makes_no_change() {
    let Some((mut app, mut cv)) = setup(None) else { return };
    let idx = apex_card_idx(&app);

    // Picker still opens on an NPC target so the user sees the lead-only warning
    let zones_btn = app.card_zones_pos(idx).expect("Zones button visible even on NPC");
    click_at(&mut app, &mut cv, zones_btn);
    assert!(app.fur_colour_shown());

    // Verify rendered text includes the exact NPC refusal notice
    gfx::trace_text(true);
    frames(&mut app, &mut cv, 1);
    let draws = gfx::take_text_trace();
    gfx::trace_text(false);
    assert!(
        draws.iter().any(|d| d.text == NPC_NOTICE),
        "expected NPC refusal notice {NPC_NOTICE:?} in drawn text, got {:?}",
        draws.iter().map(|d| d.text.as_str()).collect::<Vec<_>>()
    );

    // Clicking a swatch, wheel, or Reset must refuse and leave colourways clean
    let view = app.geo().grid;
    let orange_rect = {
        let groups = app.fur_palettes().deck();
        app.fur_colour_panel().swatch_rect(view, &groups, VIBRANT_PAL, 0x39).expect("orange swatch rect")
    };
    click_rect(&mut app, &mut cv, orange_rect);
    assert!(settled_take(&mut app, &mut cv).is_none(), "NPC swatch click must not dirty colourways");
    assert!(app.note_text().is_some_and(|n| n.contains("Jason or Lucia")));

    let (rx, ry) = app.fur_colour_panel().wheel_ring_pos(view, 24.0);
    click_design(&mut app, &mut cv, rx, ry);
    assert!(settled_take(&mut app, &mut cv).is_none(), "NPC wheel click must not dirty colourways");

    let reset_r = app.fur_colour_panel().reset_rect(view);
    click_rect(&mut app, &mut cv, reset_r);
    assert!(settled_take(&mut app, &mut cv).is_none(), "NPC reset click must not dirty colourways");
}

#[test]
fn fur_picker_keyboard_and_pad_navigation() {
    let Some((mut app, mut cv)) = setup(Some(Lead::Jason)) else { return };
    let idx = apex_card_idx(&app);
    // Navigate to the focused card in Grid and open picker via VarNext ('.' on keyboard)
    for _ in 0..idx {
        app.frame(&Input { keys: vec![Key::Right], pad: true, dt_ms: 16, ..Input::default() }, &mut cv);
    }
    app.frame(&Input { keys: vec![Key::VarNext], pad: true, dt_ms: 16, ..Input::default() }, &mut cv);
    assert!(app.fur_colour_shown(), "VarNext opens Fur zone picker on single-variant Fur card");
    frames(&mut app, &mut cv, 1);
    assert_eq!(app.fur_colour_panel().active_zone(), 0);

    // Right moves Zone 0 -> Zone 1
    app.frame(&Input { keys: vec![Key::Right], pad: true, dt_ms: 16, ..Input::default() }, &mut cv);
    assert_eq!(app.fur_colour_panel().active_zone(), 1);

    // Accept on Zone 1 enters swatch grid; Right moves to next swatch, Accept picks it
    app.frame(&Input { keys: vec![Key::Accept], pad: true, dt_ms: 16, ..Input::default() }, &mut cv);
    app.frame(&Input { keys: vec![Key::Right], pad: true, dt_ms: 16, ..Input::default() }, &mut cv);
    app.frame(&Input { keys: vec![Key::Accept], pad: true, dt_ms: 16, ..Input::default() }, &mut cv);
    let cw = app.colourway_of(APEX_BODY).expect("keyboard swatch pick sets colourway");
    assert_ne!(cw.rows[1], 0x00, "zone 1 changed from default black");
    assert!(settled_take(&mut app, &mut cv).is_some());

    // Key::Reset clears the colourway
    app.frame(&Input { keys: vec![Key::Reset], pad: true, dt_ms: 16, ..Input::default() }, &mut cv);
    assert_eq!(app.colourway_of(APEX_BODY), None);
    assert!(settled_take(&mut app, &mut cv).is_some());

    // Key::Back closes the picker
    app.frame(&Input { keys: vec![Key::Back], pad: true, dt_ms: 16, ..Input::default() }, &mut cv);
    assert!(!app.fur_colour_shown());
}

/// Owner 12-12: no palette or family sections, one rainbow-ordered "Colours" deck (colours within the dedupe delta
/// show once); a swatch of another palette snaps to the item's palette by colour (dll add_items writes rows of the
/// parent's palette only).
#[test]
fn fur_picker_deck_is_one_rainbow_deck_and_snaps_foreign_rows() {
    let Some((mut app, mut cv)) = setup(Some(Lead::Jason)) else { return };
    let idx = apex_card_idx(&app);
    assert!(app.open_fur_colour_picker(idx));
    frames(&mut app, &mut cv, 2);
    let (_, groups) = app.zone_picker(APEX_BODY).unwrap();
    let labels: Vec<&str> = groups.iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(labels, ["Colours"]);
    // the clean orange (0x21) is the same colour as vibrant 0x39: shown once
    let all: Vec<_> = groups[0].1.iter().collect();
    assert_eq!(all.iter().filter(|s| (s.palette, s.row) == (CLEAN_PAL, 0x21) || (s.palette, s.row) == (VIBRANT_PAL, 0x39)).count(), 1);
    assert!(all.iter().any(|s| s.palette == HAIR_PAL), "hair colours are in the deck");

    let view = app.geo().grid;
    let r = app.fur_colour_panel().swatch_rect(view, &groups, VIBRANT_PAL, 0x39).expect("vibrant orange swatch");
    click_rect(&mut app, &mut cv, r);
    assert_eq!(app.colourway_of(APEX_BODY), Some(Colourway { palette: VIBRANT_PAL, rows: [0x39, 0x00, 0x00] }));
    // a hair swatch (red) snaps to a row of the garment's own palette
    let (_, groups) = app.zone_picker(APEX_BODY).unwrap();
    let r = app.fur_colour_panel().swatch_rect(view, &groups, HAIR_PAL, 0x10).expect("hair red swatch");
    click_rect(&mut app, &mut cv, r);
    let cw = app.colourway_of(APEX_BODY).unwrap();
    assert_eq!(cw.palette, VIBRANT_PAL, "never a hair palette on a garment record");
}

/// Bug C1: a baked item (record +0x1c = 0xfcef23e3, no palette lists it) gets no Zones pill and no picker.
/// (0xf253ef95, the Cat mask, is a per-part RGB mask item since `mat_override::editable`: it has the pill by that route.)
#[test]
fn baked_fur_item_has_no_zones_pill() {
    let Some((mut app, _cv)) = setup(Some(Lead::Jason)) else { return };
    let idx = (0..app.result_count())
        .find(|&i| app.card_items(i).is_some_and(|items| items.contains(&BAKED_HEAD)))
        .expect("baked head card on Fur tab");
    assert!(app.card_zones_pos(idx).is_none(), "no Zones pill on a baked item");
    assert!(!app.open_fur_colour_picker(idx));
    assert!(app.zone_picker(BAKED_HEAD).is_none());
    assert!(app.card_zones_pos(apex_card_idx(&app)).is_some());
}

/// Regression: deduped palette rows (dropped by `DECK_DEDUP_DELTA`) must still resolve to their kept deck swatch
/// so active highlights, keyboard swatch entry, and the info card never go blank.
#[test]
fn every_palette_row_resolves_to_a_kept_deck_swatch() {
    let area = Rect::new(0.0, 0.0, 640.0, 480.0);
    let deck = SwatchDeck::new();
    let max2 = DECK_DEDUP_DELTA * DECK_DEDUP_DELTA;

    // Synthetic fixture: CLEAN_PAL rows 0x20 (Blue) and 0x21 (Orange) are deduped against VIBRANT_PAL 0x14 and 0x39.
    let (table, bad) = PaletteTable::parse(PALETTE);
    assert!(bad.is_empty());
    let groups = table.deck();
    assert!(deck.index_of_row(area, &groups, CLEAN_PAL, 0x20).is_none(), "0x20 is deduped out of the deck");
    assert!(deck.index_of_row(area, &groups, CLEAN_PAL, 0x21).is_none(), "0x21 is deduped out of the deck");
    let (i_blue, p_blue, r_blue) = deck.resolve_row(area, &groups, &table, CLEAN_PAL, 0x20).expect("deduped blue resolves");
    assert_eq!((p_blue, r_blue), (VIBRANT_PAL, 0x14));
    assert_eq!(deck.entry_at(area, &groups, i_blue).map(|s| (s.palette, s.row)), Some((VIBRANT_PAL, 0x14)));
    let (i_orange, p_orange, r_orange) = deck.resolve_row(area, &groups, &table, CLEAN_PAL, 0x21).expect("deduped orange resolves");
    assert_eq!((p_orange, r_orange), (VIBRANT_PAL, 0x39));
    assert_eq!(deck.entry_at(area, &groups, i_orange).map(|s| (s.palette, s.row)), Some((VIBRANT_PAL, 0x39)));

    // Full real palette file when present: every row across every palette resolves to a valid kept deck swatch.
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../villain-wear-fur-palette.tsv");
    let Ok(text) = std::fs::read_to_string(path) else { return };
    let (real, bad) = PaletteTable::parse(&text);
    assert!(bad.is_empty(), "{bad:?}");
    let real_groups = real.deck();
    let mut total_rows = 0usize;
    let mut deduped_rows = 0usize;
    for p in real.palettes() {
        for r in &p.rows {
            total_rows += 1;
            if deck.index_of_row(area, &real_groups, p.hash, r.row).is_none() {
                deduped_rows += 1;
            }
            let (idx, kp, kr) = deck
                .resolve_row(area, &real_groups, &real, p.hash, r.row)
                .unwrap_or_else(|| panic!("row {:08x}:{:02x} failed to resolve to a kept deck swatch", p.hash, r.row));
            let kept = deck.entry_at(area, &real_groups, idx).expect("resolved index is in deck");
            assert_eq!((kept.palette, kept.row), (kp, kr));
            assert!(
                oklab_dist2(kept.mid, r.mid) < max2,
                "row {:08x}:{:02x} resolved to {:08x}:{:02x} outside DECK_DEDUP_DELTA",
                p.hash,
                r.row,
                kp,
                kr
            );
        }
    }
    assert!(total_rows >= 1500, "expected full palette file, got {total_rows} rows");
    assert!(deduped_rows > 0, "expected deduped rows to be exercised");
}

/// Regression: opening the Fur picker on an item whose zone uses a deduped palette row still shows the swatch's
/// real label/info card and enters the swatch grid focused on the canonical kept deck swatch.
#[test]
fn fur_picker_highlights_and_focuses_kept_swatch_for_deduped_row() {
    let Ok(tx) = Text::load_system() else { return };
    const CLEAN_ITEM: u32 = 0x55aa_1234;
    let cat = format!("{CATALOG}55aa1234\tU\tAnimal Suits\tClean Suit\n");
    let pal = format!("{PALETTE}ped_tint_garment_clean\t2451ecaf\t21\td66013\t553c3c\te2bdbd\tcopper\tOrange\t55aa1234\n@zones\t55aa1234\t21\t20\t21\n");
    // Put CLEAN_ITEM on CLEAN_PAL row 0x21 (deduped against VIBRANT_PAL 0x39).
    let pal_dedup = pal.replacen("ped_tint_garment_clean\t2451ecaf\t21\td66013\t553c3c\te2bdbd\tcopper\tOrange\t\n", "", 1);
    let c = Catalog::from_tsv(&cat).unwrap();
    let mut backend = MockBackend::new(Arc::new(c), &[], Gender::Male);
    backend.game_mut().slow = false;
    let mut app = App::new(Box::new(backend), tx, Gender::Male);
    let mut cv = Canvas::new(1920, 1080);
    app.set_fur(vec![APEX_BODY, CLEAN_ITEM]);
    let (table, bad) = PaletteTable::parse(&pal_dedup);
    assert!(bad.is_empty());
    app.set_fur_palettes(table);
    app.set_colourway_lead(Some(Lead::Jason));
    frames(&mut app, &mut cv, 3);
    let tab_pos = app.tab_pos(Tab::Fur);
    click_at(&mut app, &mut cv, tab_pos);
    frames(&mut app, &mut cv, 3);
    app.choose_all_chip();
    frames(&mut app, &mut cv, 3);

    let idx = (0..app.result_count())
        .find(|&i| app.card_items(i).is_some_and(|items| items.contains(&CLEAN_ITEM)))
        .expect("Clean Suit card on Fur tab");
    assert!(app.open_fur_colour_picker(idx));

    // Info card shows the real swatch label ("Orange") rather than falling back to "Row 0x21".
    gfx::trace_text(true);
    frames(&mut app, &mut cv, 1);
    let draws = gfx::take_text_trace();
    gfx::trace_text(false);
    assert!(
        draws.iter().any(|d| d.text.contains("Zone 1 (Main fur): Orange")),
        "expected real swatch label for deduped row 0x21, got {:?}",
        draws.iter().map(|d| d.text.as_str()).collect::<Vec<_>>()
    );

    // Pressing Accept on Zone 0 focuses the canonical kept swatch (VIBRANT_PAL, 0x39) in the deck.
    app.frame(&Input { keys: vec![Key::Accept], pad: true, dt_ms: 16, ..Input::default() }, &mut cv);
    let expected_idx = {
        let groups = app.fur_palettes().deck();
        let all: Vec<_> = groups.iter().flat_map(|(_, v)| v.iter().copied()).collect();
        all.iter().position(|s| (s.palette, s.row) == (VIBRANT_PAL, 0x39)).expect("vibrant orange kept in deck")
    };
    assert_eq!(app.fur_colour_panel().focus(), Focus::Swatch(expected_idx));
}
