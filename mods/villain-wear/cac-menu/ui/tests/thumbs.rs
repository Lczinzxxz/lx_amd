//! Item imagery (UI-SPEC 4, "Imagery"): the atlas loader's bounds, lookups by exact item id, the browser's fallback to
//! category glyphs and procedural chips, and `Canvas::blit`. Embedded font: these never skip.

use std::path::Path;
use std::sync::Arc;

use cac_core::{Catalog, Gender};
use cac_ui::app::{App, Input};
use cac_ui::canvas::{Canvas, Color, Rect};
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;
use cac_ui::thumbs::{encode, Atlas, AtlasError, ImageKind, Picture, Plate, MAX_CELLS};

fn cell(px: u32, rgba: [u8; 4]) -> Vec<u8> {
    rgba.iter().copied().cycle().take((px * px * 4) as usize).collect()
}

/// Two card cells (magenta, cyan) of 8 px and three swatch cells (green, blue, yellow) of 8 px.
fn small() -> Vec<u8> {
    encode(8, &[cell(8, [255, 0, 255, 255]), cell(8, [0, 255, 255, 255])], 8, &[cell(8, [0, 255, 0, 255]), cell(8, [0, 0, 255, 255]), cell(8, [255, 255, 0, 255])])
}

fn e(line: usize, what: &'static str) -> AtlasError {
    AtlasError { line, what }
}

// ---- loader bounds

#[test]
fn a_good_atlas_loads_and_rows_name_cells() {
    let a = Atlas::parse(&small(), "# comment\n00001000\t0\t1\t-\tgarment-icon\tpattern-texture\tttpf:v:1 icon\tsha\n00001001\t-\t2\t-\t-\tpattern-texture\n0x1002\t1\t-\t-\tgarment-icon\n").unwrap();
    assert_eq!(a.len(), 3);
    assert_eq!(a.cell_counts(), (2, 3));
    assert_eq!(a.card(0x1000).unwrap().rgba[..4], [255, 0, 255, 255]);
    assert_eq!(a.swatch(0x1000).unwrap().rgba[..4], [0, 0, 255, 255]);
    assert!(a.card(0x1001).is_none());
    assert_eq!(a.swatch(0x1001).unwrap().rgba[..4], [255, 255, 0, 255]);
    assert_eq!(a.card(0x1002).unwrap().rgba[..4], [0, 255, 255, 255]);
    assert!(a.swatch(0x1002).is_none());
}

#[test]
fn the_atlas_header_is_checked() {
    let good = small();
    assert_eq!(Atlas::parse(b"", "").unwrap_err(), e(0, "not a thumbs atlas"));
    let mut bad = good.clone();
    bad[0] = b'X';
    assert_eq!(Atlas::parse(&bad, "").unwrap_err(), e(0, "not a thumbs atlas"));
    // a short body, a long body
    assert_eq!(Atlas::parse(&good[..good.len() - 1], "").unwrap_err(), e(0, "atlas length does not match its header"));
    let mut long = good.clone();
    long.push(0);
    assert_eq!(Atlas::parse(&long, "").unwrap_err(), e(0, "atlas length does not match its header"));
    // cell sizes and counts out of range
    for (at, v, what) in [(8usize, 4u32, "cell size out of range"), (16, 257, "cell size out of range"), (12, MAX_CELLS + 1, "too many cells"), (20, u32::MAX, "too many cells")] {
        let mut b = good.clone();
        b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        assert_eq!(Atlas::parse(&b, "").unwrap_err(), e(0, what), "field at {at} = {v}");
    }
    // a header that claims more cells than the file holds
    let mut b = good.clone();
    b[12..16].copy_from_slice(&MAX_CELLS.to_le_bytes());
    assert_eq!(Atlas::parse(&b, "").unwrap_err(), e(0, "atlas length does not match its header"));
    // zero cells is a valid (empty) atlas
    let empty = encode(16, &[], 16, &[]);
    assert!(Atlas::parse(&empty, "").unwrap().is_empty());
}

#[test]
fn index_rows_are_checked() {
    let b = small();
    assert_eq!(Atlas::parse(&b, "zz\t0\t0\n").unwrap_err(), e(1, "bad item hash"));
    assert_eq!(Atlas::parse(&b, "\n123456789\t0\t0\n").unwrap_err(), e(2, "bad item hash"));
    assert_eq!(Atlas::parse(&b, "+1\t0\t0\n").unwrap_err(), e(1, "bad item hash"));
    assert_eq!(Atlas::parse(&b, "1\t0\n").unwrap_err(), e(1, "fewer than 3 fields"));
    assert_eq!(Atlas::parse(&b, "1\t2\t0\n").unwrap_err(), e(1, "cell number past the atlas"));
    assert_eq!(Atlas::parse(&b, "1\t0\t3\n").unwrap_err(), e(1, "cell number past the atlas"));
    assert_eq!(Atlas::parse(&b, "1\t-1\t0\n").unwrap_err(), e(1, "bad cell number"));
    assert_eq!(Atlas::parse(&b, "1\t99999999999\t0\n").unwrap_err(), e(1, "bad cell number"));
    let long = format!("1\t0\t0\t{}\n", "x".repeat(5000));
    assert_eq!(Atlas::parse(&b, &long).unwrap_err(), e(1, "line too long"));
    // a repeated id keeps its first row; CRLF and a BOM are fine
    let a = Atlas::parse(&b, "\u{feff}1\t0\t-\t-\tgarment-icon\r\n1\t1\t0\t-\tgarment-icon\tpattern-texture\r\n").unwrap();
    assert_eq!(a.len(), 1);
    assert_eq!(a.card(1).unwrap().rgba[..4], [255, 0, 255, 255]);
    assert!(a.swatch(1).is_none());
    // image types: every cell needs one, of a kind allowed for that cell; an untyped (old) index is refused
    assert_eq!(Atlas::parse(&b, "1\t0\t-\n").unwrap_err(), e(1, "cell without an image type"));
    assert_eq!(Atlas::parse(&b, "1\t-\t0\t-\t-\n").unwrap_err(), e(1, "cell without an image type"));
    assert_eq!(Atlas::parse(&b, "1\t0\t-\t-\tpattern-texture\n").unwrap_err(), e(1, "image type not allowed for this cell"));
    assert_eq!(Atlas::parse(&b, "1\t-\t0\t-\t-\tgarment-icon\n").unwrap_err(), e(1, "image type not allowed for this cell"));
    assert_eq!(Atlas::parse(&b, "1\t-\t0\t-\t-\tsolid-colour\n").unwrap_err(), e(1, "image type not allowed for this cell"));
    assert_eq!(Atlas::parse(&b, "1\t0\t-\t-\ticon\n").unwrap_err(), e(1, "untyped index (baked before image types): re-bake it"));
    assert_eq!(Atlas::parse(&b, "1\t-\t-\t-\tgarment-icon\n").unwrap_err(), e(1, "image type without a cell"));
    assert_eq!(Atlas::parse(&b, "1\t0\t-\t-\tttpf:v:1 icon\tsha\t00000001\n").unwrap_err(), e(1, "untyped index (baked before image types): re-bake it"));
    // card_from: only a garment icon may come from another item
    assert_eq!(Atlas::parse(&b, "1\t0\t-\t-\tprint-artwork\t-\tsrc\tsha\t00000002\n").unwrap_err(), e(1, "only a garment icon may come from another item"));
    assert_eq!(Atlas::parse(&b, "1\t0\t-\t-\tgarment-icon\t-\tsrc\tsha\tzz\n").unwrap_err(), e(1, "bad item hash"));
    let a = Atlas::parse(&b, "1\t0\t-\t-\tgarment-icon\t-\tsrc\tsha\t00000002\n2\t1\t-\t-\tprint-artwork\t-\tsrc\tsha\t00000002\n").unwrap();
    assert_eq!(a.picture(1).unwrap().shared_from, Some(2));
    assert_eq!(a.picture(2).unwrap().shared_from, None, "card_from naming the item itself is its own");
}

#[test]
fn garbage_never_panics() {
    // every prefix of a good atlas and a spread of corrupted bytes: errors, never a panic or a huge allocation
    let good = small();
    for n in 0..good.len() {
        assert!(Atlas::parse(&good[..n], "1\t0\t0\t-\tgarment-icon\tpattern-texture\n").is_err());
    }
    let mut seed = 0x9E37_79B9u32;
    for _ in 0..2000 {
        let mut b = good.clone();
        for _ in 0..4 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let i = (seed as usize >> 8) % 24;
            b[i] = (seed >> 24) as u8;
        }
        let _ = Atlas::parse(&b, "1\t0\t0\t-\tgarment-icon\tpattern-texture\n2\t1\t2\t-\tprint-artwork\tprint-artwork\n");
    }
}

#[test]
fn missing_or_oversized_files_load_nothing() {
    let dir = std::env::temp_dir().join(format!("vw-thumbs-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    assert!(Atlas::load_dir(&dir).unwrap_err().contains("thumbs-atlas.bin"));
    std::fs::write(dir.join("thumbs-atlas.bin"), small()).unwrap();
    assert!(Atlas::load_dir(&dir).unwrap_err().contains("thumbs-index.tsv"));
    std::fs::write(dir.join("thumbs-index.tsv"), "1\t9\t0\n").unwrap();
    assert_eq!(Atlas::load_dir(&dir).unwrap_err(), "thumbs-index.tsv line 1: cell number past the atlas");
    std::fs::write(dir.join("thumbs-index.tsv"), [0xffu8, 0xfe, b'\n']).unwrap();
    assert!(Atlas::load_dir(&dir).unwrap_err().contains("not UTF-8"));
    std::fs::write(dir.join("thumbs-index.tsv"), "1\t1\t0\t-\tgarment-icon\tpattern-texture\n").unwrap();
    assert_eq!(Atlas::load_dir(&dir).unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_baked_fixture_loads() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/thumbs");
    let a = Atlas::load_dir(&dir).expect("fixture atlas (tools/thumbs/make_fixture.py + bake.py)");
    assert!(a.len() >= 20);
    // the biker jacket Black (0x1000) has its own garment icon and a game colour, no swatch cell
    let c = a.picture(0x1000).unwrap();
    assert_eq!((c.kind, c.shared_from, c.verified), (ImageKind::GarmentIcon, None, true));
    // (the fixture is format 2 now: rectangular card cells, about 4:5; a shared icon is never verified)
    assert!(a.is_format2() && c.img.h > c.img.w);
    assert!(!a.picture(0x1001).unwrap().verified);
    assert!(a.swatch(0x1000).is_none());
    assert_eq!(a.colour(0x1000), Some(Color::rgb(0x1A1A1C)));
    // its Leopard Print (0x1005) has its own pattern texture, a disc (corners transparent)
    let s = a.swatch(0x1005).unwrap();
    assert_eq!(a.chip_kind(0x1005), Some(ImageKind::PatternTexture));
    assert_eq!(s.rgba[3], 0, "swatch corner is outside the disc");
    let mid = ((s.h / 2 * s.w + s.w / 2) * 4) as usize;
    assert_eq!(s.rgba[mid + 3], 255);
    // the Moto Jacket Black & Gold (0x1006) has its own print; Burgundy (0x1007) shares the base's garment icon
    assert_eq!(a.picture(0x1006).unwrap().kind, ImageKind::PrintArtwork);
    assert_eq!(a.chip_kind(0x1006), Some(ImageKind::PrintArtwork));
    let m = a.picture(0x1007).unwrap();
    assert_eq!((m.kind, m.shared_from), (ImageKind::GarmentIcon, Some(0x1000)));
    assert!(a.swatch(0x1007).is_none());
    // the row with a dangling ref (0xfffffff0) baked nothing
    assert!(a.card(0xffff_fff0).is_none() && a.swatch(0xffff_fff0).is_none());
    // category art for two categories; the dangling third was skipped
    assert_eq!(a.category_count(), 2);
    assert!(a.category("Hats & Caps").is_some() && a.category("Bags").is_some() && a.category("Glasses").is_none());
}

#[test]
fn colours_and_category_rows_are_checked() {
    let b = small();
    let a = Atlas::parse(&b, "cat:Hats & Caps\t1\t-\t-\t-\t-\tttpf:v:1 category-icon\n1\t-\t-\t212121ff\t-\t-\tsrc\n2\t-\t-\t-\n3\t0\t0\t-\tgarment-icon\tpattern-texture\n").unwrap();
    assert_eq!(a.colour(1), Some(Color::rgb(0x212121)));
    assert_eq!(a.colour(2), None);
    assert_eq!(a.colour(3), None);
    assert_eq!(a.category("Hats & Caps").unwrap().rgba[..4], [0, 255, 255, 255]);
    assert!(a.category("Hats").is_none());
    assert!(a.card(1).is_none(), "a colour row has no picture");
    // a translucent game colour is drawn opaque
    assert_eq!(Atlas::parse(&b, "1\t-\t-\t21212100\n").unwrap().colour(1), Some(Color::rgb(0x212121)));
    assert_eq!(Atlas::parse(&b, "1\t-\t-\t2121\n").unwrap_err(), e(1, "bad colour"));
    assert_eq!(Atlas::parse(&b, "1\t-\t-\t+1212121\n").unwrap_err(), e(1, "bad colour"));
    assert_eq!(Atlas::parse(&b, "cat:\t0\t-\n").unwrap_err(), e(1, "bad category name"));
    assert_eq!(Atlas::parse(&b, &format!("cat:{}\t0\t-\n", "x".repeat(129))).unwrap_err(), e(1, "bad category name"));
    assert_eq!(Atlas::parse(&b, "cat:Bags\t-\t-\n").unwrap_err(), e(1, "category row without a card cell"));
    assert_eq!(Atlas::parse(&b, "cat:Bags\t2\t-\n").unwrap_err(), e(1, "cell number past the atlas"));
    // category art alone is not an empty atlas
    assert!(!Atlas::parse(&b, "cat:Bags\t0\t-\n").unwrap().is_empty());
}

// ---- lookups by exact id

#[test]
fn lookups_are_by_exact_item_id() {
    let a = Atlas::parse(&small(), "00001000\t0\t0\t-\tgarment-icon\tpattern-texture\n").unwrap();
    assert!(a.card(0x1000).is_some());
    for near in [0x0fff, 0x1001, 0x10000, 0x0100, 0] {
        assert!(a.card(near).is_none() && a.swatch(near).is_none(), "{near:x}");
    }
}

#[test]
fn a_card_shows_only_the_shown_variations_own_picture() {
    let a = Atlas::parse(&small(), "10\t0\t-\t-\tgarment-icon\n12\t1\t-\t-\tprint-artwork\n").unwrap();
    let px = |i: Option<Picture>| i.map(|i| (i.img.rgba[0..4].to_vec(), i.kind));
    assert_eq!(px(a.card_for(&[0x10, 0x11, 0x12], 2, false)), Some((vec![0, 255, 255, 255], ImageKind::PrintArtwork)), "the shown variation's own");
    assert_eq!(px(a.card_for(&[0x10, 0x11, 0x12], 0, false)), Some((vec![255, 0, 255, 255], ImageKind::GarmentIcon)));
    assert!(a.card_for(&[0x10, 0x11, 0x12], 1, true).is_none(), "never a sibling's picture");
    assert!(a.card_for(&[0x10, 0x11, 0x12], 9, true).is_none(), "an index past the card is safe");
    assert!(a.card_for(&[0x11, 0x13], 0, true).is_none());
    assert!(a.card_for(&[], 0, true).is_none());
    assert!(matches!(a.plate_for(&[0x10, 0x11, 0x12], 1, true), Plate::Medallion));
    assert!(matches!(a.plate_for(&[0x10, 0x11, 0x12], 2, false), Plate::Print(_)));
    assert!(matches!(a.plate_for(&[0x10, 0x11, 0x12], 0, false), Plate::Icon(_)));
}

// ---- blit

fn at(cv: &Canvas, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * cv.w + x) * 4) as usize;
    [cv.px[i], cv.px[i + 1], cv.px[i + 2], cv.px[i + 3]]
}

#[test]
fn blit_copies_one_to_one_exactly() {
    let src: Vec<u8> = (0..4 * 4).flat_map(|k| [k as u8 * 10, 200 - k as u8 * 5, 7, 255]).collect();
    let mut cv = Canvas::new(10, 10);
    cv.clear(Color::rgb(0));
    cv.blit(&src, 4, 4, Rect::new(3.0, 2.0, 4.0, 4.0), Color::rgb(0xFFFFFF));
    for y in 0..4 {
        for x in 0..4 {
            let k = (y * 4 + x) as u8;
            assert_eq!(at(&cv, 3 + x, 2 + y), [k * 10, 200 - k * 5, 7, 255], "({x},{y})");
        }
    }
    assert_eq!(at(&cv, 2, 2), [0, 0, 0, 255]);
    assert_eq!(at(&cv, 7, 5), [0, 0, 0, 255]);
    assert_eq!(at(&cv, 3, 6), [0, 0, 0, 255]);
}

#[test]
fn blit_scales_tints_fades_and_keeps_transparency() {
    // a 2x2 source scaled to 8x8: the quadrants keep their colours away from the seams
    let src = [255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 0];
    let mut cv = Canvas::new(8, 8);
    cv.clear(Color::rgb(0x000000));
    cv.blit(&src, 2, 2, Rect::new(0.0, 0.0, 8.0, 8.0), Color::rgb(0xFFFFFF));
    assert_eq!(at(&cv, 0, 0), [255, 0, 0, 255]);
    assert_eq!(at(&cv, 7, 0), [0, 255, 0, 255]);
    assert_eq!(at(&cv, 0, 7), [0, 0, 255, 255]);
    assert_eq!(at(&cv, 7, 7), [0, 0, 0, 255], "a transparent texel leaves the canvas as it was");
    // premultiplied filtering: the seam between red and transparent does not go white
    let p = at(&cv, 3, 7);
    assert!(p[1] < 40 && p[0] < 140, "no white fringe from the transparent texel: {p:?}");
    // tint multiplies; tint alpha fades
    let white = [255u8; 4 * 4];
    let mut cv = Canvas::new(2, 1);
    cv.clear(Color::rgb(0x000000));
    cv.blit(&white, 2, 2, Rect::new(0.0, 0.0, 1.0, 1.0), Color::rgb(0x804020));
    cv.blit(&white, 2, 2, Rect::new(1.0, 0.0, 1.0, 1.0), Color::rgb(0xFFFFFF).faded(0.5));
    assert_eq!(at(&cv, 0, 0), [0x80, 0x40, 0x20, 255]);
    let f = at(&cv, 1, 0);
    assert!((126..=129).contains(&f[0]) && f[0] == f[1] && f[1] == f[2], "half-faded white on black: {f:?}");
}

#[test]
fn blit_respects_the_clip_and_ignores_bad_input() {
    let red = cell(4, [255, 0, 0, 255]);
    let mut cv = Canvas::new(8, 8);
    cv.clear(Color::rgb(0x000000));
    cv.set_clip(Rect::new(2.0, 2.0, 2.0, 2.0));
    cv.blit(&red, 4, 4, Rect::new(0.0, 0.0, 8.0, 8.0), Color::rgb(0xFFFFFF));
    cv.reset_clip();
    let reds = (0..8).flat_map(|y| (0..8).map(move |x| (x, y))).filter(|&(x, y)| at(&cv, x, y)[0] == 255).count();
    assert_eq!(reds, 4);
    assert_eq!(at(&cv, 2, 2), [255, 0, 0, 255]);
    let before = cv.px.clone();
    for (data, w, h, r) in [
        (&red[..10], 4, 4, Rect::new(0.0, 0.0, 8.0, 8.0)),
        (&red[..], 0, 4, Rect::new(0.0, 0.0, 8.0, 8.0)),
        (&red[..], 4, 4, Rect::new(0.0, 0.0, 0.0, 8.0)),
        (&red[..], 4, 4, Rect::new(f32::NAN, 0.0, 8.0, 8.0)),
        (&red[..], 4, 4, Rect::new(0.0, 0.0, f32::INFINITY, 8.0)),
        (&red[..], u32::MAX, u32::MAX, Rect::new(0.0, 0.0, 8.0, 8.0)),
        (&red[..], 4, 4, Rect::new(-100.0, -100.0, 4.0, 4.0)),
    ] {
        cv.blit(data, w, h, r, Color::rgb(0xFFFFFF));
    }
    assert_eq!(cv.px, before);
    // a huge destination is bounded by the canvas
    cv.blit(&red, 4, 4, Rect::new(-1e7, -1e7, 2e7, 2e7), Color::rgb(0xFFFFFF));
    assert_eq!(at(&cv, 0, 0), [255, 0, 0, 255]);
}

#[test]
fn blit_softens_fractional_edges() {
    let red = cell(2, [255, 0, 0, 255]);
    let mut cv = Canvas::new(4, 1);
    cv.clear(Color::rgb(0x000000));
    cv.blit(&red, 2, 2, Rect::new(0.5, 0.0, 2.0, 1.0), Color::rgb(0xFFFFFF));
    assert_eq!(at(&cv, 1, 0)[0], 255);
    assert!((120..=135).contains(&at(&cv, 0, 0)[0]) && (120..=135).contains(&at(&cv, 2, 0)[0]));
    assert_eq!(at(&cv, 3, 0)[0], 0);
}

// ---- the browser: pictures where the atlas has them, glyphs and procedural chips elsewhere

fn rig(atlas: Option<Atlas>) -> (App, Canvas) {
    // three cards in one category: a jacket (2 colours), a shirt (2 colours), a cap (1)
    let tsv = "00001000\tU\tJackets & Coats\tBiker Jacket\tBlack\tkerosene\n00001001\tU\tJackets & Coats\tBiker Jacket\tRed\tkerosene\n\
               00001002\tU\tJackets & Coats\tField Jacket\tOlive\tkerosene\n00001003\tU\tJackets & Coats\tField Jacket\tNavy\tkerosene\n\
               00001004\tU\tJackets & Coats\tRain Jacket\tYellow\tkerosene\n";
    let backend = MockBackend::new(Arc::new(Catalog::from_tsv(tsv).unwrap()), &[], Gender::Female);
    let mut app = App::new(Box::new(backend), Text::embedded().expect("font"), Gender::Female);
    app.set_thumbs(atlas.map(Arc::new));
    let mut cv = Canvas::new(1920, 1080);
    for _ in 0..20 {
        app.frame(&Input { dt_ms: 16, ..Input::default() }, &mut cv);
    }
    (app, cv)
}

fn card_named(app: &App, name: &str) -> usize {
    (0..app.result_count()).find(|&i| app.result_name(i) == Some(name)).unwrap()
}

fn picture_px(app: &App, cv: &Canvas, card: usize) -> [u8; 4] {
    // the picture fills a square centred on the card's plate
    let r = app.card_picture_rect(card).unwrap();
    at(cv, (r.x + r.w / 2.0) as u32, (r.y + r.h / 2.0) as u32)
}

fn chip_px(app: &App, cv: &Canvas, card: usize, v: usize) -> [u8; 4] {
    let (x, y) = app.card_chip_pos(card, v).unwrap();
    at(cv, x as u32, y as u32)
}

#[test]
fn cards_show_atlas_pictures_and_swatches_by_exact_id() {
    // a garment icon (magenta) for the biker jacket's Red (0x1001) only; pattern swatches: green for 0x1000, blue for
    // 0x1003. The biker jacket has no mesh/split base here, so Red's icon is Red's alone.
    let atlas = Atlas::parse(&small(), "00001001\t0\t-\t-\tgarment-icon\n00001000\t-\t0\t-\t-\tpattern-texture\n00001003\t-\t1\t-\t-\tpattern-texture\n").unwrap();
    let (app, cv) = rig(Some(atlas));
    let biker = card_named(&app, "Biker Jacket");
    let field = card_named(&app, "Field Jacket");
    let rain = card_named(&app, "Rain Jacket");
    let medallion_edge = |app: &App, cv: &Canvas, card: usize| {
        let pr = app.card_picture_rect(card).unwrap();
        let k = pr.h / cac_ui::app::THUMB_D;
        at(cv, (pr.x + pr.w / 2.0 + 0.8 * cac_ui::app::CARD_MEDALLION_R * k) as u32, (pr.y + pr.h / 2.0) as u32)
    };
    // the biker jacket shows Black (selected), which has no picture of its own: its medallion shows its own green
    // pattern swatch, never Red's picture
    assert_ne!(picture_px(&app, &cv, biker), [255, 0, 255, 255]);
    assert_eq!(medallion_edge(&app, &cv, biker), [0, 255, 0, 255]);
    // swatches by exact id: Black is green, Red has none (procedural red chip), Field Navy is blue, Field Olive procedural
    assert_eq!(chip_px(&app, &cv, biker, 0), [0, 255, 0, 255]);
    // the field jacket has no picture: its plate's medallion shows the selected variation (Olive), like its chip
    assert_eq!(medallion_edge(&app, &cv, field), chip_px(&app, &cv, field, 0), "medallion shows the selected variation");
    let red = chip_px(&app, &cv, biker, 1);
    assert!(red[0] > 150 && red[1] < 90, "procedural red chip: {red:?}");
    assert_eq!(chip_px(&app, &cv, field, 1), [0, 0, 255, 255]);
    assert_ne!(chip_px(&app, &cv, field, 0), [0, 255, 0, 255]);
    // no imagery for the rain jacket: its plate (medallion and glyph), exactly as without an atlas
    let (app0, cv0) = rig(None);
    let r = app.card_picture_rect(rain).unwrap();
    for y in (r.y as u32)..((r.y + r.h) as u32) {
        for x in (r.x as u32)..((r.x + r.w) as u32) {
            assert_eq!(at(&cv, x, y), at(&cv0, x, y), "card {rain} plate at ({x},{y})");
        }
    }
    assert_eq!(app0.card_rect(biker), app.card_rect(biker), "imagery does not move the layout");
}

#[test]
fn game_colours_colour_chips_and_category_art_replaces_the_glyph() {
    // the biker jacket Black (0x1000) gets the game colour 212121; Rain Jacket (0x1004) a yellow; category art for
    // Jackets & Coats is the cyan cell
    let atlas = Atlas::parse(&small(), "cat:Jackets & Coats\t1\t-\n00001000\t-\t-\t212121ff\t-\t-\n00001004\t-\t-\tE0C000FF\n").unwrap();
    let (app, cv) = rig(Some(atlas));
    let biker = card_named(&app, "Biker Jacket");
    let rain = card_named(&app, "Rain Jacket");
    assert_eq!(chip_px(&app, &cv, biker, 0), [0x21, 0x21, 0x21, 255]);
    let red = chip_px(&app, &cv, biker, 1);
    assert!(red[0] > 150 && red[1] < 90, "no game colour: the label's red: {red:?}");
    // the category art is tinted with the glyph's ink (light on the dark Black medallion, dark on the yellow one) and
    // drawn where the glyph was, on every card
    let (app0, cv0) = rig(None);
    for (c, light_ink) in [(biker, true), (rain, false)] {
        let r = app.card_picture_rect(c).unwrap();
        let (x, y) = ((r.x + r.w / 2.0) as u32, (r.y + r.h / 2.0) as u32);
        let p = at(&cv, x, y);
        assert_eq!(p[0], 0, "cyan art times the ink has no red: {p:?}");
        assert_eq!(p[1] > 100 && p[2] > 100, light_ink, "ink on card {c}: {p:?}");
        assert_ne!(p, at(&cv0, x, y));
    }
    let _ = app0;
}

#[test]
fn an_atlas_for_other_items_changes_nothing() {
    let atlas = Atlas::parse(&small(), "00002000\t0\t0\t112233ff\tgarment-icon\tpattern-texture\n00000100\t1\t1\t-\tprint-artwork\tprint-artwork\ncat:Hats & Caps\t0\t-\n").unwrap();
    let (_, cv1) = rig(Some(atlas));
    let (_, cv0) = rig(None);
    assert!(cv1.px == cv0.px, "an atlas without rows for these ids draws the same pixels as none");
    // an empty atlas is dropped
    let (app, _) = rig(Some(Atlas::parse(&small(), "").unwrap()));
    let _ = app;
}
