//! Host-rendered screenshots of the scrolling studio screens (Character, Body, Face, Looks) at UI scales 1.0, 1.25 and
//! 1.6, for reviewing the layout fix by eye. Mock backend, embedded font: no game, GPU or Wine involved.
//! Ignored by default; run with
//!   cargo test --release -p cac-ui --test screenshots -- --ignored
//! Writes PNGs to `<temp_dir>/villain-wear-shots`.
//! The layout rules themselves are asserted by `layout_scales.rs`; this file only writes PNGs.
//! `clothing_browser_at_review_scales` adds the clothing browser (grouped cards, variation chips, the strip, search across
//! variations, pad paging) on a catalog with real-world labels and a small base table.

use std::sync::Arc;

use cac_core::{BaseTable, Catalog, Gender};
use cac_ui::app::{App, Input, Key, Tab};
use cac_ui::backend::{Controls, FrameWork, HookState, WardrobeMode};
use cac_ui::canvas::Canvas;
use cac_ui::mock::{MockBackend, MockControls};
use cac_ui::text::Text;
use cac_ui::thumbs::Atlas;

const SIZES: [(u32, u32); 3] = [(1280, 720), (1920, 1080), (2560, 1440)];
const SCALES: [f32; 3] = [1.0, 1.25, 1.6];

fn catalog_tsv() -> String {
    let mut s = String::new();
    let mut id = 1;
    for (cat, n) in [("Hats & Caps", 40), ("Jackets & Coats", 14), ("Shoes", 12), ("Hairstyles", 30), ("Hair Color", 18), ("Tattoos", 20), ("Makeup", 9)] {
        for i in 0..n {
            s.push_str(&format!("{id}\tU\t{cat}\t{cat} {i:02}\n"));
            id += 1;
        }
    }
    s
}

/// `worst`: the tallest Character screen (hook refusal banner, commit card, frame work on), as in `layout_scales.rs`.
fn controls(worst: bool) -> MockControls {
    let mut c = MockControls::new();
    if worst {
        c.state = Controls {
            mod_on: true,
            look: 14,
            look_count: 15,
            wardrobe: WardrobeMode::Auto,
            saved_pieces: 7,
            commit: c.state.commit.clone(),
            hooks: HookState::Refused { reason: "a patch site is already in use by another tool".into(), other_tool: true },
            frame_work: FrameWork::On,
        };
    }
    c
}

struct Rig {
    app: App,
    cv: Canvas,
    mouse: Option<(f32, f32)>,
}

impl Rig {
    fn new(w: u32, h: u32, ui_scale: f32, worst: bool) -> Rig {
        let catalog = Arc::new(Catalog::from_tsv(&catalog_tsv()).unwrap());
        let backend = MockBackend::new(catalog, &[6, 50, 120], Gender::Female).with_controls(Box::new(controls(worst)));
        let mut app = App::new(Box::new(backend), Text::embedded().expect("font"), Gender::Female);
        app.choose_all_chip(); // tabs open on their first chip; this test browses All
        app.ui_scale = ui_scale;
        // Experiment 4 runs with studio_ui = on, which shows the Models / Studio entry row
        app.set_studio_entry_enabled(true);
        let mut r = Rig { app, cv: Canvas::new(w, h), mouse: None };
        r.settle();
        r
    }
    fn step(&mut self, f: impl FnOnce(&mut Input)) {
        let mut i = Input { mouse: self.mouse, dt_ms: 250, ..Input::default() };
        f(&mut i);
        self.app.frame(&i, &mut self.cv);
    }
    fn settle(&mut self) {
        for _ in 0..6 {
            self.step(|_| {});
        }
    }
    fn scale(&self) -> f32 {
        self.app.fit(self.cv.w, self.cv.h).0
    }
    fn goto(&mut self, t: Tab) {
        self.mouse = Some(self.app.tab_pos(t));
        self.settle();
        self.step(|i| i.click = true);
        self.mouse = None;
        self.settle();
        assert_eq!(self.app.tab, t);
    }
    /// Scrolls the grid (wheel over the panel) until card `idx` is wholly inside it, then lets the pointer go.
    fn reveal(&mut self, idx: usize) {
        for _ in 0..60 {
            let g = self.app.geo().grid;
            let k = self.scale();
            if self.app.card_rect(idx).is_some_and(|c| c.y >= g.y * k - 0.5 && c.bottom() <= g.bottom() * k + 0.5) {
                break;
            }
            let p = self.app.geo().panel;
            self.mouse = Some(((p.x + p.w / 2.0) * k, (g.y + g.h / 2.0) * k));
            self.step(|i| i.wheel = 0.5);
            self.settle();
        }
        self.mouse = None;
        self.settle();
    }
    fn wheel_to_end(&mut self) {
        let p = self.app.geo().panel;
        self.mouse = Some(((p.x + p.w / 2.0) * self.scale(), (p.y + p.h / 2.0) * self.scale()));
        for _ in 0..4 {
            self.step(|i| i.wheel = 40.0);
        }
        self.mouse = None;
        self.settle();
    }
    fn shot(&self, dir: &str, name: &str) {
        let path = format!("{dir}/{name}.png");
        std::fs::write(&path, cac_ui::png::encode(self.cv.w, self.cv.h, &self.cv.px)).unwrap();
        println!("wrote {path}");
    }
}

fn shots_dir() -> String {
    let dir = std::env::temp_dir().join("villain-wear-shots");
    std::fs::create_dir_all(&dir).unwrap();
    dir.to_string_lossy().into_owned()
}

#[test]
#[ignore = "manual visual review: writes PNGs to temp dir"]
fn page_screens_at_review_scales() {
    let dir = shots_dir();
    for (w, h) in SIZES {
        for s in SCALES {
            let tag = format!("{w}x{h}-s{s:.2}");
            for worst in [false, true] {
                let mut r = Rig::new(w, h, s, worst);
                r.goto(Tab::Character);
                let kind = if worst { "character-worst" } else { "character" };
                r.shot(&dir, &format!("{tag}-{kind}-top"));
                if worst {
                    r.wheel_to_end();
                    r.shot(&dir, &format!("{tag}-{kind}-bottom"));
                }
            }
            let mut r = Rig::new(w, h, s, false);
            for (t, name) in [(Tab::Body, "body"), (Tab::Face, "face"), (Tab::Looks, "looks")] {
                r.goto(t);
                r.shot(&dir, &format!("{tag}-{name}"));
            }
        }
    }
}

/// Garments with the variation labels the real catalogs use (solids, camo, plaid, stripes, two-tone, snakeskin, prints,
/// labels that name no colour), one male-only piece, and a 30-colour hoodie for paging.
fn clothing_tsv() -> (String, String) {
    let garments: [(&str, &str, &[&str]); 17] = [
        ("Jackets & Coats", "Leather Biker Jacket", &["Black", "Brown", "Oxblood", "Tan", "Black Leather", "Leopard Print"]),
        ("Jackets & Coats", "Moto Jacket", &["Black & Gold", "Burgundy"]),
        ("Jackets & Coats", "Bomber Jacket", &["Olive", "Navy", "Black", "Gray Camo", "Leafy Camo", "Forest Camo", "Earthy Digital Camo", "Burgundy"]),
        ("Shirts", "Flannel Shirt", &["Muted Brown Plaid", "Steel Gray Plaid", "Indigo Checkered", "Black & White Checkered", "Red"]),
        ("T-Shirts & Tops", "Breton Tee", &["Black & White Striped", "White & Navy Striped", "Almond & Gray Striped", "Navy"]),
        (
            "T-Shirts & Tops",
            "Logo Tee",
            &["White", "Black", "Light Gray Heather Melange", "Bright Teal", "Light Pink", "Vibrant Red", "Cream", "Midnight Blue", "Coral", "Fuchsia", "Aquamarine", "Earthy Green", "Light Yellow", "Baby Blue"],
        ),
        ("T-Shirts & Tops", "Wildlife Tee", &["Animals/Mammals/Land", "Animals/Birds/Sky", "Animals/Fish/Water", "Animals/Reptiles/Land"]),
        ("Pants", "Track Pants", &["Black & White", "Red & Black", "Navy & Green", "Black & Gold"]),
        ("Pants", "Cargo Pants", &["Olive", "Khaki", "Black", "Gray Camo"]),
        ("Shoes", "Python Boots", &["Anthracite Snakeskin", "Almond Snakeskin", "Brown Snakeskin", "Black Patent Crocodile"]),
        ("Shirts", "Silk Shirt", &["Black Paisley", "Navy Paisley", "Burgundy Floral", "Tiger Print", "Flames", "White Ditsy Print", "Cow Print"]),
        ("Pants", "Denim Jeans", &["Raw Indigo", "Light Faded Indigo", "Medium Faded Indigo", "Dark Faded Indigo", "Faded Black", "Medium Sand Wash", "Medium Bleach Wash"]),
        ("Hats & Caps", "Knit Beanie", &[""]),
        ("Hats & Caps", "Trucker Cap", &["Red & White", "Navy"]),
        ("Glasses", "Aviator Sunglasses", &["Gold", "Silver", "Black Mono"]),
        (
            "Sweatshirts",
            "Rainbow Hoodie",
            &[
                "Black", "White", "Ivory", "Charcoal", "Silver", "Gold", "Mustard", "Orange", "Coral", "Peach", "Red", "Crimson", "Burgundy", "Pink", "Fuchsia", "Lavender",
                "Purple", "Plum", "Navy", "Cobalt", "Denim", "Turquoise", "Teal", "Mint", "Emerald", "Lime", "Olive", "Khaki", "Tan", "Rust",
            ],
        ),
        ("Bags", "Duffel Bag", &["Black", "Olive Camo"]),
    ];
    let mut s = String::new();
    let mut id = 0x1000u32;
    let mut first_of = std::collections::HashMap::new();
    for (cat, name, vs) in garments {
        first_of.insert(name, id);
        for v in vs {
            s.push_str(&format!("{id:08x}\tU\t{cat}\t{name}\t{v}\tkerosene\n"));
            id += 1;
        }
    }
    s.push_str(&format!("{id:08x}\tM\tHats & Caps\tGents Fedora\tCharcoal\tkerosene\n"));
    // the Moto Jacket shares the biker jacket's base mesh: one card, both names
    let table = format!("{:08x}\tjacket_biker\tmesh\tsolid\n{:08x}\tjacket_biker\tmesh\t\n", first_of["Leather Biker Jacket"], first_of["Moto Jacket"]);
    (s, table)
}

fn clothing_rig_with(w: u32, h: u32, ui_scale: f32, thumbs: Option<Arc<Atlas>>) -> Rig {
    let (tsv, table) = clothing_tsv();
    let mut c = Catalog::from_tsv(&tsv).unwrap();
    c.set_bases(BaseTable::from_tsv(&table).unwrap());
    let backend = MockBackend::new(Arc::new(c), &[], Gender::Female);
    let mut app = App::new(Box::new(backend), Text::embedded().expect("font"), Gender::Female);
    app.choose_all_chip(); // tabs open on their first chip; this test browses All
    app.ui_scale = ui_scale;
    app.set_thumbs(thumbs);
    let mut r = Rig { app, cv: Canvas::new(w, h), mouse: None };
    r.settle();
    r
}

fn card_named(r: &Rig, name: &str) -> usize {
    (0..r.app.result_count()).find(|&i| r.app.result_name(i) == Some(name)).unwrap_or_else(|| panic!("no card {name}"))
}

#[test]
#[ignore = "manual visual review: writes PNGs to temp dir"]
fn clothing_browser_at_review_scales() {
    let dir = shots_dir();
    clothing_shots(&dir, "clothing", None);
}

/// The same scenes with item imagery from the synthetic fixture atlas (`tests/fixtures/thumbs`).
/// Cards without a picture and chips without a swatch keep their glyphs and procedural chips.
#[test]
#[ignore = "manual visual review: writes PNGs to temp dir"]
fn clothing_imagery_at_review_scales() {
    let dir = shots_dir();
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/thumbs");
    let atlas = Atlas::load_dir(&src).unwrap_or_else(|e| panic!("{}: {e}", src.display()));
    clothing_shots(&dir, "imagery-fixture", Some(Arc::new(atlas)));
}

fn clothing_shots(dir: &str, kind: &str, thumbs: Option<Arc<Atlas>>) {
    for (w, h) in SIZES {
        for s in SCALES {
            let tag = format!("{w}x{h}-s{s:.2}");
            // the grid as it opens
            let mut r = clothing_rig_with(w, h, s, thumbs.clone());
            r.shot(dir, &format!("{tag}-{kind}-grid"));
            // the pointer on the biker jacket's fourth chip: its strip, its label, its try-on
            let c = card_named(&r, "Leather Biker Jacket");
            if let Some(p) = r.app.card_chip_pos(c, 3).or_else(|| r.app.card_pos(c)) {
                r.mouse = Some(p);
                r.settle();
                r.shot(dir, &format!("{tag}-{kind}-chip-hover"));
            }
            // a card of prints, clicked open: its variations under its row, patterns as large tiles
            let mut r = clothing_rig_with(w, h, s, thumbs.clone());
            r.step(|i| i.keys.push(Key::Search));
            r.step(|i| i.typed = "silk".into());
            r.step(|i| i.keys.push(Key::Accept));
            r.mouse = r.app.card_pos(0);
            r.settle();
            r.step(|i| i.click = true); // a click opens the card's variations under its row
            r.settle();
            r.shot(dir, &format!("{tag}-{kind}-prints-strip"));
            // search across variations: "leopard" finds the jacket with that variation selected
            let mut r = clothing_rig_with(w, h, s, thumbs.clone());
            r.step(|i| i.keys.push(Key::Search));
            r.step(|i| i.typed = "leopard".into());
            r.step(|i| i.keys.push(Key::Accept));
            r.mouse = r.app.card_pos(0);
            r.settle();
            r.step(|i| i.click = true);
            r.settle();
            r.shot(dir, &format!("{tag}-{kind}-search-leopard"));
            // controller: the 30-colour hoodie's strip, opened with A, focus on its 22nd colour
            let mut r = clothing_rig_with(w, h, s, thumbs.clone());
            let c = card_named(&r, "Rainbow Hoodie");
            for _ in 0..c {
                r.step(|i| {
                    i.pad = true;
                    i.keys.push(Key::Right)
                });
            }
            r.step(|i| {
                i.pad = true;
                i.keys.push(Key::Accept)
            });
            for _ in 0..21 {
                r.step(|i| {
                    i.pad = true;
                    i.keys.push(Key::Right)
                });
            }
            r.settle();
            r.shot(dir, &format!("{tag}-{kind}-pad-strip"));
        }
    }
}

/// Screens: Hair and Details, the narrowest supported window (1024x768, also at ui_scale 1.5 where the stage is
/// narrowest), an empty search, and a scrolled grid (the fades above and below), plus the clothing grid at 1024x768.
#[test]
#[ignore = "manual visual review: writes PNGs to temp dir"]
fn review_gaps_at_review_scales() {
    let dir = shots_dir();
    for (w, h, s) in [(1024, 768, 1.0), (1024, 768, 1.5), (1920, 1080, 1.0)] {
        let tag = format!("{w}x{h}-s{s:.2}");
        let mut r = Rig::new(w, h, s, false);
        for (t, name) in [(Tab::Hair, "hair"), (Tab::Tattoos, "tattoos"), (Tab::Body, "body")] {
            r.goto(t);
            r.shot(&dir, &format!("{tag}-{name}"));
        }
        let mut r = clothing_rig_with(w, h, s, None);
        r.shot(&dir, &format!("{tag}-clothing-grid"));
        r.wheel_to_end();
        r.step(|i| i.wheel = -3.0);
        r.settle();
        r.shot(&dir, &format!("{tag}-clothing-scrolled"));
        let mut r = clothing_rig_with(w, h, s, None);
        r.step(|i| i.keys.push(Key::Search));
        r.step(|i| i.typed = "zzzz".into());
        r.step(|i| i.keys.push(Key::Accept));
        r.settle();
        r.shot(&dir, &format!("{tag}-clothing-empty-search"));
    }
}

/// The review matrix (owner, 2026-12-09): Clothing (grid, strip open by click, strip by controller), Hair and Details
/// at 1920x1080, 1280x720 and 1024x768, each at ui_scale 1.0, 1.25 and 1.6. Hair and Details use named colours,
/// styles and tattoos so their swatches and cards read as in the game.
#[test]
#[ignore = "manual visual review: writes PNGs to temp dir"]
fn review_matrix_at_owner_sizes() {
    let dir = shots_dir();
    let (mut tsv, table) = clothing_tsv();
    let mut id = 0x3000u32;
    let mut add = |cat: &str, name: &str, vs: &[&str]| {
        for v in vs {
            tsv.push_str(&format!("{id:08x}\tU\t{cat}\t{name}\t{v}\tkerosene\n"));
            id += 1;
        }
    };
    add("Hairstyles", "Bob", &["", "Wavy", "Sleek"]);
    add("Hairstyles", "Braided Crown", &[""]);
    add("Hairstyles", "Buzz Cut", &["Neon Pink Brain", "Plain"]);
    add("Hairstyles", "Long Curls", &[""]);
    add("Hair Color", "Hair Color", &["Jet Black", "Off Black", "Dark Brown", "Auburn", "Copper", "Ash Blonde", "Platinum", "Pastel Pink"]);
    add("Makeup", "Lipstick", &["Classic Red", "Nude", "Berry", "Coral"]);
    add("Makeup", "Eyeliner", &["Black", "Navy"]);
    add("Tattoos", "Rose", &["Black & Gray", "Color"]);
    add("Tattoos", "Skull Sleeve", &[""]);
    add("Tattoos", "Koi", &["Color"]);
    add("Piercings", "Nose Ring", &["Gold", "Silver"]);
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/thumbs");
    let atlas = Arc::new(Atlas::load_dir(&fixture).unwrap_or_else(|e| panic!("{}: {e}", fixture.display())));
    for (w, h) in [(1920, 1080), (1280, 720), (1024, 768)] {
        for s in [1.0, 1.25, 1.6] {
            let tag = format!("{w}x{h}-s{s:.2}");
            let rig = || {
                let mut c = Catalog::from_tsv(&tsv).unwrap();
                c.set_bases(BaseTable::from_tsv(&table).unwrap());
                let backend = MockBackend::new(Arc::new(c), &[], Gender::Female);
                let mut app = App::new(Box::new(backend), Text::embedded().expect("font"), Gender::Female);
                app.choose_all_chip(); // tabs open on their first chip; this test browses All
                app.ui_scale = s;
                // the SYNTHETIC fixture atlas: garment icons, renders (verified and not), prints, patterns, colours
                app.set_thumbs(Some(atlas.clone()));
                let mut r = Rig { app, cv: Canvas::new(w, h), mouse: None };
                r.settle();
                r
            };
            let mut r = rig();
            r.shot(&dir, &format!("{tag}-clothing-grid"));
            // the biker jacket clicked open (scrolled into view first), the pointer on its leopard tile
            let c = card_named(&r, "Leather Biker Jacket");
            r.reveal(c);
            r.mouse = r.app.card_pos(c);
            r.settle();
            r.step(|i| i.click = true);
            r.settle();
            if let Some(p) = r.app.swatch_pos(r.app.strip_counts().1.saturating_sub(1)) {
                r.mouse = Some(p);
                r.settle();
            }
            r.shot(&dir, &format!("{tag}-clothing-strip"));
            // controller: A on the flannel shirt, then right twice inside its strip
            let mut r = rig();
            let c = card_named(&r, "Flannel Shirt");
            for _ in 0..c {
                r.step(|i| {
                    i.pad = true;
                    i.keys.push(Key::Right)
                });
            }
            for k in [Key::Accept, Key::Right, Key::Right] {
                r.step(|i| {
                    i.pad = true;
                    i.keys.push(k)
                });
            }
            r.settle();
            r.shot(&dir, &format!("{tag}-clothing-pad-strip"));
            for (t, name) in [(Tab::Hair, "hair"), (Tab::Tattoos, "tattoos")] {
                let mut r = rig();
                r.goto(t);
                r.shot(&dir, &format!("{tag}-{name}"));
            }
        }
    }
}

/// The compact-UI review (owner 12-11: "Make the UI slightly more compact"): clothing grid, an open strip, Hair and the
/// Character page at 1280x720, 1920x1080, 2560x1440, 3840x2160 and the ultrawides 3440x1440 / 2560x1080 (default
/// ui_scale), on the fixture atlas. `SHOTS_DIR` = findings/DE-compact-ui/<before|after>.
#[test]
#[ignore = "manual visual review: writes PNGs to temp dir"]
fn compact_review_at_owner_sizes() {
    let dir = shots_dir();
    let (tsv, table) = clothing_tsv();
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/thumbs");
    let atlas = Arc::new(Atlas::load_dir(&fixture).unwrap_or_else(|e| panic!("{}: {e}", fixture.display())));
    for (w, h) in [(1280, 720), (1920, 1080), (2560, 1440), (3840, 2160), (3440, 1440), (2560, 1080)] {
        let tag = format!("{w}x{h}");
        let rig = || {
            let mut c = Catalog::from_tsv(&tsv).unwrap();
            c.set_bases(BaseTable::from_tsv(&table).unwrap());
            let backend = MockBackend::new(Arc::new(c), &[], Gender::Female);
            let mut app = App::new(Box::new(backend), Text::embedded().expect("font"), Gender::Female);
            app.choose_all_chip(); // tabs open on their first chip; this test browses All
            app.set_thumbs(Some(atlas.clone()));
            // as the DLL runs it (config ui_scale = auto)
            app.ui_scale_auto = true;
            let mut r = Rig { app, cv: Canvas::new(w, h), mouse: None };
            r.settle();
            r
        };
        let mut r = rig();
        r.shot(&dir, &format!("{tag}-clothing-grid"));
        let c = card_named(&r, "Leather Biker Jacket");
        r.reveal(c);
        r.mouse = r.app.card_pos(c);
        r.settle();
        r.step(|i| i.click = true);
        r.settle();
        r.shot(&dir, &format!("{tag}-clothing-strip"));
        let mut r = rig();
        r.goto(Tab::Character);
        r.shot(&dir, &format!("{tag}-character"));
    }
}
