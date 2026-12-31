//! Runs against the generated catalogs when present (made by tools/gen_catalog*.py from local game
//! data, not committed). Skipped silently when a file is missing.

use cac_core::{Appearance, Catalog, Gender, Outfit, Piece, SlotBook, Sources};
use std::path::Path;

fn load(name: &str) -> Option<Catalog> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(name);
    let text = std::fs::read_to_string(p).ok()?;
    Some(Catalog::from_tsv(&text).expect(name))
}

#[test]
fn kerosene_catalog_has_expected_shape() {
    let Some(k) = load("catalog-kerosene.tsv") else { return };
    assert_eq!(k.len(), 6311);
    assert_eq!(k.categories().len(), 43);
    assert_eq!(k.get(0xc04c0dec).unwrap().display(), "247 Big Chug T-Shirt (Light Pink)");
    assert!(k.duplicates().is_empty());
    assert_eq!(k.unnamed_count(), 194);
    assert_eq!(k.count_from(Sources::KEROSENE), 6311);
    assert!(k.search(Some("Shoes"), Some(Gender::Female), "").len() > 100);
}

#[test]
fn merged_catalogs_are_a_union_and_snapshot_round_trips() {
    let (Some(mut k), Some(m)) = (load("catalog-kerosene.tsv"), load("catalog-menyoo.tsv")) else { return };
    let added = k.merge(m);
    assert_eq!(k.len(), 6311 + added);
    assert_eq!(k.len(), 11692);
    assert_eq!(k.count_from(Sources::KEROSENE), 6311);
    assert_eq!(k.count_from(Sources::MENYOO), 9987);
    let both = k.iter_ids().filter(|&i| {
        let s = k.get(i).unwrap().sources;
        s.has(Sources::KEROSENE) && s.has(Sources::MENYOO)
    });
    assert_eq!(both.count(), 4606);
    // Wearing two hair pieces keeps only the last one.
    let hair = k.search(Some("hair"), None, "");
    if hair.len() >= 2 {
        let mut o = Outfit::new();
        o.put_on(&k, Piece::new(hair[0].id));
        o.put_on(&k, Piece::new(hair[1].id));
        assert_eq!(o.len(), 1);
    }
}

#[test]
fn a_real_look_round_trips_through_a_slot() {
    let Some(k) = load("catalog-kerosene.tsv") else { return };
    let mut a = Appearance::new();
    for i in k.search(Some("Shoes"), Some(Gender::Female), "").into_iter().take(1) {
        a.outfit.put_on(&k, Piece::new(i.id));
    }
    for i in k.search(Some("Hairstyles"), Some(Gender::Female), "").into_iter().take(2) {
        a.outfit.put_on(&k, Piece::new(i.id));
    }
    a.set_height(168.0);
    a.set_slider(0x2a, 0.5);
    assert_eq!(a.outfit.len(), 2);
    assert!(a.check(&k, Gender::Female).is_empty());
    let mut b = SlotBook::new();
    b.set("real", a);
    assert_eq!(SlotBook::parse(&b.serialize()).unwrap(), b);
}

#[test]
fn the_model_catalog_has_both_protagonists_and_the_known_keys() {
    use cac_core::{ModelCatalog, ModelKind, JASON_KEY, LUCIA_KEY};
    let Ok(text) = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../catalog-models.tsv")) else { return };
    let c = ModelCatalog::from_tsv(&text).unwrap();
    assert!(c.len() > 3000, "{}", c.len());
    assert_eq!(c.get(LUCIA_KEY).unwrap().display, "Lucia");
    assert_eq!(c.get(JASON_KEY).unwrap().display, "Jason");
    assert_eq!(c.get(0x63073d1ee4a0783a).unwrap().model, "cs_vicki");
    assert_eq!(c.iter().filter(|m| m.kind == ModelKind::Vehicle).count(), 327);
    // characters are browsable and every one has a shown name
    let chars = c.search(None, None, true, "");
    assert!(chars.len() > 2900 && chars.iter().all(|m| !m.shown().is_empty()));
    // Menyoo gives anonymous NPCs a generated display name, so only models with neither name are hidden by default
    assert!(c.search(None, None, false, "").len() <= chars.len());
}
