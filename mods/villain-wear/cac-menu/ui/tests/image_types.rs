//! Image types and sharing rules (UI-SPEC 4, "Imagery"): every picture is a garment icon, a print artwork, a pattern
//! texture or a solid colour, and is drawn by its type. Only a garment icon may be shared, and only inside a verified
//! mesh/split base; a plain variation never shows a sibling's print or pattern; missing imagery falls back to the
//! variation's own colour or label chip; imagery never changes which exact item id is hovered, tried, kept or saved.
//! Pixel tests on synthetic atlases (pure colours) and on the baked synthetic fixture. Embedded font: these never skip.

use std::path::Path;
use std::sync::Arc;

use cac_core::{BaseTable, Catalog, Gender};
use cac_ui::app::{card_plate, App, Input, CARD_MEDALLION_R, CARD_PLATE_H, THUMB_D};
use cac_ui::canvas::{Canvas, Rect};
use cac_ui::draw::PRINT_BADGE_R;
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;
use cac_ui::thumbs::{encode, Atlas, ImageKind};

// the base-grouping fixture: Leather Jacket + Biker Jacket share the mesh base jacket_leather (one card: 1 Black,
// 2 Brown, 3 Black Leather, 4 Leopard Print); Logo Tee 5 White, 7 Navy (name group); Cargo Pants 0xb Olive,
// 0xc Gray Camo (a `name` row: a name-only group); Slacks 0xd (no imagery at all)
const CATALOG: &str = include_str!("../../core/tests/fixtures/basemesh-catalog.tsv");
const TABLE: &str = include_str!("../../core/tests/fixtures/basemesh.tsv");

const MAGENTA: [u8; 4] = [255, 0, 255, 255]; // garment icon
const CYAN: [u8; 4] = [0, 255, 255, 255]; // print panel
const GREEN: [u8; 4] = [0, 255, 0, 255]; // pattern swatch
const YELLOW: [u8; 4] = [255, 255, 0, 255]; // print chip
const BLUE: [u8; 4] = [0, 0, 255, 255]; // another pattern swatch

fn cell(px: u32, rgba: [u8; 4]) -> Vec<u8> {
    rgba.iter().copied().cycle().take((px * px * 4) as usize).collect()
}

/// Card cells: 0 magenta (garment icon), 1 cyan (print panel). Swatch cells: 0 green, 1 yellow, 2 blue.
fn atlas(index: &str) -> Atlas {
    let bin = encode(16, &[cell(16, MAGENTA), cell(16, CYAN)], 16, &[cell(16, GREEN), cell(16, YELLOW), cell(16, BLUE)]);
    Atlas::parse(&bin, index).unwrap()
}

/// The rules fixture: Black has the garment icon, Brown shares it (verified base), Black Leather has only its colour,
/// Leopard Print has its own print (panel + print chip). Cargo Olive has an icon, Gray Camo claims it as shared
/// although its group is name-only (the UI must refuse that) and has its own pattern. Logo Tee Navy has a pattern.
const RULES: &str = "\
00000001\t0\t-\t101010ff\tgarment-icon\t-\tsrc\tsha\t00000001
00000002\t0\t-\t6a4a2aff\tgarment-icon\t-\tsrc\tsha\t00000001
00000003\t-\t-\t202020ff\t-\t-
00000004\t1\t1\tb08040ff\tprint-artwork\tprint-artwork
00000005\t-\t-\tf0f0f0ff\t-\t-
00000007\t-\t2\t-\t-\tpattern-texture
0000000b\t0\t-\t556b2fff\tgarment-icon\t-
0000000c\t0\t0\t-\tgarment-icon\tpattern-texture\tsrc\tsha\t0000000b
";

struct Rig {
    app: App,
    cv: Canvas,
    mouse: Option<(f32, f32)>,
}

impl Rig {
    fn new(thumbs: Option<Atlas>) -> Rig {
        let mut c = Catalog::from_tsv(CATALOG).unwrap();
        c.set_bases(BaseTable::from_tsv(TABLE).unwrap());
        let backend = {
            let mut b = MockBackend::new(Arc::new(c), &[], Gender::Female);
            b.game_mut().slow = false;
            b
        };
        let mut app = App::new(Box::new(backend), Text::embedded().expect("font"), Gender::Female);
        app.choose_all_chip(); // tabs open on their first chip; this test browses All
        app.set_thumbs(thumbs.map(Arc::new));
        let mut r = Rig { app, cv: Canvas::new(1920, 1080), mouse: None };
        r.idle(100);
        r
    }
    fn idle(&mut self, ms: u32) {
        let mut left = ms;
        while left > 0 {
            let dt = left.min(16);
            self.app.frame(&Input { mouse: self.mouse, dt_ms: dt, ..Input::default() }, &mut self.cv);
            left -= dt;
        }
    }
    fn card_holding(&self, item: u32) -> usize {
        (0..self.app.result_count()).find(|&i| self.app.card_items(i).is_some_and(|v| v.contains(&item))).unwrap_or_else(|| panic!("no card for {item:x}"))
    }
    /// The variation index of `item` on its card.
    fn var(&self, item: u32) -> (usize, usize) {
        let c = self.card_holding(item);
        (c, self.app.card_items(c).unwrap().iter().position(|&i| i == item).unwrap())
    }
    /// Hovers `item`'s chip so the card's plate shows that variation (hovering a chip changes the plate).
    /// Clicks a rail tab (caps live under Headwear since 2026-12-10).
    fn tab(&mut self, t: cac_ui::app::Tab) {
        self.mouse = Some(self.app.tab_pos(t));
        self.app.frame(&Input { mouse: self.mouse, click: true, dt_ms: 16, ..Input::default() }, &mut self.cv);
        self.idle(100);
    }
    fn show(&mut self, item: u32) -> usize {
        let (c, v) = self.var(item);
        self.mouse = Some(self.app.card_chip_pos(c, v).unwrap_or_else(|| panic!("chip of {item:x} laid out")));
        self.idle(40);
        c
    }
    fn px(&self, x: f32, y: f32) -> [u8; 4] {
        let i = ((y as u32 * self.cv.w + x as u32) * 4) as usize;
        [self.cv.px[i], self.cv.px[i + 1], self.cv.px[i + 2], self.cv.px[i + 3]]
    }
    /// The plate in canvas pixels.
    fn plate(&self, card: usize) -> Rect {
        let pic = self.app.card_picture_rect(card).unwrap();
        let k = pic.h / THUMB_D;
        let cr = self.app.card_rect(card).unwrap();
        let inset = card_plate(Rect::new(0.0, 0.0, 100.0, 100.0)).x * k;
        let cy = pic.y + pic.h / 2.0;
        Rect::new(cr.x + inset, cy - CARD_PLATE_H * k / 2.0, cr.w - 2.0 * inset, CARD_PLATE_H * k)
    }
    fn scale(&self, card: usize) -> f32 {
        self.app.card_picture_rect(card).unwrap().h / THUMB_D
    }
    /// The middle of the picture square (a garment icon fills it; a medallion's glyph sits there).
    fn picture_centre(&self, card: usize) -> [u8; 4] {
        let r = self.app.card_picture_rect(card).unwrap();
        self.px(r.x + r.w / 2.0, r.y + r.h / 2.0)
    }
    /// A point on the medallion's fill, away from the glyph.
    fn medallion(&self, card: usize) -> [u8; 4] {
        let r = self.app.card_picture_rect(card).unwrap();
        self.px(r.x + r.w / 2.0 + 0.8 * CARD_MEDALLION_R * self.scale(card), r.y + r.h / 2.0)
    }
    /// A point on the plate away from the picture square and the badge (the print panel shows there).
    fn plate_side(&self, card: usize) -> [u8; 4] {
        let p = self.plate(card);
        self.px(p.x + 0.08 * p.w, p.y + 0.3 * p.h)
    }
    /// The centre of the print panel's badge.
    fn badge(&self, card: usize) -> [u8; 4] {
        let p = self.plate(card);
        let k = self.scale(card);
        self.px(p.x + p.w - (PRINT_BADGE_R + 10.0) * k, p.y + p.h - (PRINT_BADGE_R + 10.0) * k)
    }
    fn chip(&self, item: u32) -> [u8; 4] {
        let (c, v) = self.var(item);
        let (x, y) = self.app.card_chip_pos(c, v).unwrap();
        self.px(x, y)
    }
}

/// Cyan under the panel's dark gradient (any brightness): no red, green and blue high and equal.
fn cyanish(c: [u8; 4]) -> bool {
    c[0] < 30 && c[1] > 150 && (c[1] as i32 - c[2] as i32).abs() < 8
}

fn rgb(c: [u8; 4]) -> [u8; 3] {
    [c[0], c[1], c[2]]
}

fn near(a: [u8; 4], b: [u8; 4], tol: i32) -> bool {
    (0..3).all(|k| (a[k] as i32 - b[k] as i32).abs() <= tol)
}

/// No pixel of the given colours anywhere on the card's plate.
fn plate_free_of(r: &Rig, card: usize, colours: &[[u8; 4]]) -> Result<(), String> {
    let p = r.plate(card);
    for y in (p.y as u32 + 1)..((p.y + p.h) as u32 - 1) {
        for x in (p.x as u32 + 1)..((p.x + p.w) as u32 - 1) {
            let q = r.px(x as f32, y as f32);
            for c in colours {
                if near(q, *c, 24) {
                    return Err(format!("({x},{y}) {q:?} looks like {c:?}"));
                }
            }
        }
    }
    Ok(())
}

#[test]
fn plain_variations_never_inherit_sibling_print_or_pattern_artwork() {
    let mut r = Rig::new(Some(atlas(RULES)));
    // the Leopard Print variation shows its own print: a cyan panel on the plate with its yellow print chip as badge
    let jacket = r.show(4);
    assert!(cyanish(r.plate_side(jacket)), "print panel on the plate: {:?}", r.plate_side(jacket));
    assert_eq!(r.badge(jacket), YELLOW, "the shown variation's exact chip as the badge");
    // its plain siblings: Black (own icon), Brown (the base's shared icon), Black Leather (nothing: its colour)
    for item in [1u32, 2, 3] {
        let c = r.show(item);
        plate_free_of(&r, c, &[CYAN, YELLOW, GREEN, BLUE]).unwrap_or_else(|e| panic!("{item:x}: sibling artwork on the plate: {e}"));
    }
    // and no chip of a plain variation carries artwork: each is its own colour
    r.mouse = None;
    r.idle(40);
    assert_eq!(rgb(r.chip(1)), [0x10, 0x10, 0x10]);
    assert_eq!(rgb(r.chip(2)), [0x6a, 0x4a, 0x2a]);
    assert_eq!(rgb(r.chip(3)), [0x20, 0x20, 0x20]);
    assert_eq!(r.chip(4), YELLOW, "the print's own fabric-crop chip");
    // a card whose only picture is a sibling's print: Logo Tee with a print on Navy; plain White must keep its own
    // colour medallion (a fallback to "any variation's picture" would show the print here)
    let tee_print = RULES.replace("00000007\t-\t2\t-\t-\tpattern-texture", "00000007\t1\t1\t-\tprint-artwork\tprint-artwork");
    let mut r = Rig::new(Some(atlas(&tee_print)));
    let tee = r.show(5);
    plate_free_of(&r, tee, &[CYAN, YELLOW]).unwrap_or_else(|e| panic!("White shows Navy's print: {e}"));
    assert_eq!(rgb(r.medallion(tee)), [0xf0, 0xf0, 0xf0]);
    let tee = r.show(7);
    assert!(cyanish(r.plate_side(tee)), "Navy's own print panel");
}

#[test]
fn exact_variation_ids_determine_their_print_and_pattern_imagery() {
    // the same print row moved from Leopard Print (4) to Black Leather (3): the imagery follows the id, nothing else
    let moved = RULES.replace("00000003\t-\t-\t202020ff\t-\t-", "00000003\t1\t1\t202020ff\tprint-artwork\tprint-artwork").replace("00000004\t1\t1\tb08040ff\tprint-artwork\tprint-artwork", "00000004\t-\t-\tb08040ff\t-\t-");
    for (index, print_on, plain) in [(RULES.to_string(), 4u32, 3u32), (moved, 3, 4)] {
        let mut r = Rig::new(Some(atlas(&index)));
        let c = r.show(print_on);
        assert!(cyanish(r.plate_side(c)), "{print_on:x}: own print panel: {:?}", r.plate_side(c));
        let c = r.show(plain);
        plate_free_of(&r, c, &[CYAN, YELLOW]).unwrap_or_else(|e| panic!("{plain:x}: {e}"));
        r.mouse = None;
        r.idle(40);
        assert_eq!(r.chip(print_on), YELLOW);
        assert_ne!(r.chip(plain), YELLOW);
    }
    // a pattern texture is the medallion and chip fill of exactly its variation (Logo Tee Navy), not of White
    let mut r = Rig::new(Some(atlas(RULES)));
    let tee = r.show(7);
    assert_eq!(r.medallion(tee), BLUE, "Navy's pattern fills its medallion");
    let tee = r.show(5);
    assert_eq!(rgb(r.medallion(tee)), [0xf0, 0xf0, 0xf0], "White keeps its own colour");
    r.mouse = None;
    r.idle(40);
    assert_eq!(r.chip(7), BLUE);
    assert_eq!(rgb(r.chip(5)), [0xf0, 0xf0, 0xf0]);
    // the atlas agrees: the kinds per exact id
    let a = atlas(RULES);
    assert_eq!(a.chip_kind(4), Some(ImageKind::PrintArtwork));
    assert_eq!(a.chip_kind(7), Some(ImageKind::PatternTexture));
    assert_eq!(a.chip_kind(5), Some(ImageKind::SolidColour));
    assert_eq!(a.chip_kind(0xd), None);
}

#[test]
fn shared_garment_icons_apply_only_inside_verified_mesh_or_split_bases() {
    let mut r = Rig::new(Some(atlas(RULES)));
    // jacket_leather is a mesh base: Brown shows the garment icon Black's row shared with it
    let jacket = r.show(2);
    assert_eq!(r.picture_centre(jacket), MAGENTA, "shared garment icon inside the mesh base");
    let jacket = r.show(1);
    assert_eq!(r.picture_centre(jacket), MAGENTA, "own garment icon");
    // Cargo Pants is a name-only group: Olive's own icon shows, Gray Camo's row claiming it is refused, so Gray Camo
    // shows its own pattern medallion
    let cargo = r.show(0xb);
    assert_eq!(r.picture_centre(cargo), MAGENTA);
    let cargo = r.show(0xc);
    plate_free_of(&r, cargo, &[MAGENTA]).unwrap_or_else(|e| panic!("name-only group shared an icon: {e}"));
    assert_eq!(r.medallion(cargo), GREEN, "its own pattern fills the medallion");
    // the same through the atlas API
    let a = atlas(RULES);
    assert!(a.card_for(&[0xb, 0xc], 1, false).is_none(), "name-only group");
    assert!(a.card_for(&[0xb, 0xc], 1, true).is_some(), "the same row inside a verified base");
    assert!(a.card_for(&[0xc], 0, true).is_none(), "the source item must be on the card");
    assert!(a.card_for(&[1, 2, 3, 4], 1, true).is_some());
}

#[test]
fn missing_imagery_falls_back_to_the_variations_own_chip() {
    let mut with = Rig::new(Some(atlas(RULES)));
    let mut without = Rig::new(None);
    // Black Leather has only its colour: the medallion is that colour, the plate holds no picture
    let c = with.show(3);
    assert_eq!(rgb(with.medallion(c)), [0x20, 0x20, 0x20]);
    // Slacks has no row at all: its card is drawn exactly as without an atlas
    let slacks = with.card_holding(0xd);
    with.mouse = None;
    with.idle(40);
    without.idle(40);
    let p = with.plate(slacks);
    for y in (p.y as u32)..((p.y + p.h) as u32) {
        for x in (p.x as u32)..((p.x + p.w) as u32) {
            assert_eq!(with.px(x as f32, y as f32), without.px(x as f32, y as f32), "slacks plate at ({x},{y})");
        }
    }
    // a print row whose source is another item is refused at load: the browser then loads nothing and keeps its
    // fallbacks (the DLL logs the line)
    let bin = encode(16, &[cell(16, MAGENTA)], 16, &[]);
    assert!(Atlas::parse(&bin, "00000003\t0\t-\t-\tprint-artwork\t-\tsrc\tsha\t00000004\n").is_err());
}

// Search, hover, try-on, keep and save with this imagery keep the exact ids: tests/grouping.rs runs its selection tests
// with and without a typed atlas (`Rig::imaged`).

// ---- the baked synthetic fixture (tools/thumbs/make_fixture.py + bake.py): the same rules through the real baker

/// The fixture ids (from 0x1000 in garment order, as in screenshots.rs): Leather Biker Jacket 0x1000..0x1005 and
/// Moto Jacket 0x1006..0x1007 share the mesh base jacket_biker; Logo Tee 0x1019..; Trucker Cap 0x1046, 0x1047 is a
/// name-only group.
fn fixture_rig() -> Rig {
    let mut tsv = String::new();
    // a subset of the variations, so every chip of the jacket card is laid out (no "+N" pill)
    let rows: [(&str, &str, u32, &str); 9] = [
        ("Jackets & Coats", "Leather Biker Jacket", 0x1000, "Black"),
        ("Jackets & Coats", "Leather Biker Jacket", 0x1001, "Brown"),
        ("Jackets & Coats", "Leather Biker Jacket", 0x1004, "Black Leather"),
        ("Jackets & Coats", "Moto Jacket", 0x1006, "Black & Gold"),
        ("Jackets & Coats", "Moto Jacket", 0x1007, "Burgundy"),
        ("T-Shirts & Tops", "Logo Tee", 0x1019, "White"),
        ("T-Shirts & Tops", "Logo Tee", 0x101f, "Cream"),
        ("Hats & Caps", "Trucker Cap", 0x1046, "Red & White"),
        ("Hats & Caps", "Trucker Cap", 0x1047, "Navy"),
    ];
    for (cat, name, id, v) in rows {
        tsv.push_str(&format!("{id:08x}\tU\t{cat}\t{name}\t{v}\tkerosene\n"));
    }
    let mut table = String::new();
    for id in 0x1000..=0x1007u32 {
        table.push_str(&format!("{id:08x}\tjacket_biker\tmesh\t\n"));
    }
    table.push_str("00001046\tn1234abcd\tname\t\n00001047\tn1234abcd\tname\t\n");
    let mut c = Catalog::from_tsv(&tsv).unwrap();
    c.set_bases(BaseTable::from_tsv(&table).unwrap());
    let backend = {
        let mut b = MockBackend::new(Arc::new(c), &[], Gender::Female);
        b.game_mut().slow = false;
        b
    };
    let atlas = Atlas::load_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/thumbs")).expect("fixture");
    let mut app = App::new(Box::new(backend), Text::embedded().expect("font"), Gender::Female);
    app.choose_all_chip(); // tabs open on their first chip; this test browses All
    app.set_thumbs(Some(Arc::new(atlas)));
    let mut r = Rig { app, cv: Canvas::new(2560, 1440), mouse: None };
    r.idle(100);
    r
}

#[test]
fn the_baked_fixture_follows_the_rules() {
    let a = Atlas::load_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/thumbs")).unwrap();
    // one base (biker + moto): Black's icon is shared with every plain sibling, never a print or a pattern
    for item in [0x1001u32, 0x1002, 0x1003, 0x1004, 0x1007] {
        let p = a.picture(item).unwrap();
        assert_eq!((p.kind, p.shared_from), (ImageKind::GarmentIcon, Some(0x1000)), "{item:x}");
        assert!(a.swatch(item).is_none(), "{item:x}: no swatch cell of a sibling");
        assert_eq!(a.chip_kind(item), Some(ImageKind::SolidColour), "{item:x}");
    }
    assert_eq!(a.picture(0x1006).unwrap().kind, ImageKind::PrintArtwork);
    assert_eq!(a.chip_kind(0x1005), Some(ImageKind::PatternTexture));
    // Logo Tee: only Cream has the print; the plain colours have no picture and no swatch cell
    assert_eq!(a.picture(0x101f).unwrap().kind, ImageKind::PrintArtwork);
    for item in 0x1019..0x101fu32 {
        assert!(a.picture(item).is_none() && a.swatch(item).is_none(), "{item:x}");
    }
    // Trucker Cap is a name-only group: Navy does not get Red & White's icon
    assert!(a.picture(0x1046).is_some() && a.picture(0x1047).is_none());

    // drawn: the moto Black & Gold shows its print panel; Burgundy (plain, same base) the garment icon
    let mut r = fixture_rig();
    let jacket = r.card_holding(0x1006);
    let icon_card = {
        let c = r.show(0x1000);
        r.picture_centre(c)
    };
    let mut checked = 0;
    for item in [0x1001u32, 0x1004, 0x1007] {
        let (card, v) = r.var(item);
        if r.app.card_chip_pos(card, v).is_none() {
            continue; // behind the "+N" pill
        }
        checked += 1;
        let c = r.show(item);
        assert_eq!(c, jacket);
        // (the icon's soft centre lets the plate's tint, which follows the variation's colour, through by a level)
        assert!(near(r.picture_centre(c), icon_card, 4), "{item:x}: the base's garment icon, not the print: {:?} vs {icon_card:?}", r.picture_centre(c));
    }
    assert!(checked >= 3, "plain siblings checked: {checked}");
    let c = r.show(0x1006);
    assert!(!near(r.picture_centre(c), icon_card, 30), "the print panel replaces the icon");
    // the cream Logo Tee's print stays on Cream: White's plate is its colour medallion
    let tee = r.show(0x1019);
    assert_eq!(rgb(r.medallion(tee)), [0xF2, 0xF2, 0xEE]);
    r.tab(cac_ui::app::Tab::Headwear);
    let cap = r.show(0x1047);
    assert_eq!(rgb(r.medallion(cap)), [0x20, 0x2A, 0x4A], "Navy cap: its colour, not the other cap's icon");
}
