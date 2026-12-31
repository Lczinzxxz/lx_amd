//! Card plate and strip presentation of the imagery types (UI-SPEC 4, "Imagery"; format 2, `tools/thumbs/FORMAT.md`):
//! garment renders fitted aspect-correct, the "approx." mark of unverified pictures, print panels with the variation
//! chip badge, pattern fills (tiled or cropped), pattern tiles in the strip, synchronisation of the card with the
//! variation shown, no borrowing, fallbacks, the format 2 parser and `Canvas::blit`'s box prefilter.
//! Pixel tests on synthetic atlases (pure colours). Embedded font: these never skip.
//! `SHOTS_DIR=<dir> cargo test --release --test plate_visuals -- --ignored` writes screenshots of a pretty atlas.

use std::sync::Arc;

use cac_core::{BaseTable, Catalog, Gender};
use cac_ui::app::{card_plate, App, Input, CARD_PLATE_H, PATTERN_STEP, THUMB_D};
use cac_ui::canvas::{Canvas, Color, Rect};
use cac_ui::draw::PRINT_BADGE_R;
use cac_ui::mock::MockBackend;
use cac_ui::text::Text;
use cac_ui::thumbs::{encode2, encode3, Atlas, AtlasError, ImageKind, Plate};

const CATALOG: &str = include_str!("../../core/tests/fixtures/basemesh-catalog.tsv");
const TABLE: &str = include_str!("../../core/tests/fixtures/basemesh.tsv");

const MAGENTA: [u8; 4] = [255, 0, 255, 255]; // own render, verified
const CYAN: [u8; 4] = [0, 255, 255, 255]; // print panel
const ORANGE: [u8; 4] = [255, 128, 0, 255]; // mesh-only render
const RED: [u8; 4] = [255, 0, 0, 255]; // pattern cell, left half
const BLUE: [u8; 4] = [0, 0, 255, 255]; // pattern cell, right half
const GREEN: [u8; 4] = [0, 255, 0, 255]; // swatch
const YELLOW: [u8; 4] = [255, 255, 0, 255]; // print chip

fn solid(w: u32, h: u32, c: [u8; 4]) -> Vec<u8> {
    c.iter().copied().cycle().take((w * h * 4) as usize).collect()
}

/// A pattern cell: left half `a`, right half `b`.
fn halves(px: u32, a: [u8; 4], b: [u8; 4]) -> Vec<u8> {
    (0..px * px).flat_map(|i| if i % px < px / 2 { a } else { b }).collect()
}

/// Card cells (80x100): 0 magenta, 1 cyan, 2 orange. Swatch cells: 0 green, 1 yellow. Pattern cells (32 px): 0 red|blue,
/// 1 blue|red.
fn atlas(index: &str) -> Atlas {
    let bin = encode2(80, 100, &[solid(80, 100, MAGENTA), solid(80, 100, CYAN), solid(80, 100, ORANGE)], 16, &[solid(16, 16, GREEN), solid(16, 16, YELLOW)], 32, &[halves(32, RED, BLUE), halves(32, BLUE, RED)]);
    Atlas::parse(&bin, index).unwrap()
}

/// A format 2 row from its first 17 columns: the two verification columns (17, 18) follow the presence of cells.
/// `index` with a `card_suspect` reason (column 19) on `item`'s row.
fn suspect(index: &str, item: u32, why: &str) -> String {
    index.lines().map(|l| if l.starts_with(&format!("{item:08x}")) { format!("{l}\t{why}\n") } else { format!("{l}\n") }).collect()
}

fn row(f: [&str; 17]) -> String {
    let sw = if f[2] != "-" || f[14] != "-" { "yes" } else { "-" };
    let col = if f[3] != "-" { "yes" } else { "-" };
    row19([f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7], f[8], f[9], f[10], f[11], f[12], f[13], f[14], f[15], f[16], sw, col])
}

fn row19(f: [&str; 19]) -> String {
    f.join("\t") + "\n"
}

/// The rules fixture (format 2): Black has its own verified render; Brown shares a mesh-only render of it (unverified);
/// Black Leather has only its colour; Leopard Print has its own print on an unverified composition and a print chip.
/// Logo Tee White has a colour, Navy a seamless pattern; Cargo Olive has its own verified icon; Gray Camo claims
/// Olive's mesh-only picture although its group is name-only (refused at draw) and has a cropped pattern.
fn rules(black_verified: &str) -> String {
    let d = "-";
    [
        row(["00000001", "0", d, "101010ff", "garment-render", d, "r", "s", "00000001", d, d, d, black_verified, "mesh-material", d, d, d]),
        row(["00000002", "2", d, "6a4a2aff", "garment-render", d, "r", "s", "00000001", d, d, d, "no", "mesh-only", d, d, d]),
        row(["00000003", d, d, "202020ff", d, d, d, d, d, d, d, d, d, d, d, d, d]),
        row(["00000004", "1", "1", "b08040ff", "print-artwork", "print-artwork", "p", "s", "00000004", "q", "s", d, "no", d, d, d, d]),
        row(["00000005", d, d, "f0f0f0ff", d, d, d, d, d, d, d, d, d, d, d, d, d]),
        row(["00000007", d, "0", d, d, "pattern-texture", d, d, d, "q", "s", d, d, d, "0", "ttpf:v:1 tile 64x64", "s"]),
        row(["0000000b", "0", d, "556b2fff", "garment-icon", d, "i", "s", "0000000b", d, d, d, "yes", d, d, d, d]),
        row(["0000000c", "2", "0", d, "garment-render", "pattern-texture", "r", "s", "0000000b", "q", "s", d, "no", "mesh-only", "1", "ttpf:v:1 crop 0,0,64", "s"]),
    ]
    .concat()
}

struct Rig {
    app: App,
    cv: Canvas,
    mouse: Option<(f32, f32)>,
}

impl Rig {
    fn new(thumbs: Option<Atlas>, w: u32, h: u32) -> Rig {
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
        let mut r = Rig { app, cv: Canvas::new(w, h), mouse: None };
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
    fn click(&mut self) {
        self.app.frame(&Input { mouse: self.mouse, dt_ms: 16, click: true, ..Input::default() }, &mut self.cv);
        self.idle(60);
    }
    fn card_holding(&self, item: u32) -> usize {
        (0..self.app.result_count()).find(|&i| self.app.card_items(i).is_some_and(|v| v.contains(&item))).unwrap_or_else(|| panic!("no card for {item:x}"))
    }
    fn var(&self, item: u32) -> (usize, usize) {
        let c = self.card_holding(item);
        (c, self.app.card_items(c).unwrap().iter().position(|&i| i == item).unwrap())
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
    fn scale(&self, card: usize) -> f32 {
        self.app.card_picture_rect(card).unwrap().h / THUMB_D
    }
    fn plate(&self, card: usize) -> Rect {
        let pic = self.app.card_picture_rect(card).unwrap();
        let k = self.scale(card);
        let cr = self.app.card_rect(card).unwrap();
        let inset = card_plate(Rect::new(0.0, 0.0, 100.0, 100.0)).x * k;
        let cy = pic.y + pic.h / 2.0;
        Rect::new(cr.x + inset, cy - CARD_PLATE_H * k / 2.0, cr.w - 2.0 * inset, CARD_PLATE_H * k)
    }
    /// A pixel at (dx, dy) design units from the picture square's centre.
    fn off(&self, card: usize, dx: f32, dy: f32) -> [u8; 4] {
        let r = self.app.card_picture_rect(card).unwrap();
        let k = self.scale(card);
        self.px(r.x + r.w / 2.0 + dx * k, r.y + r.h / 2.0 + dy * k)
    }
    fn badge(&self, card: usize) -> [u8; 4] {
        let p = self.plate(card);
        let k = self.scale(card);
        self.px(p.x + p.w - (PRINT_BADGE_R + 10.0) * k, p.y + p.h - (PRINT_BADGE_R + 10.0) * k)
    }
    /// The plate's pixels, for comparing two draws.
    fn plate_px(&self, card: usize) -> Vec<[u8; 4]> {
        let p = self.plate(card);
        let mut v = vec![];
        for y in p.y as u32..(p.y + p.h) as u32 {
            for x in p.x as u32..(p.x + p.w) as u32 {
                v.push(self.px(x as f32, y as f32));
            }
        }
        v
    }
    /// Pixels of the plate that differ from `other`'s (same geometry).
    fn plate_diff(&self, other: &Rig, card: usize) -> Vec<(u32, u32)> {
        let p = self.plate(card);
        let w = p.w as u32;
        self.plate_px(card).iter().zip(other.plate_px(card)).enumerate().filter(|(_, (a, b))| *a != b).map(|(i, _)| (i as u32 % w, i as u32 / w)).collect()
    }
}

/// Pure colours under the plate's soft dark gradient: the hue survives, the brightness does not.
fn is_red(c: [u8; 4]) -> bool {
    c[0] > 150 && c[1] < 40 && c[2] < 40
}
fn is_blue(c: [u8; 4]) -> bool {
    c[2] > 150 && c[0] < 40 && c[1] < 40
}
fn is_cyan(c: [u8; 4]) -> bool {
    c[0] < 30 && c[1] > 150 && (c[1] as i32 - c[2] as i32).abs() < 8
}

fn rgb(c: [u8; 4]) -> [u8; 3] {
    [c[0], c[1], c[2]]
}

// ---- the garment render

/// `atlas`, as a format 3 file (QOI card cells, decoded when drawn).
fn atlas3(index: &str) -> Atlas {
    let bin = encode3(80, 100, &[solid(80, 100, MAGENTA), solid(80, 100, CYAN), solid(80, 100, ORANGE)], 16, &[solid(16, 16, GREEN), solid(16, 16, YELLOW)], 32, &[halves(32, RED, BLUE), halves(32, BLUE, RED)]);
    Atlas::parse(&bin, index).unwrap()
}

#[test]
fn a_format_3_render_draws_exactly_like_a_format_2_one() {
    let a3 = atlas3(&rules("yes"));
    assert!(a3.is_format3() && a3.decode_count() == 0);
    let (mut r2, mut r3) = (Rig::new(Some(atlas(&rules("yes"))), 1920, 1080), Rig::new(Some(a3), 1920, 1080));
    for item in [1u32, 2, 4, 0xb] {
        let c = r2.show(item);
        r3.show(item);
        assert!(r2.plate_diff(&r3, c).is_empty(), "{item:x}: the plate differs between formats");
    }
    let c = r3.show(1);
    assert_eq!(r3.off(c, 0.0, 0.0), MAGENTA, "the decoded render is on the plate");
}

#[test]
fn a_render_is_fitted_aspect_correct_and_centred() {
    let mut r = Rig::new(Some(atlas(&rules("yes"))), 1920, 1080);
    let c = r.show(1);
    // the 4:5 cell fills the picture square's height and 4/5 of its width, centred, the backdrop beside it
    let (hw, hh) = (THUMB_D * 0.4, THUMB_D * 0.5);
    assert_eq!(r.off(c, 0.0, 0.0), MAGENTA);
    assert_eq!(r.off(c, hw - 4.0, 0.0), MAGENTA, "inside the width");
    assert_eq!(r.off(c, -hw + 4.0, 0.0), MAGENTA);
    assert_ne!(r.off(c, hw + 4.0, 0.0), MAGENTA, "outside the width: the studio backdrop, not a stretched picture");
    assert_ne!(r.off(c, -hw - 4.0, 0.0), MAGENTA);
    assert_eq!(r.off(c, 0.0, hh - 3.0), MAGENTA, "the full height");
    assert_eq!(r.off(c, 0.0, -hh + 3.0), MAGENTA);
}

#[test]
fn every_unverified_render_gets_the_approx_tag_and_only_a_suspect_one_the_outline_too() {
    // owner 12-10: uncertain renders stay visibly marked as approximations (the tag); `card_suspect` adds the outline
    let plain = atlas(&rules("no"));
    assert!(!plain.picture(1).unwrap().verified && !plain.picture(1).unwrap().suspect && plain.suspect_reason(1).is_none());
    let flagged = suspect(&rules("no"), 1, "mesh looks wrong");
    let sus = atlas(&flagged);
    assert!(sus.picture(1).unwrap().suspect && !sus.picture(1).unwrap().verified);
    assert_eq!(sus.suspect_reason(1), Some("mesh looks wrong"));
    assert!(sus.suspect_reason(2).is_none());
    let mut yes = Rig::new(Some(atlas(&rules("no"))), 1920, 1080);
    let mut no = Rig::new(Some(sus), 1920, 1080);
    let c = yes.show(1);
    no.show(1);
    let diff = yes.plate_diff(&no, c);
    assert!(diff.len() > 100, "the suspect flag changes the plate: {}", diff.len());
    // the picture itself is untouched; the mark is a corner tag and a dotted outline
    assert_eq!(no.off(c, 0.0, 0.0), MAGENTA);
    assert_eq!(no.off(c, 30.0, 40.0), MAGENTA);
    let k = yes.scale(c);
    let inside_picture = diff.iter().filter(|&&(x, y)| (x as f32 - 100.0 * k).abs() < 30.0 * k && (y as f32 - 58.0 * k).abs() < 30.0 * k).count();
    assert_eq!(inside_picture, 0, "no mark over the picture");
    // the ordinary unverified render carries the tag at the plate's top left (against a verified one, which has none)
    let mut ver = Rig::new(Some(atlas(&rules("yes"))), 1920, 1080);
    let cv = ver.show(1);
    assert!(atlas(&rules("yes")).picture(1).unwrap().verified);
    let tagged = yes.plate_diff(&ver, cv);
    let tag = tagged.iter().filter(|&&(x, y)| (x as f32) < 70.0 * k && (y as f32) < 30.0 * k).count();
    assert!(tag > 100, "the approx. tag sits top left on an ordinary unverified render: {tag}");
}

#[test]
fn a_shared_render_is_marked_approximate_and_carries_the_variations_chip() {
    let mut r = Rig::new(Some(atlas(&rules("yes"))), 1920, 1080);
    // Brown shares Black's shape inside the verified mesh base, unverified, and shows its own colour as a badge
    let c = r.show(2);
    let shape = r.off(c, 0.0, 0.0);
    assert!(shape[0] > shape[1] && shape[1] > shape[2] && shape[0] < 255, "the orange shape, tinted by the Brown label: {shape:?}");
    assert_eq!(rgb(r.badge(c)), [0x6a, 0x4a, 0x2a]);
    let mut own = Rig::new(Some(atlas(&rules("yes"))), 1920, 1080);
    own.show(1);
    let marked = |rig: &Rig, c: usize| {
        let p = rig.plate(c);
        let k = rig.scale(c);
        // a pixel of the dotted outline's neighbourhood differs from the plain gradient: compare to a mark-free draw
        rig.px(p.x + 12.0 * k, p.y + 17.0 * k)
    };
    let own_c = own.card_holding(1);
    assert_ne!(marked(&r, c), marked(&own, own_c), "the shared one has the tag, the verified own one has none");
    // the own verified render has no badge: its colour is the picture
    assert_ne!(rgb(own.badge(own_c)), [0x10, 0x10, 0x10], "no badge on a verified material render");
}

// ---- shape-only tint and the persistent note

#[test]
fn shape_tint_follows_one_unambiguous_label_colour_only() {
    use cac_ui::draw::shape_tint;
    let t = |l: &str, g: Option<Color>| shape_tint(l, None, 0, g);
    for l in ["Black Blazer", "Blue Pants", "Black", "Navy"] {
        assert!(t(l, None).is_some(), "{l}");
    }
    // black reads black (darker than mid grey) but keeps a floor against the backdrop; orange stays apart from brown
    let b = t("Black", None).unwrap();
    assert!(b.r > 35 && b.r < 90 && b.g < 90 && b.b < 90, "{b:?}");
    let (o, br) = (t("Orange", None).unwrap(), t("Brown", None).unwrap());
    let d = (o.r as i32 - br.r as i32).abs() + (o.g as i32 - br.g as i32).abs() + (o.b as i32 - br.b as i32).abs();
    assert!(d > 90, "orange {o:?} vs brown {br:?}");
    for l in ["Black & White", "Black / Red", "Leopard Print", "Plaid", "Brocade", "", "Item"] {
        assert!(t(l, None).is_none(), "{l:?} gets no tint");
    }
    // a verified game colour that disagrees with the label cancels the tint; one that agrees keeps it
    assert!(t("Blue Pants", Some(Color::rgb(0xFF2020))).is_none());
    assert!(t("Blue Pants", Some(Color::rgb(0x2030C0))).is_some());
}

#[test]
fn a_shape_render_is_tinted_from_its_label_unless_the_game_colour_disagrees_and_the_badge_stays() {
    let mut r = Rig::new(Some(atlas(&rules("yes"))), 1920, 1080);
    let c = r.show(2);
    assert_ne!(r.off(c, 0.0, 0.0), ORANGE, "tinted from Brown");
    assert_eq!(rgb(r.badge(c)), [0x6a, 0x4a, 0x2a], "the badge stays");
    // the game colour of Brown stored as a strong blue contradicts the label: neutral shape, as baked, badge still there
    let clash = rules("yes").replace("6a4a2aff", "2020ffff");
    let mut r = Rig::new(Some(atlas(&clash)), 1920, 1080);
    let c = r.show(2);
    assert_eq!(r.off(c, 0.0, 0.0), ORANGE);
    assert_eq!(rgb(r.badge(c)), [0x20, 0x20, 0xff]);
    // an own render with its material is never tinted
    let mut r = Rig::new(Some(atlas(&rules("yes"))), 1920, 1080);
    let c = r.show(1);
    assert_eq!(r.off(c, 0.0, 0.0), MAGENTA);
}

#[test]
fn the_render_note_shows_with_renders_and_never_without() {
    use cac_ui::draw::RENDER_NOTE;
    let with = atlas(&rules("yes"));
    assert!(with.has_renders());
    let icons = Atlas::parse(&encode2(8, 10, &[solid(8, 10, MAGENTA)], 8, &[], 8, &[]), &row(["00000001", "0", "-", "-", "garment-icon", "-", "s", "s", "00000001", "-", "-", "-", "yes", "-", "-", "-", "-"])).unwrap();
    assert!(!icons.has_renders());
    for (w, h) in [(1280u32, 720u32), (1024, 768), (1920, 1080)] {
        let (mut a, mut b) = (Rig::new(Some(with.clone()), w, h), Rig::new(Some(icons.clone()), w, h));
        a.mouse = None;
        a.idle(40);
        b.idle(40);
        let g = a.app.geo();
        let k = h as f32 / cac_ui::theme::DESIGN_H * a.app.ui_scale;
        let note = Rect::new(g.grid.x * k, (g.grid.bottom() + 6.0) * k, g.grid.w * k, 20.0 * k);
        assert!(note.bottom() <= h as f32 && g.grid.bottom() + 26.0 <= g.panel.bottom(), "{w}x{h}: inside the panel's margin");
        // the two rigs differ only by the note (same catalog and layout) inside the note's strip
        let differ = (note.y as u32..note.bottom() as u32).flat_map(|y| (note.x as u32..(note.x + note.w) as u32).map(move |x| (x, y))).filter(|&(x, y)| a.px(x as f32, y as f32) != b.px(x as f32, y as f32)).count();
        assert!(differ > 150, "{w}x{h}: the note is drawn ({differ})");
        let blank = Rig::new(None, w, h);
        let same = (note.y as u32..note.bottom() as u32).flat_map(|y| (note.x as u32..(note.x + note.w) as u32).map(move |x| (x, y))).filter(|&(x, y)| b.px(x as f32, y as f32) != blank.px(x as f32, y as f32)).count();
        assert_eq!(same, 0, "{w}x{h}: no note without renders");
        assert!(RENDER_NOTE.contains("approximate"));
    }
}

// ---- prints, patterns, solids

#[test]
fn a_print_is_a_fabric_panel_with_the_chip_badge_never_a_garment_picture() {
    let mut r = Rig::new(Some(atlas(&rules("yes"))), 1920, 1080);
    let c = r.show(4);
    let p = r.plate(c);
    let k = r.scale(c);
    // the panel covers the plate edge to edge (a garment picture would leave backdrop at the sides)
    let side = r.px(p.x + 6.0 * k, p.y + 40.0 * k);
    assert!(side[0] < 30 && side[1] > 150, "cyan fabric at the plate's side: {side:?}");
    assert_eq!(r.badge(c), YELLOW);
    // an unverified composition is marked
    let verified = rules("yes").replace("print-artwork\tprint-artwork\tp\ts\t00000004\tq\ts\t-\tno", "print-artwork\tprint-artwork\tp\ts\t00000004\tq\ts\t-\tyes");
    let mut v = Rig::new(Some(atlas(&verified)), 1920, 1080);
    v.show(4);
    assert!(r.plate_diff(&v, c).len() > 100, "the unverified print panel carries the approx. mark");
}

#[test]
fn a_pattern_variation_fills_the_plate_with_its_own_pattern_tiled_edge_to_edge() {
    let mut r = Rig::new(Some(atlas(&rules("yes"))), 1920, 1080);
    let c = r.show(7);
    let p = r.plate(c);
    let k = r.scale(c);
    let period = (p.h / k * 0.9 * k).round();
    // one period: red then blue; the next period repeats it with no seam
    let y = p.y + 30.0 * k;
    let at = |dx: f32| r.px(p.x + dx, y);
    assert!(is_red(at(period * 0.25)), "{:?}", at(period * 0.25));
    assert!(is_blue(at(period * 0.75)));
    assert!(is_red(at(period * 1.25)), "the seamless tile repeats");
}

#[test]
fn a_cropped_pattern_is_clipped_not_repeated_and_a_name_only_group_shares_no_picture() {
    let mut r = Rig::new(Some(atlas(&rules("yes"))), 1920, 1080);
    // Gray Camo claims Olive's picture (mesh-only, shared) in a name-only group: refused, so its own crop pattern fills
    // the plate: blue on the left half, red on the right (cell 1), spanning the whole plate once
    let c = r.show(0xc);
    let p = r.plate(c);
    let k = r.scale(c);
    let y = p.y + 30.0 * k;
    assert!(is_blue(r.px(p.x + p.w * 0.2, y)));
    assert!(is_red(r.px(p.x + p.w * 0.8, y)));
    assert_ne!(r.off(c, 0.0, 0.0), ORANGE, "no borrowed render");
    // Olive keeps its own verified icon
    let c = r.show(0xb);
    assert_eq!(r.off(c, 0.0, 0.0), MAGENTA);
}

#[test]
fn solids_keep_the_exact_colour_medallion() {
    let mut r = Rig::new(Some(atlas(&rules("yes"))), 1920, 1080);
    let c = r.show(3);
    assert_eq!(rgb(r.off(c, 30.0, 0.0)), [0x20, 0x20, 0x20]);
    let c = r.show(5);
    assert_eq!(rgb(r.off(c, 30.0, 0.0)), [0xf0, 0xf0, 0xf0]);
}

#[test]
fn a_colour_the_baker_marked_unverified_is_never_painted() {
    // Black Leather's stored colour is white (contradicting its label): chip and medallion use the label colour
    let bad = rules("yes").replace("00000003\t-\t-\t202020ff", "00000003\t-\t-\tffffffff").lines().map(|l| if l.starts_with("00000003") { l.rsplitn(2, '\t').last().unwrap().to_string() + "\tno" } else { l.to_string() }).collect::<Vec<_>>().join("\n");
    assert_ne!(bad, rules("yes"));
    let a = atlas(&bad);
    assert!(a.colour_dropped(3) && a.colour(3).is_none());
    let mut r = Rig::new(Some(a), 1920, 1080);
    let mut none = Rig::new(None, 1920, 1080);
    let c = r.show(3);
    none.show(3);
    assert_ne!(rgb(r.off(c, 30.0, 0.0)), [255, 255, 255], "the contradicting stored colour is not painted");
    assert_eq!(r.off(c, 30.0, 0.0), none.off(c, 30.0, 0.0), "the label colour, exactly as without imagery");
    // a verified colour is painted as stored
    assert_eq!(atlas(&rules("yes")).colour(3), Some(Color::rgb(0x202020)));
}

#[test]
fn unverified_pattern_cells_are_marked_and_a_bad_swatch_flag_is_refused() {
    let unverified = rules("yes").replace("ttpf:v:1 tile 64x64\ts\tyes\t-", "ttpf:v:1 tile 64x64\ts\tno\t-");
    assert_ne!(unverified, rules("yes"));
    assert!(!atlas(&unverified).swatch_verified(7));
    let (mut yes, mut no) = (Rig::new(Some(atlas(&rules("yes"))), 1920, 1080), Rig::new(Some(atlas(&unverified)), 1920, 1080));
    let c = yes.show(7);
    no.show(7);
    assert!(yes.plate_diff(&no, c).len() > 100, "the approx. mark on a pattern laid on graphite");
    let b = small2();
    let bad = row19(["00000007", "-", "0", "-", "-", "pattern-texture", "-", "-", "-", "q", "s", "-", "-", "-", "0", "ttpf:v:1 tile 64x64", "s", "-", "-"]);
    assert_eq!(Atlas::parse(&b, &bad).err().unwrap(), e(1, "bad swatch_verified"));
    let bad = row19(["00000007", "-", "-", "ffffffff", "-", "-", "-", "-", "-", "-", "-", "-", "-", "-", "-", "-", "-", "-", "-"]);
    assert_eq!(Atlas::parse(&b, &bad).err().unwrap(), e(1, "bad colour_verified"));
}

#[test]
fn shared_pictures_need_the_source_on_the_same_card_and_a_base() {
    let a = atlas(&rules("yes"));
    // Brown's mesh-only render comes from Black: shown on a card holding both, in a based model only
    assert!(a.card_for(&[1, 2], 1, true).is_some());
    assert!(a.card_for(&[1, 2], 1, false).is_none(), "no base: shares nothing");
    assert!(a.card_for(&[2, 3], 0, true).is_none(), "the source item is on another card");
    assert!(a.card_for(&[1, 2], 0, true).unwrap().verified, "an own verified render needs no base and no sharing");
}

// ---- synchronisation with the variation shown

#[test]
fn the_card_follows_the_strip_swatch_the_pointer_is_on() {
    let mut r = Rig::new(Some(atlas(&rules("yes"))), 1920, 1080);
    let c = r.card_holding(1);
    let cr = r.app.card_rect(c).unwrap();
    // open the strip (a click on the card body), then hover each swatch: the card's plate shows exactly that variation
    r.mouse = Some((cr.x + cr.w / 2.0, cr.y + cr.h * 0.45));
    r.idle(40);
    r.click();
    assert!(r.app.geo_has_strip());
    r.mouse = None;
    r.idle(40);
    let items = r.app.card_items(c).unwrap().to_vec();
    let mut seen = vec![];
    for (v, item) in items.iter().enumerate() {
        r.mouse = Some(r.app.swatch_pos(v).unwrap());
        r.idle(40);
        seen.push((*item, r.off(c, 0.0, 0.0), rgb(r.badge(c))));
    }
    let by = |item: u32| seen.iter().find(|s| s.0 == item).unwrap().clone();
    assert_eq!(by(1).1, MAGENTA, "Black: own render");
    assert!(by(2).1[0] > by(2).1[2] && by(2).1[0] < 255, "Brown: the shared shape, tinted {:?}", by(2).1);
    assert_eq!(by(2).2, [0x6a, 0x4a, 0x2a], "Brown: its own colour badge");
    assert!(is_cyan(by(4).1), "Leopard: its print panel {:?}", by(4).1);
    assert_eq!(by(4).2, [255, 255, 0]);
}

// ---- strip pattern tiles

#[test]
fn strip_pattern_tiles_show_the_dedicated_pattern_cell_large() {
    // the jacket's Leopard Print (a pattern by its label) with its own pattern cell (red | blue)
    let idx = rules("yes").replace("00000004\t1\t1\tb08040ff\tprint-artwork\tprint-artwork\tp\ts\t00000004\tq\ts\t-\tno\t-\t-\t-\t-", "00000004\t-\t0\tb08040ff\t-\tpattern-texture\t-\t-\t-\tq\ts\t-\t-\t-\t0\tttpf:v:1 tile 64x64\ts");
    let mut r = Rig::new(Some(atlas(&idx)), 1280, 720);
    let c = r.card_holding(4);
    let cr = r.app.card_rect(c).unwrap();
    r.mouse = Some((cr.x + cr.w / 2.0, cr.y + cr.h * 0.45));
    r.idle(40);
    r.click();
    assert!(r.app.geo_has_strip());
    r.mouse = None;
    r.idle(60);
    let (laid_out, all) = r.app.strip_counts();
    assert_eq!((laid_out, all), (4, 4));
    let v = r.var(4).1;
    let (x, y) = r.app.swatch_pos(v).unwrap();
    // the tile is a rounded square of the pattern cell (red | blue): both halves are visible, so the pattern reads
    let k = r.cv.h as f32 / cac_ui::theme::DESIGN_H;
    let half = (PATTERN_STEP - 8.0) / 2.0 * k;
    assert_eq!(r.px(x - half * 0.5, y), RED);
    assert_eq!(r.px(x + half * 0.5, y), BLUE);
    // a colour-labelled variation of the same card keeps its round swatch, not a tile
    assert!((PATTERN_STEP - 8.0) * k >= 50.0, "a pattern tile is at least 50 px at 1280x720: {}", (PATTERN_STEP - 8.0) * k);
}

// ---- the parser

fn small2() -> Vec<u8> {
    encode2(8, 10, &[solid(8, 10, MAGENTA), solid(8, 10, CYAN), solid(8, 10, ORANGE)], 8, &[solid(8, 8, GREEN), solid(8, 8, YELLOW)], 8, &[solid(8, 8, RED), solid(8, 8, BLUE)])
}

fn e(line: usize, what: &'static str) -> AtlasError {
    AtlasError { line, what }
}

#[test]
fn format_2_loads_and_exposes_its_columns() {
    let a = Atlas::parse(&small2(), &rules("yes")).unwrap_err_or_ok();
    assert!(a.is_format2());
    let p = a.picture(1).unwrap();
    assert_eq!((p.img.w, p.img.h, p.kind, p.verified, p.mesh_only, p.shared_from), (8, 10, ImageKind::GarmentRender, true, false, None));
    let p = a.picture(2).unwrap();
    assert_eq!((p.verified, p.mesh_only, p.shared_from), (false, true, Some(1)));
    let pt = a.pattern(7).unwrap();
    assert_eq!((pt.img.w, pt.img.h, pt.tile), (8, 8, true));
    assert!(!a.pattern(0xc).unwrap().tile);
    assert!(a.pattern(1).is_none() && a.pattern(5).is_none());
    assert_eq!(a.cell_counts3(), (3, 2, 2));
    assert!(matches!(a.plate_for(&[7], 0, false), Plate::Pattern(_)));
    assert!(matches!(a.plate_for(&[1], 0, false), Plate::Icon(_)));
    assert!(matches!(a.plate_for(&[5], 0, false), Plate::Medallion));
}

trait OkOr {
    fn unwrap_err_or_ok(self) -> Atlas;
}
impl OkOr for Result<Atlas, AtlasError> {
    fn unwrap_err_or_ok(self) -> Atlas {
        self.unwrap_or_else(|e| panic!("{e:?}"))
    }
}

#[test]
fn format_2_rows_are_checked_and_format_1_still_loads() {
    let b = small2();
    let d = "-";
    let ok = |f: [&str; 19]| Atlas::parse(&b, &row19(f));
    fn no(r: Result<Atlas, AtlasError>) -> AtlasError {
        r.err().expect("refused")
    }
    let base = ["00000001", "0", d, d, "garment-render", d, "r", "s", "00000001", d, d, d, "yes", "mesh-material", d, d, d, d, d];
    let with = |k: usize, v: &'static str| {
        let mut f = base;
        f[k] = v;
        f
    };
    assert!(ok(base).is_ok());
    assert_eq!(no(Atlas::parse(&b, "00000001\t0\t-\t-\tgarment-render\n")), e(1, "fewer than 19 fields"));
    assert_eq!(no(ok(with(12, "-"))), e(1, "bad card_verified"));
    assert_eq!(no(ok(with(12, "maybe"))), e(1, "bad card_verified"));
    assert_eq!(no(ok(with(13, "-"))), e(1, "bad card_render"));
    assert_eq!(no(ok(with(13, "textured"))), e(1, "bad card_render"));
    // an icon with a render kind, a card-less row with a verified flag
    assert_eq!(no(ok(with(4, "garment-icon"))), e(1, "bad card_render"));
    let mut nocard = base;
    nocard[1] = d;
    nocard[4] = d;
    nocard[13] = d;
    assert_eq!(no(ok(nocard)), e(1, "bad card_verified"));
    // shared pictures: only a garment icon or a mesh-only render, never verified
    assert_eq!(no(ok(with(8, "00000002"))), e(1, "a shared picture cannot be verified"));
    let mut shared = with(8, "00000002");
    shared[12] = "no";
    assert_eq!(no(ok(shared)), e(1, "only a garment icon or a mesh-only render may come from another item"));
    shared[13] = "mesh-only";
    assert!(ok(shared).is_ok());
    let mut print = with(4, "print-artwork");
    print[13] = d;
    print[8] = "00000002";
    print[12] = "no";
    assert_eq!(no(ok(print)), e(1, "only a garment icon or a mesh-only render may come from another item"));
    // patterns need a pattern-texture swatch, a cell inside the atlas and a tile or crop source
    let mut pat = base;
    pat[1] = d;
    pat[4] = d;
    pat[12] = d;
    pat[13] = d;
    pat[2] = "0";
    pat[5] = "pattern-texture";
    pat[14] = "0";
    pat[15] = "ttpf:v:1 tile 64x64";
    pat[17] = "yes";
    assert!(ok(pat).is_ok());
    let mut bad = pat;
    bad[14] = "2";
    assert_eq!(no(ok(bad)), e(1, "cell number past the atlas"));
    let mut bad = pat;
    bad[15] = "-";
    assert_eq!(no(ok(bad)), e(1, "bad pattern source"));
    let mut bad = pat;
    bad[5] = "print-artwork";
    assert_eq!(no(ok(bad)), e(1, "pattern cell without a pattern texture"));
    // a format 2 header with a wrong length, and garbage never panics
    assert!(Atlas::parse(&b[..b.len() - 1], "").is_err());
    assert!(Atlas::parse(&b[..30], "").is_err());
    // the legacy untyped index is refused whatever its provenance column looks like
    let old = Atlas::parse(&b, "00000001\t0\t-\t-\tsome provenance\tsha\t00000001\t-\t-\t-\t-\t-\t-\t-\t-\t-\t-\t-\t-\n");
    assert_eq!(no(old), e(1, "untyped index (baked before image types): re-bake it"));
    // format 1 (VWTHUMB1, square cells, 9 columns) keeps loading, and is square
    let f1 = cac_ui::thumbs::encode(8, &[solid(8, 8, MAGENTA)], 8, &[]);
    let a = Atlas::parse(&f1, "00000001\t0\t-\t-\tgarment-icon\t-\tsrc\tsha\t00000001\n").unwrap();
    assert!(!a.is_format2());
    let p = a.picture(1).unwrap();
    assert_eq!((p.img.w, p.img.h, p.verified), (8, 8, true));
    // format 1 does not know the render type
    assert!(Atlas::parse(&f1, "00000001\t0\t-\t-\tgarment-render\n").is_err());
}

// ---- blit prefilter

#[test]
fn shrinking_by_more_than_two_averages_instead_of_skipping_texels() {
    // 1-px black and white stripes, 64 wide, shrunk 8x: a skipping filter shows black or white, a prefilter mid grey
    let src: Vec<u8> = (0..64 * 64).flat_map(|i| if (i % 64) % 2 == 0 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }).collect();
    let mut cv = Canvas::new(8, 8);
    cv.clear(Color::rgb(0x400000));
    cv.blit(&src, 64, 64, Rect::new(0.0, 0.0, 8.0, 8.0), Color::rgb(0xFFFFFF));
    for y in 0..8usize {
        for x in 0..8usize {
            let i = (y * 8 + x) * 4;
            assert!((120..=135).contains(&cv.px[i]) && cv.px[i] == cv.px[i + 1], "({x},{y}) {:?}", &cv.px[i..i + 4]);
        }
    }
    // transparent texels do not bleed their colour into the average
    let mut half: Vec<u8> = vec![0; 16 * 16 * 4];
    for i in 0..16 * 16 {
        if i % 16 < 8 {
            half[i * 4..i * 4 + 4].copy_from_slice(&[255, 0, 0, 255]);
        } else {
            half[i * 4..i * 4 + 4].copy_from_slice(&[0, 255, 0, 0]);
        }
    }
    let mut cv = Canvas::new(4, 4);
    cv.clear(Color::rgb(0x000000));
    cv.blit(&half, 16, 16, Rect::new(0.0, 0.0, 4.0, 4.0), Color::rgb(0xFFFFFF));
    let i = (4 * 3 + 3) * 4;
    assert_eq!(cv.px[i..i + 3], [0, 0, 0], "right half is transparent");
    assert_eq!(cv.px[0..3], [255, 0, 0]);
}

// ---- screenshots of a pretty atlas

fn pretty() -> Atlas {
    let (cw, ch) = (80u32, 100u32);
    // a jacket silhouette on a soft studio background
    let garment = |col: [u8; 3]| -> Vec<u8> {
        let mut v = vec![0u8; (cw * ch * 4) as usize];
        for y in 0..ch {
            for x in 0..cw {
                let (fx, fy) = (x as f32 / cw as f32, y as f32 / ch as f32);
                let body = (0.22..0.78).contains(&fx) && (0.12..0.95).contains(&fy);
                let sleeve = (0.04..0.96).contains(&fx) && (0.14..0.7).contains(&fy) && (fx - 0.5).abs() > 0.2 && (fy - 0.14) < (fx - 0.5).abs() * 1.3 + 0.1;
                let neck = (fx - 0.5).abs() < 0.1 && fy < 0.2;
                if (body || sleeve) && !neck {
                    let shade = 1.0 - 0.35 * fy - 0.25 * (fx - 0.3).max(0.0);
                    let i = ((y * cw + x) * 4) as usize;
                    v[i..i + 4].copy_from_slice(&[(col[0] as f32 * shade) as u8, (col[1] as f32 * shade) as u8, (col[2] as f32 * shade) as u8, 255]);
                }
            }
        }
        v
    };
    let plaid = |a: [u8; 3], b: [u8; 3]| -> Vec<u8> {
        (0..64 * 64u32).flat_map(|i| {
            let (x, y) = (i % 64, i / 64);
            let (sx, sy) = ((x % 32) < 12, (y % 32) < 12);
            let c = match (sx, sy) { (true, true) => b.map(|v| v / 2), (true, false) | (false, true) => b, _ => a };
            [c[0], c[1], c[2], 255]
        }).collect()
    };
    let spots = |a: [u8; 3], b: [u8; 3]| -> Vec<u8> {
        (0..64 * 64u32).flat_map(|i| {
            let (x, y) = ((i % 64) as f32, (i / 64) as f32);
            let d = ((x % 32.0 - 16.0).powi(2) + (y % 32.0 - 16.0).powi(2)).sqrt();
            let c = if (d - 9.0).abs() < 3.0 { b } else { a };
            [c[0], c[1], c[2], 255]
        }).collect()
    };
    let disc = |cell: &[u8], px: u32, n: u32| -> Vec<u8> {
        let mut o = vec![0u8; (n * n * 4) as usize];
        for y in 0..n {
            for x in 0..n {
                if ((x as f32 + 0.5 - n as f32 / 2.0).powi(2) + (y as f32 + 0.5 - n as f32 / 2.0).powi(2)).sqrt() < n as f32 / 2.0 {
                    let i = (((y * px / n) * px + x * px / n) * 4) as usize;
                    let j = ((y * n + x) * 4) as usize;
                    o[j..j + 4].copy_from_slice(&cell[i..i + 4]);
                }
            }
        }
        o
    };
    let (p0, p1) = (plaid([0x20, 0x30, 0x60], [0xA0, 0x30, 0x30]), spots([0x70, 0x60, 0x30], [0x20, 0x18, 0x10]));
    let bin = encode2(cw, ch, &[garment([0x30, 0x30, 0x34]), garment([0x80, 0x80, 0x86]), vec![]].into_iter().filter(|v: &Vec<u8>| !v.is_empty()).collect::<Vec<_>>(), 48, &[disc(&p0, 64, 48), disc(&p1, 64, 48)], 64, &[p0, p1]);
    let d = "-";
    let idx = [
        row(["00000001", "0", d, "101010ff", "garment-render", d, "r", "s", "00000001", d, d, d, "yes", "mesh-material", d, d, d]),
        row(["00000002", "1", d, "6a4a2aff", "garment-render", d, "r", "s", "00000001", d, d, d, "no", "mesh-only", d, d, d]),
        row(["00000003", d, d, "202020ff", d, d, d, d, d, d, d, d, d, d, d, d, d]),
        row(["00000004", d, "1", "b08040ff", d, "pattern-texture", d, d, d, "q", "s", d, d, d, "1", "ttpf:v:1 tile 64x64", "s"]),
        row(["00000007", d, "0", d, d, "pattern-texture", d, d, d, "q", "s", d, d, d, "0", "ttpf:v:1 tile 64x64", "s"]),
    ]
    .concat();
    Atlas::parse(&bin, &idx).unwrap()
}

#[test]
#[ignore = "manual visual review: writes plate PNGs to temp dir"]
fn write_plate_screenshots() {
    let dir = std::env::temp_dir().join("villain-wear-plate-shots");
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.to_string_lossy().into_owned();
    for (w, h) in [(1280u32, 720u32), (1920, 1080)] {
        let mut r = Rig::new(Some(pretty()), w, h);
        let save = |r: &Rig, name: &str| std::fs::write(format!("{dir}/{name}-{w}.png"), cac_ui::png::encode(r.cv.w, r.cv.h, &r.cv.px)).unwrap();
        r.mouse = None;
        r.idle(60);
        save(&r, "grid");
        let c = r.card_holding(1);
        let cr = r.app.card_rect(c).unwrap();
        r.mouse = Some((cr.x + cr.w / 2.0, cr.y + cr.h * 0.45));
        r.idle(40);
        r.click();
        r.mouse = None;
        r.idle(60);
        save(&r, "strip");
        let (x, y) = r.app.swatch_pos(1).unwrap();
        r.mouse = Some((x, y));
        r.idle(60);
        save(&r, "strip-hover");
        let _ = Color::rgb(0);
    }
}

#[test]
fn an_opaque_game_icon_fills_the_plate_and_no_light_leaks_past_it() {
    // item 0b's garment icon is a fully opaque cell (like the game's head renders on their own backdrop): it covers the
    // whole plate instead of sitting as a box in it
    let mut r = Rig::new(Some(atlas(&rules("yes"))), 1920, 1080);
    let c = r.show(0xb);
    let p = r.plate(c);
    let k = r.scale(c);
    for (fx, fy) in [(0.08, 0.5), (0.92, 0.5), (0.5, 0.06), (0.5, 0.94), (0.2, 0.2)] {
        assert_eq!(r.px(p.x + p.w * fx, p.y + p.h * fy), MAGENTA, "plate at ({fx}, {fy})");
    }
    // nothing of the plate (light, picture) reaches past it: the card below and beside it are the same with no atlas
    let mut r0 = Rig::new(None, 1920, 1080);
    let c0 = r0.show(0xb);
    assert_eq!(c0, c);
    for (x, y) in [(p.x + p.w / 2.0, p.bottom() + 6.0 * k), (p.x + p.w / 2.0, p.y - 4.0 * k)] {
        assert_eq!(r.px(x, y), r0.px(x, y), "outside the plate at ({x}, {y})");
    }
}

#[test]
fn the_studio_light_behind_a_cut_out_render_stays_inside_the_plate() {
    // a render (cut out: drawn fitted) on the light: the rows just past the plate are untouched by the light
    let mut r = Rig::new(Some(atlas(&rules("yes"))), 1920, 1080);
    let c = r.show(1);
    let p = r.plate(c);
    let k = r.scale(c);
    let mut r0 = Rig::new(None, 1920, 1080);
    r0.show(1);
    for dx in [-0.3, 0.0, 0.3] {
        let x = p.x + p.w * (0.5 + dx);
        assert_eq!(r.px(x, p.bottom() + 6.0 * k), r0.px(x, p.bottom() + 6.0 * k), "below the plate at {x}");
    }
}

#[test]
fn a_shape_tint_falls_back_to_the_item_name_only_when_the_label_names_nothing() {
    use cac_ui::draw::{shape_tint, shape_tint_for};
    // Menyoo items carry the colour in the name, not in a label
    assert_eq!(shape_tint_for("", "Blue Blazer Jacket", None, 0, None), shape_tint("Blue", None, 0, None));
    assert_eq!(shape_tint_for("1", "Orange Blazer Jacket", None, 0, None), shape_tint("Orange", None, 0, None));
    assert!(shape_tint_for("", "Blazer Jacket #03", None, 0, None).is_none(), "no colour anywhere: neutral");
    // a label that names a colour wins over the name; a pattern or two-colour label never falls back
    assert_eq!(shape_tint_for("Red", "Blue Blazer Jacket", None, 0, None), shape_tint("Red", None, 0, None));
    assert!(shape_tint_for("Leopard Print", "Blue Blazer Jacket", None, 0, None).is_none());
    assert!(shape_tint_for("Black & White", "Blue Blazer Jacket", None, 0, None).is_none());
    assert!(shape_tint_for("", "Black & White Blazer", None, 0, None).is_none(), "two colours in the name: neutral");
}
