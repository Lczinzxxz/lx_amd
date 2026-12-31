//! The base-item table (`catalog-basemesh.tsv`): parsing the fixture, attaching it to a catalog without touching any item
//! or id, the real file when it is there, and exact ids through saved looks.

use cac_core::{Appearance, BaseEvidence, BaseTable, Catalog, Outfit, Piece, SlotBook, VariantKind};

const CATALOG: &str = include_str!("fixtures/basemesh-catalog.tsv");
const TABLE: &str = include_str!("fixtures/basemesh.tsv");

#[test]
fn the_fixture_parses_and_unknown_evidence_is_skipped() {
    let t = BaseTable::from_tsv(TABLE).unwrap();
    assert_eq!(t.len(), 6);
    assert_eq!(t.skipped(), 1, "the `newword` row is skipped, not an error");
    assert_eq!(t.evidence_counts(), (4, 1, 1));
    assert_eq!(t.get(6).unwrap().evidence, BaseEvidence::Split);
    assert_eq!(t.get(6).unwrap().kind, Some(VariantKind::Pattern));
    assert!(t.get(0xd).is_none());
}

#[test]
fn attaching_the_table_changes_no_item_and_no_id() {
    let plain = Catalog::from_tsv(CATALOG).unwrap();
    let mut with = Catalog::from_tsv(CATALOG).unwrap();
    assert!(with.bases().is_empty());
    with.set_bases(BaseTable::from_tsv(TABLE).unwrap());
    assert_eq!(with.bases().len(), 6);
    assert_eq!(plain.len(), with.len());
    let ids: Vec<u32> = with.iter_ids().collect();
    assert_eq!(ids, plain.iter_ids().collect::<Vec<_>>());
    for id in ids {
        assert_eq!(plain.get(id), with.get(id), "item {id:08x} unchanged");
    }
}

#[test]
fn the_real_table_parses_when_it_exists() {
    // made by another tool; absent until it is produced, and then it must load
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../catalog-basemesh.tsv");
    let Ok(text) = std::fs::read_to_string(path) else {
        eprintln!("catalog-basemesh.tsv not there yet; skipped");
        return;
    };
    let t = BaseTable::from_tsv(&text).expect("the real base table parses");
    eprintln!("catalog-basemesh.tsv: {} rows, evidence {:?}, {} skipped, {} repeated", t.len(), t.evidence_counts(), t.skipped(), t.duplicates());
}

#[test]
fn saved_looks_keep_the_exact_variation_ids() {
    // two variations of one base item are two ids; a saved look keeps the one chosen, never the other or a base
    let catalog = Catalog::from_tsv(CATALOG).unwrap();
    let mut look = Appearance::new();
    let mut o = Outfit::new();
    o.put_on(&catalog, Piece::new(4)); // Biker Jacket, Leopard Print
    o.put_on(&catalog, Piece::new(6)); // Logo Tee, Black & White Striped
    look.outfit = o;
    let mut book = SlotBook::new();
    assert!(book.set("look", look.clone()));
    let back = SlotBook::parse(&book.serialize()).unwrap();
    let items: Vec<u32> = back.get("look").unwrap().outfit.pieces().iter().map(|p| p.item).collect();
    assert_eq!(items, vec![4, 6]);
}
