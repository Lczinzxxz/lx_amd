//! `ModelFacts` derived from the real local model catalog when present (made by tools/gen_models.py, not
//! committed). Skipped silently when the file is missing.

use cac_core::model_facts::{derive, Confidence, ModelClass, RuntimeFacts};
use cac_core::models::{verdict_for, Kind, Level, Mechanism, ModelCatalog, Protagonist, JASON_KEY, LUCIA_KEY, PROVEN, VICKI_KEY};
use std::path::Path;

fn load() -> Option<ModelCatalog> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("catalog-models.tsv");
    let text = std::fs::read_to_string(p).ok()?;
    Some(ModelCatalog::from_tsv(&text).expect("catalog-models.tsv"))
}

const PS: [Protagonist; 3] = [Protagonist::Lucia, Protagonist::Jason, Protagonist::Unknown];
const MS: [Mechanism; 2] = [Mechanism::AppearanceReplacement, Mechanism::EntitySwap];

#[test]
fn no_catalogued_model_but_the_proven_row_reaches_works() {
    let Some(c) = load() else { return };
    let mut works = 0;
    for m in c.iter() {
        let d = derive(&c, m.key);
        for p in PS {
            for mech in MS {
                let v = d.verdict(p, mech);
                assert!(!v.reason.is_empty());
                if v.level == Level::Works {
                    works += 1;
                    assert!(PROVEN.contains(&(p, m.key, mech)), "{:#x} {p:?} {mech:?}", m.key);
                }
                if mech == Mechanism::AppearanceReplacement {
                    assert_ne!(v.level, Level::Likely, "unmeasured facts cannot give Likely: {:#x}", m.key);
                }
            }
        }
    }
    assert_eq!(works, 1, "Lucia x cs_vicki appearance replacement, once");
}

#[test]
fn both_protagonists_are_present_and_classified() {
    let Some(c) = load() else { return };
    for k in [LUCIA_KEY, JASON_KEY] {
        let d = derive(&c, k);
        assert!(d.in_catalog);
        assert_eq!(d.class.value, Some(ModelClass::Protagonist));
        assert_eq!(d.class.confidence, Confidence::CatalogStatic);
    }
    assert!(derive(&c, VICKI_KEY).in_catalog);
}

#[test]
fn every_row_keeps_the_runtime_only_facts_unmeasured() {
    let Some(c) = load() else { return };
    for m in c.iter() {
        let d = derive(&c, m.key);
        let f = d.facts;
        assert_eq!(f.kind, Some(m.kind));
        assert!(f.key_resolves.is_none() && f.meta_ped.is_none() && f.look_data.is_none());
        assert!(f.marker_matches.is_none() && f.filed_hash_matches.is_none() && f.body_pieces_ok.is_none());
        // class is consistent with the catalog kind
        match m.kind {
            Kind::Vehicle => assert_eq!(d.class.value, Some(ModelClass::Vehicle)),
            Kind::Animal => assert_eq!(d.class.value, Some(ModelClass::Animal)),
            _ => assert!(!matches!(d.class.value, Some(ModelClass::Vehicle | ModelClass::Animal))),
        }
        // a name hint is never reported as catalog-static, and unknown has no value
        match d.class.confidence {
            Confidence::Unknown => assert!(d.class.value.is_none()),
            Confidence::NameHint => assert!(matches!(d.class.value, Some(ModelClass::Story | ModelClass::Ambient))),
            Confidence::CatalogStatic => assert!(d.class.value.is_some()),
        }
    }
}

#[test]
fn vehicles_always_block_and_animals_never_pass_appearance_replacement() {
    let Some(c) = load() else { return };
    for m in c.iter() {
        let d = derive(&c, m.key);
        for p in PS {
            let a = d.verdict(p, Mechanism::AppearanceReplacement).level;
            match m.kind {
                Kind::Vehicle => {
                    assert_eq!(a, Level::Blocked);
                    assert_eq!(d.verdict(p, Mechanism::EntitySwap).level, Level::Blocked);
                }
                Kind::Animal => assert_eq!(a, Level::Blocked),
                _ => assert!(matches!(a, Level::Works | Level::Experimental)),
            }
            // entity swap: at most Likely (never Works until a recorded run), Likely only for a character model
            let b = d.verdict(p, Mechanism::EntitySwap).level;
            assert!(b >= Level::Likely);
            assert!(b != Level::Likely || matches!(m.kind, Kind::Ped | Kind::Player));
        }
    }
}

#[test]
fn a_missing_key_and_determinism() {
    let Some(c) = load() else { return };
    let key = 0x1234_5678_9abc_def0;
    assert!(c.get(key).is_none());
    let d = derive(&c, key);
    assert_eq!(d.verdict(Protagonist::Lucia, Mechanism::AppearanceReplacement).level, Level::Experimental);
    assert_eq!(d, derive(&c, key));
    let first: Vec<_> = c.iter().take(200).map(|m| derive(&c, m.key)).collect();
    let again: Vec<_> = c.iter().take(200).map(|m| derive(&c, m.key)).collect();
    assert_eq!(first, again);
}

#[test]
fn measured_facts_can_only_come_through_runtime_facts() {
    let Some(c) = load() else { return };
    let d = derive(&c, JASON_KEY);
    let r = RuntimeFacts { key_resolves: Some(true), meta_ped: Some(true), look_data: Some(true), marker_matches: Some(true), filed_hash_matches: Some(true), body_pieces_ok: Some(true) };
    let f = d.with_runtime(r);
    assert_eq!(verdict_for(JASON_KEY, Protagonist::Lucia, &f, Mechanism::AppearanceReplacement).level, Level::Likely);
}
