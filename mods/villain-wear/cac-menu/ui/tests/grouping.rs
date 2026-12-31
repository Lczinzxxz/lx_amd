//! Base-item grouping (UI-SPEC 4): one card per base item with its colours and patterns as variations. Name grouping is
//! the baseline; the base table's `mesh` rows merge across names, `split` rows move an item to its base group, Menyoo
//! numbered names merge only on `mesh` rows, and every variation keeps its exact item id through search, hover, try-on, keep and
//! save, with and without typed item imagery (UI-SPEC 4 "Imagery").
//! Embedded font: these never skip.

use std::sync::Arc;

use cac_core::{BaseTable, Catalog, Gender, Piece, TryOnStatus as S, VariantKind};
use cac_ui::app::{App, Btn, Input, Key, Zone};
use cac_ui::canvas::Canvas;
use cac_ui::mock::MockBackend;
use cac_ui::models::{build, is_pattern_variation, swatch_of, variation_summary, Model, Pattern, Swatch};
use cac_ui::text::Text;
use cac_ui::thumbs::{encode, Atlas};

const CATALOG: &str = include_str!("../../core/tests/fixtures/basemesh-catalog.tsv");
const TABLE: &str = include_str!("../../core/tests/fixtures/basemesh.tsv");

fn catalog(with_table: bool) -> Catalog {
    let mut c = Catalog::from_tsv(CATALOG).unwrap();
    if with_table {
        c.set_bases(BaseTable::from_tsv(TABLE).unwrap());
    }
    c
}

fn card<'a>(ms: &'a [Model], item: u32) -> &'a Model {
    ms.iter().find(|m| m.items.contains(&item)).unwrap_or_else(|| panic!("no card holds {item:x}"))
}

fn all_ids(ms: &[Model]) -> Vec<u32> {
    let mut v: Vec<u32> = ms.iter().flat_map(|m| m.items.iter().copied()).collect();
    v.sort();
    v
}

#[test]
fn without_a_table_items_group_by_name() {
    let ms = build(&catalog(false));
    assert_eq!(card(&ms, 1).items, vec![1, 2]);
    assert_eq!(card(&ms, 3).items, vec![3, 4]);
    // colours first, then patterns: White, Navy, then Black & White Striped
    assert_eq!(card(&ms, 5).items, vec![5, 7, 6], "one Logo Tee for the unisex body");
    assert_eq!(card(&ms, 0xa).items, vec![0xa], "the female Logo Tee is its own card");
    // owner 2026-12-10 "group them by exact meshes": numbered names never merge by noun alone
    assert_eq!(card(&ms, 8).items, vec![8], "numbered names stay apart without mesh evidence");
    assert_eq!(card(&ms, 9).items, vec![9]);
    assert!(ms.iter().all(|m| m.base.is_none()));
    assert_eq!(ms.len(), 8);
}

#[test]
fn mesh_rows_merge_names_and_split_rows_move_items() {
    let ms = build(&catalog(true));
    // Leather Jacket and Biker Jacket share one base mesh: one card, both names' ids, in catalog order
    let j = card(&ms, 1);
    // palette order (owner 12-10): the blacks, then Brown, then the pattern
    assert_eq!(j.items, vec![1, 3, 2, 4]);
    assert_eq!(j.base.as_deref(), Some("jacket_leather"));
    assert_eq!(j.name, "Leather Jacket", "a tie keeps the first name seen");
    assert_eq!(j.variants, vec!["Black", "Black Leather, Biker Jacket", "Brown", "Leopard Print, Biker Jacket"]);
    assert_eq!(j.kinds[0], Some(VariantKind::Solid));
    // the striped tee leaves its name group for its own base
    assert_eq!(card(&ms, 5).items, vec![5, 7]);
    let striped = card(&ms, 6);
    assert_eq!(striped.items, vec![6]);
    assert_eq!(striped.base.as_deref(), Some("tee_striped"));
    assert_eq!(striped.kinds, vec![Some(VariantKind::Pattern)]);
    // a `name` row keeps the name group (and its kind is used)
    let cargo = card(&ms, 0xb);
    assert_eq!(cargo.items, vec![0xb, 0xc]);
    assert!(cargo.base.is_none());
    assert_eq!(cargo.kinds, vec![None, Some(VariantKind::Pattern)]);
    // groups never cross a body
    assert_eq!(card(&ms, 0xa).items, vec![0xa]);
}

#[test]
fn menyoo_numbered_names_merge_only_on_game_mesh_evidence() {
    // the two numbered Bobs share one game mesh: one card (owner, 2026-12-10: "group them by exact meshes")
    let ms = build(&catalog(true));
    assert_eq!(card(&ms, 8).items, vec![8, 9]);
    // a card of numbered names only: its noun, as no other card has it; each label keeps its own number
    assert_eq!(card(&ms, 8).name, "Bob Hairstyle");
    assert_eq!(card(&ms, 8).variants, vec!["#01".to_string(), "#02".to_string()]);
    // without the table they stay two cards (no game-mesh evidence)
    let ms = build(&catalog(false));
    assert_eq!(card(&ms, 8).items, vec![8]);
    assert_eq!(card(&ms, 9).items, vec![9]);
}

#[test]
fn every_id_stays_exactly_once() {
    for with in [false, true] {
        let c = catalog(with);
        let ms = build(&c);
        let mut want: Vec<u32> = c.iter_ids().collect();
        want.sort();
        assert_eq!(all_ids(&ms), want, "with table: {with}");
        for m in &ms {
            assert_eq!(m.items.len(), m.variants.len());
            assert_eq!(m.items.len(), m.kinds.len());
            assert_eq!(m.items.len(), m.hay.len());
        }
    }
}

#[test]
fn disagreeing_mesh_rows_do_not_chain_bases() {
    // a name group whose rows point at two bases: only the rowed items move, the bases stay apart
    let c = "1\tU\tShoes\tRunner\tRed\n2\tU\tShoes\tRunner\tBlue\n3\tU\tShoes\tRunner\tGreen\n4\tU\tShoes\tTrainer\tRed\n5\tU\tShoes\tBoot\tBrown\n";
    let mut cat = Catalog::from_tsv(c).unwrap();
    cat.set_bases(BaseTable::from_tsv("1\tA\tmesh\n2\tB\tmesh\n4\tA\tmesh\n5\tB\tmesh\n").unwrap());
    let ms = build(&cat);
    assert_eq!(card(&ms, 1).items, vec![1, 4]);
    assert_eq!(card(&ms, 2).items, vec![5, 2], "palette order: Brown before Blue");
    assert_eq!(card(&ms, 3).items, vec![3]);
}

#[test]
fn kind_from_the_table_overrides_the_label() {
    let ms = build(&catalog(true));
    let cargo = card(&ms, 0xb);
    assert!(matches!(swatch_of(&cargo.variants[1], cargo.kinds[1], 1), Swatch::Pattern(Pattern::Camo, ..)));
    let j = card(&ms, 1);
    assert_eq!(variation_summary(j), "3 colours, 1 pattern");
    assert_eq!(variation_summary(card(&ms, 0xb)), "1 colour, 1 pattern");
}

// ---- the app: selection, try-on and keep use the exact variation id

struct Rig {
    app: App,
    cv: Canvas,
    mouse: Option<(f32, f32)>,
}

impl Rig {
    /// The grouping fixture with the base table and, if `imagery`, a typed atlas: Leather Jacket Black (1) has a
    /// garment icon that Brown (2) shares (mesh base), Leopard Print (4) its own print, Cargo Gray Camo (0xc) a pattern.
    fn imaged(imagery: bool) -> Rig {
        let mut r = Rig::new(true);
        if imagery {
            let cell = |rgba: [u8; 4]| -> Vec<u8> { rgba.iter().copied().cycle().take(16 * 16 * 4).collect() };
            let bin = encode(16, &[cell([255, 0, 255, 255]), cell([0, 255, 255, 255])], 16, &[cell([0, 255, 0, 255]), cell([255, 255, 0, 255])]);
            let index = "00000001\t0\t-\t101010ff\tgarment-icon\t-\n00000002\t0\t-\t6a4a2aff\tgarment-icon\t-\tsrc\tsha\t00000001\n\
                         00000004\t1\t1\t-\tprint-artwork\tprint-artwork\n0000000c\t-\t0\t-\t-\tpattern-texture\n";
            r.app.set_thumbs(Some(Arc::new(Atlas::parse(&bin, index).unwrap())));
            r.idle(50);
        }
        r
    }
    fn new(with_table: bool) -> Rig {
        let backend = {
            let mut b = MockBackend::new(Arc::new(catalog(with_table)), &[], Gender::Female);
            b.game_mut().slow = false;
            b
        };
        let app = { let mut a = App::new(Box::new(backend), Text::embedded().expect("font"), Gender::Female); a.choose_all_chip(); a };
        let mut r = Rig { app, cv: Canvas::new(1920, 1080), mouse: None };
        r.idle(100);
        r
    }
    fn frames(&mut self, ms: u32, f: impl Fn(&mut Input)) {
        let mut left = ms;
        while left > 0 {
            let dt = left.min(16);
            let mut i = Input { mouse: self.mouse, dt_ms: dt, ..Input::default() };
            f(&mut i);
            self.app.frame(&i, &mut self.cv);
            left -= dt;
        }
    }
    fn idle(&mut self, ms: u32) {
        self.frames(ms, |_| {});
    }
    fn once(&mut self, f: impl Fn(&mut Input)) {
        let mut i = Input { mouse: self.mouse, dt_ms: 16, ..Input::default() };
        f(&mut i);
        self.app.frame(&i, &mut self.cv);
    }
    fn key(&mut self, k: Key) {
        self.once(move |i| {
            i.pad = true;
            i.keys.push(k);
        });
    }
    fn type_search(&mut self, s: &str) {
        self.once(|i| i.keys.push(Key::Search));
        let s = s.to_string();
        self.once(move |i| i.typed = s.clone());
        self.once(|i| i.keys.push(Key::Accept));
        self.idle(50);
    }
    fn status(&self) -> S {
        self.app.status_view().status.clone()
    }
    fn worn(&self) -> Vec<u32> {
        self.app.status_view().committed.outfit.pieces().iter().map(|p| p.item).collect()
    }
    fn card_holding(&self, item: u32) -> usize {
        (0..self.app.result_count()).find(|&i| self.app.card_items(i).is_some_and(|v| v.contains(&item))).unwrap_or_else(|| panic!("no card for {item:x}"))
    }
}

#[test]
fn searching_a_variation_finds_its_card_and_preselects_it() {
    // with and without typed imagery (a print, a shared garment icon, a pattern): the same exact ids
    for imagery in [false, true] {
        let mut r = Rig::imaged(imagery);
        let all = r.app.result_count();
        r.type_search("leopard");
        assert_eq!(r.app.result_count(), 1, "only the jacket has a Leopard Print variation");
        let (v, id, label) = r.app.selected_variant(0).unwrap();
        assert_eq!((v, id), (3, 4));
        assert!(label.starts_with("Leopard Print"));
        // hovering the card tries exactly that variation on (anchor off-card first to clear hover_hold)
        r.mouse = Some(r.app.stage_point());
        r.once(|_| {});
        r.mouse = r.app.card_pos(0);
        r.idle(700);
        assert_eq!(r.status(), S::Previewing(Piece::new(4)));
        // words may match different variations of one card: the jacket has a Brown and a Leopard Print variation
        // (review BC-7: "red blue" must find a card with a Red and a Blue variation)
        r.mouse = None;
        r.once(|i| i.keys.push(Key::Search));
        for _ in 0..7 {
            r.once(|i| i.keys.push(Key::Backspace));
        }
        r.once(|i| i.typed = "brown leopard".into());
        r.idle(50);
        assert_eq!(r.app.result_count(), 1);
        // a word no variation, name or category holds still finds nothing
        for _ in 0..13 {
            r.once(|i| i.keys.push(Key::Backspace));
        }
        r.once(|i| i.typed = "zebra leopard".into());
        r.idle(50);
        assert_eq!(r.app.result_count(), 0);
        for _ in 0..13 {
            r.once(|i| i.keys.push(Key::Backspace));
        }
        r.idle(50);
        assert_eq!(r.app.result_count(), all);
    }
}

#[test]
fn a_category_filter_and_search_match_across_merged_names() {
    // with and without typed imagery (a print, a shared garment icon, a pattern): the same exact ids
    for imagery in [false, true] {
        let mut r = Rig::imaged(imagery);
        r.type_search("biker");
        assert_eq!(r.app.result_count(), 1, "the Biker Jacket variations live on the Leather Jacket card");
        assert_eq!(r.app.result_name(0), Some("Leather Jacket"));
        let (_, id, _) = r.app.selected_variant(0).unwrap();
        assert!(id == 3 || id == 4, "a Biker Jacket variation is preselected, got {id:x}");
    }
}

#[test]
fn hovering_and_clicking_a_card_chip_use_that_exact_id() {
    // with and without typed imagery (a print, a shared garment icon, a pattern): the same exact ids
    for imagery in [false, true] {
        let mut r = Rig::imaged(imagery);
        let c = r.card_holding(1);
        let k = r.app.card_items(c).unwrap().iter().position(|&x| x == 3).unwrap();
        let chip = r.app.card_chip_pos(c, k).expect("chip of item 3 laid out");
        r.mouse = Some(r.app.stage_point());
        r.once(|_| {});
        r.mouse = Some(chip);
        r.idle(700);
        assert_eq!(r.status(), S::Previewing(Piece::new(3)), "the chip tries on its own item id");
        r.once(|i| i.click = true);
        r.idle(800);
        assert!(r.worn().contains(&3), "kept: {:?}", r.worn());
        assert!(!r.worn().contains(&1) && !r.worn().contains(&2) && !r.worn().contains(&4));
        assert_eq!(r.app.selected_variant(c).unwrap().1, 3);
    }
}

#[test]
fn keyboard_and_pad_choose_a_variation_in_the_strip_and_keep_it() {
    // with and without typed imagery (a print, a shared garment icon, a pattern): the same exact ids
    for imagery in [false, true] {
        let mut r = Rig::imaged(imagery);
        let c = r.card_holding(1);
        // walk the focus to the jacket card
        for _ in 0..c {
            r.key(Key::Right);
        }
        assert_eq!(r.app.focus_index(), c);
        r.key(Key::Accept);
        assert_eq!(r.app.zone_now(), Zone::Variants, "A on a card with variations opens its strip");
        assert!(r.app.geo_has_strip());
        // walk to item 3's variation (palette order, owner 12-10)
        let k = r.app.card_items(c).unwrap().iter().position(|&x| x == 3).unwrap();
        for _ in 0..k {
            r.key(Key::Right);
        }
        r.idle(700);
        assert_eq!(r.status(), S::Previewing(Piece::new(3)), "the focused variation is tried on");
        r.key(Key::Accept);
        r.idle(800);
        assert_eq!(r.app.zone_now(), Zone::Grid);
        assert!(r.worn().contains(&3), "{:?}", r.worn());
        // `.` and `,` step the variation of the focused card from the grid
        let items = r.app.card_items(c).unwrap();
        let next = items[(items.iter().position(|&x| x == 3).unwrap() + 1) % items.len()];
        r.key(Key::VarNext);
        r.idle(700);
        assert_eq!(r.status(), S::Previewing(Piece::new(next)));
        // owner 12-17: A on the card only opens the strip on the variation shown; a second A wears it
        r.key(Key::Accept);
        assert_eq!(r.app.zone_now(), Zone::Variants);
        r.idle(800);
        assert!(r.worn().contains(&3) && !r.worn().contains(&next), "the first A wears nothing new: {:?}", r.worn());
        r.key(Key::Accept);
        r.idle(800);
        assert_eq!(r.app.zone_now(), Zone::Grid);
        assert!(r.worn().contains(&next) && !r.worn().contains(&3), "{:?}", r.worn());
    }
}

#[test]
fn a_saved_look_holds_the_exact_variation_id() {
    // with and without typed imagery (a print, a shared garment icon, a pattern): the same exact ids
    for imagery in [false, true] {
        let mut r = Rig::imaged(imagery);
        let c = r.card_holding(1);
        r.mouse = Some(r.app.stage_point());
        r.once(|_| {});
        r.mouse = r.app.card_chip_pos(c, 3);
        r.idle(700);
        r.once(|i| i.click = true);
        r.idle(1500);
        assert!(r.worn().contains(&4));
        r.mouse = r.app.btn_pos(Btn::Save);
        r.idle(50);
        r.once(|i| i.click = true);
        r.idle(50);
        assert_eq!(r.app.saved.len(), 1, "saved");
        let items: Vec<u32> = r.app.saved[0].1.outfit.pieces().iter().map(|p| p.item).collect();
        assert!(items.contains(&4) && !items.iter().any(|i| [1, 2, 3].contains(i)), "{items:?}");
    }
}

#[test]
fn many_variations_page_in_the_strip_and_every_one_is_reachable_by_keys() {
    let mut cat = String::new();
    for i in 1..=40u32 {
        cat.push_str(&format!("{i:x}\tU\tShirts\tRainbow Tee\tColour {i}\n"));
    }
    let backend = {
        let mut b = MockBackend::new(Arc::new(Catalog::from_tsv(&cat).unwrap()), &[], Gender::Female);
        b.game_mut().slow = false;
        b
    };
    let app = { let mut a = App::new(Box::new(backend), Text::embedded().unwrap(), Gender::Female); a.choose_all_chip(); a };
    let mut r = Rig { app, cv: Canvas::new(1280, 720), mouse: None };
    r.idle(100);
    r.key(Key::Accept);
    assert_eq!(r.app.zone_now(), Zone::Variants);
    for _ in 0..39 {
        r.key(Key::Right);
    }
    r.idle(700);
    assert_eq!(r.status(), S::Previewing(Piece::new(40)), "the last variation is reachable");
    assert!(r.app.strip_inside_panel());
    let g = r.app.geo();
    assert!(g.swatches.iter().any(|(v, _)| *v == 39), "the strip pages to the focused variation");
}

#[test]
fn colours_come_before_patterns_on_every_card() {
    // the chips and the strip show two runs: solids, then patterns, each in catalog order; labels and ids move together
    for with_table in [false, true] {
        let ms = build(&catalog(with_table));
        for m in &ms {
            let n = m.solid_count();
            for i in 0..m.items.len() {
                assert_eq!(is_pattern_variation(&m.variants[i], m.kinds[i], i), i >= n, "{} variation {i}", m.name);
            }
            // solids are in palette order (owner 12-10), patterns keep catalog order
            assert!(m.items[n..].windows(2).all(|w| w[0] < w[1]), "{}: catalog order inside the pattern run", m.name);
        }
    }
    let ms = build(&catalog(false));
    let tee = card(&ms, 5);
    assert_eq!(tee.variants, vec!["White", "Navy", "Black & White Striped"]);
    assert_eq!(tee.solid_count(), 2);
    // the strip's sections and the card's count line agree: a two-tone split counts with the colours
    for m in &ms {
        let n = m.items.len();
        if n > 1 {
            let s = m.solid_count();
            let want = match (s, n - s) {
                (s, 0) => format!("{s} colour{}", if s == 1 { "" } else { "s" }),
                (0, p) => format!("{p} pattern{}", if p == 1 { "" } else { "s" }),
                (s, p) => format!("{s} colour{}, {p} pattern{}", if s == 1 { "" } else { "s" }, if p == 1 { "" } else { "s" }),
            };
            let got = variation_summary(m);
            assert!(got == want || got.ends_with("styles") || got.ends_with("variations"), "{}: {got} vs {want}", m.name);
        }
    }
}

#[test]
fn a_named_graphic_after_the_colour_is_a_print() {
    assert!(matches!(swatch_of("Bright Green, 247 Big Chug Tank", None, 0), Swatch::Pattern(Pattern::Print, ..)));
    assert!(matches!(swatch_of("Faded Black, Basic Scoop Neck Tank", None, 0), Swatch::Solid(_)));
    assert!(matches!(swatch_of("White", None, 0), Swatch::Solid(_)));
}

// Modmee 0.31.16: a full eight-digit item ID is an exact search; shorter text stays a name search.
#[test]
fn an_eight_digit_id_is_an_exact_item_search() {
    use cac_ui::app::exact_item_id;
    assert_eq!(exact_item_id("9d40f390"), Some(0x9d40_f390));
    assert_eq!(exact_item_id(" 0x9D40F390 "), Some(0x9d40_f390));
    assert_eq!(exact_item_id("9d40f39"), None);
    assert_eq!(exact_item_id("beefcafe tee"), None);
    assert_eq!(exact_item_id("deadbeer"), None);
}

// ---- shoe grouping regressions (EK M07)

#[test]
fn shoes_with_same_exact_mesh_merge_across_clothing_cut_suffixes() {
    let tsv = "\
        00000001\tF\tShoes\tClassic Running Shoes\tCharcoal\n\
        00000002\tF\tShoes\tClassic Running Sneakers\tWhite Mono\n\
        00000003\tM\tShoes\tClassic Running Sneakers\tWhite & Navy\n\
        00000004\tF\tShoes\tEris Rook 1 High\tBlack & White\n\
        00000005\tF\tShoes\tDWNPLY x Eris High Tops\tBlack & Gold\n\
        00000006\tF\tShoes\tSkinny Thong Flip Flops\tBlack\n\
        00000007\tF\tShoes\tBocadillos Flip Flops\tYellow & Blue\n\
        00000008\tF\tShoes\tSide Zip Ankle Boots\tBlack Suede\n\
        00000009\tF\tShoes\tBlock Heel Ankle Boots\tWarm Brown Suede\n\
        0000000a\tF\tShoes\tWedge Buckle Strap Sandals\tBlack Leather\n\
        0000000b\tF\tShoes\tCushioned Buckle Sandals\tCream\n\
        0000000c\tF\tShoes\tPurple Shoes\t\n\
        0000000d\tF\tShoes\tBlack Shoes #69\t\n\
        0000000e\tF\tShoes\tShoes #31\t\n\
        0000000f\tF\tShoes\tClassic Athletic Shoes\tBlue\n\
        00000010\tF\tPants\tLoose Joggers\tBlack\n\
        00000011\tF\tPants\tRegular Pants\tBlack\n";
    let bases = "\
        00000001\tm0913c9f5a7944ef6.shoe\tmesh\tsolid\n\
        00000002\tm0913c9f5a7944ef6.sneaker\tmesh\tsolid\n\
        00000003\tm0913c9f5a7944ef6.sneaker\tmesh\tsolid\n\
        00000004\tm47879743a257f31d.high\tmesh\tsolid\n\
        00000005\tm47879743a257f31d.top-high\tmesh\tsolid\n\
        00000006\tme0391ab836a57d8c.flop-skinny\tmesh\tsolid\n\
        00000007\tme0391ab836a57d8c.flop\tmesh\tsolid\n\
        00000008\tmce877622cc7b254c.boot-zip\tmesh\tsolid\n\
        00000009\tmce877622cc7b254c.boot\tmesh\tsolid\n\
        0000000a\tmba1656ee721b288e.sandal-strap\tmesh\tsolid\n\
        0000000b\tmba1656ee721b288e.sandal\tmesh\tsolid\n\
        0000000c\tm4bb5c5c396bd58bf.shoe\tmesh\t\n\
        0000000d\tm4bb5c5c396bd58bf.stiletto-strap\tmesh\t\n\
        0000000e\tm4bb5c5c396bd58bf.stiletto-strap\tmesh\t\n\
        0000000f\tmda71fd985bd43c23.shoe\tmesh\tsolid\n\
        00000010\tm1111111111111111.jogger\tmesh\tsolid\n\
        00000011\tm1111111111111111.pant\tmesh\tsolid\n";
    let mut cat = Catalog::from_tsv(tsv).unwrap();
    cat.set_bases(BaseTable::from_tsv(bases).unwrap());
    let ms = build(&cat);

    // Same exact 64-bit drawable mesh on the same body merges despite differing clothing cut suffixes
    assert_eq!(card(&ms, 1).items.len(), 2);
    assert!(card(&ms, 1).items.contains(&2), "Classic Running Shoes + Sneakers share mesh");
    assert_eq!(card(&ms, 3).items, vec![3], "different gender never merges");
    assert!(card(&ms, 4).items.contains(&5), "Eris Rook 1 High + High Tops share mesh");
    assert!(card(&ms, 6).items.contains(&7), "Skinny Thong + Bocadillos Flip Flops share mesh");
    assert!(card(&ms, 8).items.contains(&9), "Side Zip + Block Heel Ankle Boots share mesh");
    assert!(card(&ms, 0xa).items.contains(&0xb), "Wedge Buckle Strap + Cushioned Buckle Sandals share mesh");

    // Purple Shoes (.shoe) joins the numbered stilettos (.stiletto-strap) on the same exact mesh as one numbered card
    let stilettos = card(&ms, 0xc);
    assert_eq!(stilettos.items.len(), 3);
    assert!(stilettos.items.contains(&0xd) && stilettos.items.contains(&0xe));
    assert_eq!(stilettos.name, "Shoes", "the only card of that name: no number");
    assert!(stilettos.variants.iter().any(|v| v == "Purple"));
    assert!(stilettos.variants.iter().any(|v| v == "Black 69"));
    assert!(stilettos.variants.iter().any(|v| v == "#31"));

    // Distinct shoe mesh stays separate
    assert_eq!(card(&ms, 0xf).items, vec![0xf]);
    // Non-shoe categories keep cut suffixes apart
    assert_eq!(card(&ms, 0x10).items, vec![0x10]);
    assert_eq!(card(&ms, 0x11).items, vec![0x11]);
    assert_eq!(all_ids(&ms), (1..=0x11).collect::<Vec<u32>>());
}

#[test]
fn shoes_with_legacy_parent_hashes_keep_distinct_cuts_apart() {
    let tsv = "\
        00000001\tF\tShoes\tAnkle Boots\tBlack\n\
        00000002\tF\tShoes\tStrappy Sandals\tTan\n\
        00000003\tF\tShoes\tPeep Toe Stilettos\tRed\n";
    let bases = "\
        00000001\tc764970d.boot\tmesh\tsolid\n\
        00000002\tc764970d.sandal\tmesh\tsolid\n\
        00000003\tc764970d.stiletto\tmesh\tsolid\n";
    let mut cat = Catalog::from_tsv(tsv).unwrap();
    cat.set_bases(BaseTable::from_tsv(bases).unwrap());
    let ms = build(&cat);
    assert_eq!(ms.len(), 3, "8-hex parent template hashes must never collapse unrelated shoe cuts");
    assert_eq!(card(&ms, 1).items, vec![1]);
    assert_eq!(card(&ms, 2).items, vec![2]);
    assert_eq!(card(&ms, 3).items, vec![3]);
}

#[test]
fn shoes_generic_colour_led_names_never_merge_without_mesh_evidence() {
    let tsv = "\
        00000001\tF\tShoes\tPurple Shoes\t\n\
        00000002\tF\tShoes\tRed Shoes\t\n\
        00000003\tM\tShoes\tGrey Boots\t\n\
        00000004\tM\tShoes\tBrown Boots\t\n\
        00000005\tF\tShoes\tBlack Sneakers\t\n\
        00000006\tF\tShoes\tWhite Sneakers\t\n\
        00000007\tF\tShoes\tBlack Slides\t\n\
        00000008\tF\tShoes\tWhite Slides\t\n\
        00000009\tF\tShoes\tBlack Heels\t\n\
        0000000a\tF\tShoes\tRed Heels\t\n\
        0000000b\tF\tShoes\tBoots #04\t\n\
        0000000c\tF\tShoes\tBoots #11\t\n\
        0000000d\tM\tShoes\tNavy Tactical Boots\t\n\
        0000000e\tM\tShoes\tPurple Tactical Boots\t\n\
        0000000f\tF\tUnderwear\tRed Lace Underwear\t\n\
        00000010\tF\tUnderwear\tKhaki Lace Underwear\t\n";
    let cat = Catalog::from_tsv(tsv).unwrap();
    let ms = build(&cat);

    // Generic footwear words never collapse unrelated shoes when no mesh evidence exists
    for id in 1..=0xc {
        assert_eq!(card(&ms, id).items, vec![id], "generic shoe {id:x} must stay its own card without mesh");
    }
    // Style-qualified shoe colourways and non-shoe colour-led garments still merge
    let tactical = card(&ms, 0xd);
    assert_eq!(tactical.name, "Tactical Boots");
    assert_eq!(tactical.items.len(), 2);
    assert!(tactical.items.contains(&0xe));
    let lace = card(&ms, 0xf);
    assert_eq!(lace.name, "Lace Underwear");
    assert_eq!(lace.items.len(), 2);
    assert!(lace.items.contains(&0x10));
}

#[test]
fn shoes_real_name_beats_colour_led_placeholder_and_boot_shapes_stay_contiguous() {
    let tsv = "\
        00000001\tM\tShoes\tGrey Boots\t\n\
        00000002\tM\tShoes\tGrey Boots\t\n\
        00000003\tM\tShoes\tHiking Boots\tBlack\n\
        00000004\tF\tShoes\tAnkle Work Boots\tBlack\n\
        00000005\tF\tShoes\tBasic Slides\tWhite\n\
        00000006\tF\tShoes\tKnee High Leather Boots\tBrown\n\
        00000007\tF\tShoes\tBiker Boots\tBlack\n";
    let bases = "\
        00000001\tm88839755da02f37c.boot\tmesh\t\n\
        00000002\tm88839755da02f37c.boot\tmesh\t\n\
        00000003\tm88839755da02f37c.boot\tmesh\tsolid\n\
        00000004\tm3ec54cd06f552b05.boot\tmesh\tsolid\n\
        00000005\tm68b1ddf774d1b0e0.slide\tmesh\tsolid\n\
        00000006\tm6e1bb731a5105d95.boot-high\tmesh\tsolid\n\
        00000007\tm35ec7d5c649010d7.boot-biker\tmesh\tsolid\n";
    let mut cat = Catalog::from_tsv(tsv).unwrap();
    cat.set_bases(BaseTable::from_tsv(bases).unwrap());
    let ms = build(&cat);

    // Real shoe model name beats generic colour-led placeholder even when outnumbered
    let hiking = card(&ms, 3);
    assert_eq!(hiking.name, "Hiking Boots");
    assert_eq!(hiking.items.len(), 3);

    // Boot shape variants (boot, boot-high, boot-biker) sort contiguously before slides
    let names: Vec<&str> = ms.iter().map(|m| m.name.as_str()).collect();
    let pos = |n: &str| names.iter().position(|&x| x == n).unwrap();
    assert!(pos("Knee High Leather Boots") < pos("Basic Slides"), "boots stay grouped together: {names:?}");
    assert!(pos("Biker Boots") < pos("Basic Slides"), "biker boots stay grouped with boots: {names:?}");
}
