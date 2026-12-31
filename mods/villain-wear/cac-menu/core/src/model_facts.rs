//! `ModelFacts` from LOCAL STATIC data only: the loaded model catalog (`ModelCatalog`, read from the local
//! `catalog-models.tsv`) and name patterns in that catalog row. Nothing here reads game memory, executes anything,
//! extracts an archive or opens a game binary. Every derived fact keeps its provenance and its confidence next to
//! the value (`Fact`), and only a fact that static data actually establishes is `Some`.
//!
//! What static data establishes (findings/AJ-model-facts.md):
//! - `kind`: the catalog's own kind column (`CatalogStatic`). `None` when the key is not in the catalog.
//! - `class` (protagonist / story / ambient / animal / vehicle): protagonist from the two built-in keys, animal and
//!   vehicle from the catalog kind (`CatalogStatic`), story and ambient from the model name prefix (`NameHint`,
//!   a browsing aid only, never fed to `verdict_for`).
//!
//! What stays runtime-only and therefore `None` here, always (a catalog row cannot say any of it):
//! - `key_resolves`: whether this build's model map contains the key needs a read of the live map.
//! - `meta_ped`: whether the record has a MetaPed needs the live model record.
//! - `look_data`: the default look and its +0x21C consistency test need the live record and look table.
//! - `marker_matches`: the body marker comes from the live record and is compared to the playing character's.
//! - `filed_hash_matches`: the filed hash (+0x21C) comes from the live record.
//! - `body_pieces_ok`: derivability of the shared body pieces needs the live look.
//!
//! Because those facts stay unmeasured, `verdict_for` can only give Works to the one `PROVEN` row, and can give
//! Experimental or Blocked (vehicle, animal under appearance replacement) to everything else; Likely is unreachable
//! from static data alone, which is correct. `with_runtime` is the only way measured facts join, later, from a
//! read-only run.

use crate::models::{
    verdict_for, Kind, Mechanism, ModelCatalog, ModelFacts, Protagonist, Verdict, JASON_KEY, LUCIA_KEY,
};
use crate::catalog::Sources;

/// How sure a derived fact is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Confidence {
    /// Stated by a local static table (the catalog row or the built-in protagonist keys).
    CatalogStatic,
    /// Inferred from a name pattern. A browsing aid; never used for a verdict.
    NameHint,
    /// Nothing established.
    Unknown,
}

impl Confidence {
    pub fn label(self) -> &'static str {
        match self {
            Confidence::CatalogStatic => "catalog",
            Confidence::NameHint => "name hint",
            Confidence::Unknown => "unknown",
        }
    }
}

/// A value with its provenance. `value` is `None` exactly when `confidence` is `Unknown`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fact<T> {
    pub value: Option<T>,
    pub confidence: Confidence,
    /// Where the value came from (plain words, for the findings and the UI).
    pub source: &'static str,
}

impl<T> Fact<T> {
    fn known(value: T, confidence: Confidence, source: &'static str) -> Fact<T> {
        Fact { value: Some(value), confidence, source }
    }
    fn unknown(source: &'static str) -> Fact<T> {
        Fact { value: None, confidence: Confidence::Unknown, source }
    }
}

/// Browsing class. Not a compatibility claim and never an input of `verdict_for`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ModelClass {
    Protagonist,
    Story,
    Ambient,
    Animal,
    Vehicle,
    /// Static data does not say (key not in the catalog, or a name that gives no hint).
    Unclassified,
}

impl ModelClass {
    pub fn label(self) -> &'static str {
        match self {
            ModelClass::Protagonist => "Protagonist",
            ModelClass::Story => "Story character",
            ModelClass::Ambient => "Ambient",
            ModelClass::Animal => "Animal",
            ModelClass::Vehicle => "Vehicle",
            ModelClass::Unclassified => "Other",
        }
    }
}

/// The runtime-only facts and why a catalog cannot supply them (one row per `ModelFacts` field).
pub const RUNTIME_ONLY: [(&str, &str); 6] = [
    ("key_resolves", "needs a read of this build's live model map"),
    ("meta_ped", "needs the live model record"),
    ("look_data", "needs the live record and its look table"),
    ("marker_matches", "needs the live record, compared to the playing character"),
    ("filed_hash_matches", "needs the live record (+0x21C)"),
    ("body_pieces_ok", "needs the live look to derive the shared body pieces"),
];

/// Measured facts from a (future, read-only) runtime run. Never produced by this module.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RuntimeFacts {
    pub key_resolves: Option<bool>,
    pub meta_ped: Option<bool>,
    pub look_data: Option<bool>,
    pub marker_matches: Option<bool>,
    pub filed_hash_matches: Option<bool>,
    pub body_pieces_ok: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DerivedFacts {
    pub key: u64,
    pub in_catalog: bool,
    /// The catalog kind (`CatalogStatic`), unknown when the key is not catalogued.
    pub kind: Fact<Kind>,
    pub class: Fact<ModelClass>,
    /// Which local lists carry this key (catalog corroboration only; not a compatibility claim).
    pub sources: Sources,
    /// The name pattern disagrees with the catalog kind (for example a ped row named like an animal). The catalog
    /// kind wins and the class is left unclassified.
    pub name_conflict: bool,
    /// What `verdict_for` takes. Only `kind` can be `Some`; the six runtime-only fields are `None`.
    pub facts: ModelFacts,
}

fn looks_like_animal(name: &str) -> bool {
    name.starts_with("a_c_") || (name.len() > 4 && name.starts_with("cr") && name.as_bytes()[3] == b'_')
}

/// Derives the facts for `key` from the catalog alone. Pure and deterministic.
pub fn derive(catalog: &ModelCatalog, key: u64) -> DerivedFacts {
    let lead = key == LUCIA_KEY || key == JASON_KEY;
    let Some(m) = catalog.get(key) else {
        return DerivedFacts {
            key,
            in_catalog: false,
            kind: Fact::unknown("key is not in the local catalog"),
            class: if lead {
                Fact::known(ModelClass::Protagonist, Confidence::CatalogStatic, "built-in protagonist key")
            } else {
                Fact::unknown("key is not in the local catalog")
            },
            sources: Sources::NONE,
            name_conflict: false,
            facts: ModelFacts::default(),
        };
    };
    let kind = Fact::known(m.kind, Confidence::CatalogStatic, "catalog kind column");
    let mut name_conflict = false;
    let class = if lead {
        Fact::known(ModelClass::Protagonist, Confidence::CatalogStatic, "built-in protagonist key")
    } else {
        match m.kind {
            Kind::Vehicle => Fact::known(ModelClass::Vehicle, Confidence::CatalogStatic, "catalog kind column"),
            Kind::Animal => Fact::known(ModelClass::Animal, Confidence::CatalogStatic, "catalog kind column"),
            Kind::Ped | Kind::Player => {
                let n = m.model.as_str();
                if n.is_empty() {
                    Fact::unknown("unnamed catalog row: no name pattern to read")
                } else if looks_like_animal(n) {
                    name_conflict = true;
                    Fact::unknown("name looks like an animal but the catalog says ped")
                } else if n.starts_with("cs_") || n.starts_with("player_") {
                    Fact::known(ModelClass::Story, Confidence::NameHint, "model name prefix cs_ or player_")
                } else {
                    Fact::known(ModelClass::Ambient, Confidence::NameHint, "model name is not a story-character name")
                }
            }
        }
    };
    DerivedFacts {
        key,
        in_catalog: true,
        kind,
        class,
        sources: m.sources,
        name_conflict,
        facts: ModelFacts { kind: kind.value, ..ModelFacts::default() },
    }
}

impl DerivedFacts {
    /// The class, `Unclassified` when static data does not say.
    pub fn class_or_other(&self) -> ModelClass {
        self.class.value.unwrap_or(ModelClass::Unclassified)
    }

    /// The verdict, through `verdict_for` unchanged.
    pub fn verdict(&self, protagonist: Protagonist, mechanism: Mechanism) -> Verdict {
        verdict_for(self.key, protagonist, &self.facts, mechanism)
    }

    /// One plain sentence about what is known, for a model that is not blocked or proven.
    pub fn note(&self) -> &'static str {
        if !self.in_catalog {
            "Not in the local catalog: nothing is known about this key."
        } else if self.facts.kind == Some(Kind::Vehicle) {
            "Catalog says this is a vehicle."
        } else {
            "Only the catalog entry is known; nothing was read from the game."
        }
    }

    /// The facts plus measured runtime facts. `kind` always stays the catalog's.
    pub fn with_runtime(&self, r: RuntimeFacts) -> ModelFacts {
        ModelFacts {
            kind: self.facts.kind,
            key_resolves: r.key_resolves,
            meta_ped: r.meta_ped,
            look_data: r.look_data,
            marker_matches: r.marker_matches,
            filed_hash_matches: r.filed_hash_matches,
            body_pieces_ok: r.body_pieces_ok,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Level, VICKI_KEY};

    const SAMPLE: &str = "# c\n\
        0x63073d1ee4a0783a\tcs_vicki\tVicki\tped\tnpc\tkerosene,menyoo\n\
        0x6b13b6b43f959856\tplayer_story000_00\tLucia\tplayer\tplayer\tkerosene,menyoo\n\
        0xfbf1dae41545b75d\tplayer_story000_01\tJason\tplayer\tplayer\tmenyoo\n\
        0xb829b6f94cbeb681\t\tActivity NPC (M) #B829\tped\tnpc\tmenyoo\n\
        0x0000000000000042\t\t\tped\tnpc\tmenyoo\n\
        0x0000000000000043\ta_m_y_beach_00\tBeach\tped\tnpc\tmenyoo\n\
        0x0000000000000044\tcrm_dog_01\tDog\tanimal\tAnimals/Mammals/Land\tmenyoo\n\
        0x0000000000000045\tcrm_dog_02\tOddly named\tped\tnpc\tmenyoo\n\
        0x00408eadca42bef4\t\tHulls Seacab\tvehicle\tvehicle\tmenyoo\n";

    fn cat() -> ModelCatalog {
        ModelCatalog::from_tsv(SAMPLE).unwrap()
    }

    #[test]
    fn only_the_kind_is_established_and_runtime_facts_stay_none() {
        let c = cat();
        for m in c.iter() {
            let d = derive(&c, m.key);
            assert_eq!(d.facts.kind, Some(m.kind));
            assert_eq!(d.kind.confidence, Confidence::CatalogStatic);
            let f = d.facts;
            assert!(f.key_resolves.is_none() && f.meta_ped.is_none() && f.look_data.is_none());
            assert!(f.marker_matches.is_none() && f.filed_hash_matches.is_none() && f.body_pieces_ok.is_none());
        }
        assert_eq!(RUNTIME_ONLY.len(), 6);
    }

    #[test]
    fn classes_and_confidence() {
        let c = cat();
        let cls = |k| derive(&c, k);
        assert_eq!(cls(LUCIA_KEY).class.value, Some(ModelClass::Protagonist));
        assert_eq!(cls(JASON_KEY).class.value, Some(ModelClass::Protagonist));
        let v = cls(VICKI_KEY);
        assert_eq!((v.class.value, v.class.confidence), (Some(ModelClass::Story), Confidence::NameHint));
        let b = cls(0x43);
        assert_eq!((b.class.value, b.class.confidence), (Some(ModelClass::Ambient), Confidence::NameHint));
        let a = cls(0x44);
        assert_eq!((a.class.value, a.class.confidence), (Some(ModelClass::Animal), Confidence::CatalogStatic));
        let h = cls(0x00408eadca42bef4);
        assert_eq!((h.class.value, h.class.confidence), (Some(ModelClass::Vehicle), Confidence::CatalogStatic));
        // no name to read: unknown, not guessed
        let u = cls(0x42);
        assert_eq!((u.class.value, u.class.confidence, u.class_or_other()), (None, Confidence::Unknown, ModelClass::Unclassified));
        // a ped row named like an animal: the catalog kind wins, the conflict is recorded, no class is claimed
        let o = cls(0x45);
        assert!(o.name_conflict && o.class.value.is_none() && o.facts.kind == Some(Kind::Ped));
        assert!(!cls(0x43).name_conflict);
    }

    #[test]
    fn a_missing_key_is_experimental_with_a_plain_reason() {
        let c = cat();
        let d = derive(&c, 0xdead_beef);
        assert!(!d.in_catalog && d.facts == ModelFacts::default() && d.kind.value.is_none());
        for p in [Protagonist::Lucia, Protagonist::Jason, Protagonist::Unknown] {
            let v = d.verdict(p, Mechanism::AppearanceReplacement);
            assert_eq!(v.level, Level::Experimental);
            assert!(!v.reason.is_empty());
            assert_eq!(d.verdict(p, Mechanism::EntitySwap).level, Level::Experimental);
        }
        assert!(d.note().contains("Not in the local catalog"));
    }

    #[test]
    fn vehicles_and_animals_follow_the_existing_rules() {
        let c = cat();
        for p in [Protagonist::Lucia, Protagonist::Jason, Protagonist::Unknown] {
            let v = derive(&c, 0x00408eadca42bef4);
            assert_eq!(v.verdict(p, Mechanism::AppearanceReplacement).level, Level::Blocked);
            assert_eq!(v.verdict(p, Mechanism::EntitySwap).level, Level::Blocked);
            let a = derive(&c, 0x44);
            assert_eq!(a.verdict(p, Mechanism::AppearanceReplacement).level, Level::Blocked);
            assert_eq!(a.verdict(p, Mechanism::EntitySwap).level, Level::Experimental);
        }
    }

    #[test]
    fn works_only_for_the_proven_row_and_likely_is_unreachable_from_static_data() {
        let c = cat();
        let ps = [Protagonist::Lucia, Protagonist::Jason, Protagonist::Unknown];
        for m in c.iter() {
            for p in ps {
                for mech in [Mechanism::AppearanceReplacement, Mechanism::EntitySwap] {
                    let l = derive(&c, m.key).verdict(p, mech).level;
                    let proven = m.key == VICKI_KEY && p == Protagonist::Lucia && mech == Mechanism::AppearanceReplacement;
                    assert_eq!(l == Level::Works, proven);
                    if mech == Mechanism::AppearanceReplacement {
                        assert_ne!(l, Level::Likely, "unmeasured runtime facts never give Likely");
                    }
                }
            }
        }
    }

    #[test]
    fn measured_runtime_facts_are_the_only_way_to_likely() {
        let c = cat();
        let d = derive(&c, 0x43);
        let r = RuntimeFacts {
            key_resolves: Some(true),
            meta_ped: Some(true),
            look_data: Some(true),
            marker_matches: Some(true),
            filed_hash_matches: Some(true),
            body_pieces_ok: Some(true),
        };
        let f = d.with_runtime(r);
        assert_eq!(f.kind, Some(Kind::Ped));
        assert_eq!(verdict_for(0x43, Protagonist::Lucia, &f, Mechanism::AppearanceReplacement).level, Level::Likely);
        assert_eq!(verdict_for(0x43, Protagonist::Lucia, &f, Mechanism::EntitySwap).level, Level::Likely);
    }

    #[test]
    fn deterministic() {
        let c = cat();
        for m in c.iter() {
            assert_eq!(derive(&c, m.key), derive(&c, m.key));
        }
    }
}
