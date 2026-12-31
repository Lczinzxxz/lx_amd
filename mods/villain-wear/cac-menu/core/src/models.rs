//! The character model catalog: which models the game might have, by key, with names where data exists. Candidates
//! only: the game's own model map decides which of them exist in this build (a read-only run of the DLL logs that).
//!
//! Text format (`tools/gen_models.py` writes it), tab separated, `#` starts a comment:
//! `key_hex  model  display_name  kind  category  sources`
//! The key is the game's 64-bit model key (low 64 bits of MurmurHash3_x64_128 of the lowercase model name).
//! Model selection is first-class (DESIGN.md): both protagonists, any model; this catalog is the browse list.

use std::collections::HashMap;

use crate::catalog::{ParseError, Sources, MAX_ITEMS, MAX_LINE};

/// The player characters' keys (CONFIRMED: Lucia in game; Jason by the key hash and Menyoo's list).
pub const LUCIA_KEY: u64 = 0x6b13_b6b4_3f95_9856;
pub const JASON_KEY: u64 = 0xfbf1_dae4_1545_b75d;

/// Who the player IS, as READ from the game. Separate from what the ped looks like (`model_key`): with appearance
/// replacement the ped keeps the protagonist's own model while wearing another look; with entity swap the ped model
/// itself changes (research only, unproven). The only evidenced read of "who is played" is the ped's own model key
/// equalling a lead's key. Anything else is `Unknown`: the protagonist is NEVER guessed (not from body gender, not
/// from the UI selection). `Unknown` must not block entry; it only means no protagonist-specific claim can be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Protagonist {
    Lucia,
    Jason,
    Unknown,
}

impl Protagonist {
    /// Evidenced read: the lead whose own key this is, else `Unknown`.
    pub fn from_model_key(key: u64) -> Protagonist {
        match key {
            LUCIA_KEY => Protagonist::Lucia,
            JASON_KEY => Protagonist::Jason,
            _ => Protagonist::Unknown,
        }
    }

    /// The lead's own model key (`None` for `Unknown`).
    pub fn key(self) -> Option<u64> {
        match self {
            Protagonist::Lucia => Some(LUCIA_KEY),
            Protagonist::Jason => Some(JASON_KEY),
            Protagonist::Unknown => None,
        }
    }

    /// Stable code for the restore record: the lead's key, 0 for `Unknown`.
    pub fn code(self) -> u64 {
        self.key().unwrap_or(0)
    }

    /// Inverse of `code`; any other value is `Unknown`.
    pub fn from_code(code: u64) -> Protagonist {
        if code == 0 { Protagonist::Unknown } else { Protagonist::from_model_key(code) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Ped,
    Animal,
    Player,
    Vehicle,
}

impl Kind {
    fn parse(s: &str) -> Option<Kind> {
        Some(match s {
            "ped" => Kind::Ped,
            "animal" => Kind::Animal,
            "player" => Kind::Player,
            "vehicle" => Kind::Vehicle,
            _ => return None,
        })
    }

    /// Whether this kind could ever be a character the player is dressed as. Vehicles never are.
    pub fn is_character(self) -> bool {
        self != Kind::Vehicle
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    pub key: u64,
    /// The model's name, or empty when only the key is known.
    pub model: String,
    pub display: String,
    pub kind: Kind,
    pub category: String,
    pub sources: Sources,
}

impl Model {
    /// The name to show: the display name, else the model name, else `Model 0x....` (like an unnamed clothing item).
    pub fn shown(&self) -> String {
        if !self.display.is_empty() {
            self.display.clone()
        } else if !self.model.is_empty() {
            self.model.clone()
        } else {
            format!("Model {:#018x}", self.key)
        }
    }

    pub fn is_named(&self) -> bool {
        !self.display.is_empty() || !self.model.is_empty()
    }

    /// One of the two protagonists.
    pub fn is_protagonist(&self) -> bool {
        self.key == LUCIA_KEY || self.key == JASON_KEY
    }
}

#[derive(Debug, Default)]
pub struct ModelCatalog {
    models: Vec<Model>,
    by_key: HashMap<u64, usize>,
}

impl ModelCatalog {
    pub fn new() -> ModelCatalog {
        ModelCatalog::default()
    }

    pub fn from_tsv(text: &str) -> Result<ModelCatalog, ParseError> {
        let mut c = ModelCatalog::new();
        for (n, raw) in text.strip_prefix('\u{feff}').unwrap_or(text).lines().enumerate() {
            let line = n + 1;
            let err = |what: &'static str| ParseError { line, what };
            if raw.len() > MAX_LINE {
                return Err(err("line too long"));
            }
            let t = raw.trim_end_matches('\r');
            if t.trim().is_empty() || t.trim_start().starts_with('#') {
                continue;
            }
            let f: Vec<&str> = t.split('\t').collect();
            if f.len() < 5 {
                return Err(err("expected key, model, display name, kind, category"));
            }
            let hex = f[0].trim();
            let hex = hex.strip_prefix("0x").or_else(|| hex.strip_prefix("0X")).unwrap_or(hex);
            let key = u64::from_str_radix(hex, 16).map_err(|_| err("bad key"))?;
            let kind = Kind::parse(f[3].trim()).ok_or_else(|| err("unknown kind"))?;
            let sources = match f.get(5) {
                Some(s) => Sources::parse_list(s).ok_or_else(|| err("unknown source"))?,
                None => Sources::NONE,
            };
            if c.models.len() >= MAX_ITEMS {
                return Err(err("too many models"));
            }
            if c.by_key.contains_key(&key) {
                return Err(err("repeated key"));
            }
            c.by_key.insert(key, c.models.len());
            c.models.push(Model { key, model: f[1].trim().to_lowercase(), display: f[2].trim().to_string(), kind, category: f[4].trim().to_string(), sources });
        }
        Ok(c)
    }

    pub fn len(&self) -> usize {
        self.models.len()
    }

    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }

    pub fn get(&self, key: u64) -> Option<&Model> {
        self.by_key.get(&key).map(|&i| &self.models[i])
    }

    pub fn iter(&self) -> impl Iterator<Item = &Model> {
        self.models.iter()
    }

    /// Takes every model out for which `child` says so (owner 12-11: child models are never offered, not for Create
    /// NPC, Play as NPC or anything else). Returns how many went.
    pub fn remove_where(&mut self, child: impl Fn(&Model) -> bool) -> usize {
        let before = self.models.len();
        self.models.retain(|m| !child(m));
        self.by_key = self.models.iter().enumerate().map(|(i, m)| (m.key, i)).collect();
        before - self.models.len()
    }

    /// Files a person of the "Any person" list (`crate::people`) under `category`: a catalogued model keeps its own
    /// name and kind and takes the category (and the label when it had no display name); a missing one is added with
    /// source `people`. Returns true when added. Vehicles and animals are never refiled.
    pub fn file_person(&mut self, key: u64, model: &str, label: &str, category: &str, kind: Kind) -> bool {
        if let Some(&i) = self.by_key.get(&key) {
            let m = &mut self.models[i];
            if matches!(m.kind, Kind::Ped | Kind::Player) {
                m.category = category.to_string();
                if m.display.is_empty() {
                    m.display = label.to_string();
                }
                if m.model.is_empty() {
                    m.model = model.to_ascii_lowercase();
                }
            }
            return false;
        }
        if self.models.len() >= MAX_ITEMS {
            return false;
        }
        self.by_key.insert(key, self.models.len());
        self.models.push(Model { key, model: model.to_ascii_lowercase(), display: label.to_string(), kind, category: category.to_string(), sources: Sources::PEOPLE });
        true
    }

    /// Category names in first-seen order, each once, for the models that are characters.
    pub fn categories(&self) -> Vec<&str> {
        let mut seen = std::collections::HashSet::new();
        self.models.iter().filter(|m| m.kind.is_character()).filter(|m| seen.insert(m.category.as_str())).map(|m| m.category.as_str()).collect()
    }

    /// Character models by category (None = all), kind (None = all), whether unnamed ones are listed, and a
    /// case-insensitive query (every word must be in the shown name, model name or category).
    pub fn search<'a>(&'a self, category: Option<&str>, kind: Option<Kind>, include_unnamed: bool, query: &str) -> Vec<&'a Model> {
        let words: Vec<String> = query.split_whitespace().map(|w| w.to_lowercase()).collect();
        self.models
            .iter()
            .filter(|m| m.kind.is_character())
            .filter(|m| category.is_none_or(|c| m.category == c))
            .filter(|m| kind.is_none_or(|k| m.kind == k))
            .filter(|m| include_unnamed || m.is_named())
            .filter(|m| {
                let hay = format!("{} {} {}", m.shown(), m.model, m.category).to_lowercase();
                words.iter().all(|w| hay.contains(w.as_str()))
            })
            .collect()
    }
}

/// cs_vicki (catalog key; Vicky mod, in-game run 2026-12-07).
pub const VICKI_KEY: u64 = 0x6307_3d1e_e4a0_783a;

/// How a model is put on the player. Never conflate: they have different evidence and different risks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mechanism {
    /// The player ped keeps its own model and rig; a donor look is worn (mechanism A).
    AppearanceReplacement,
    /// The ped model itself changes (mechanism B). Kerosene's model change (model_swap.rs); at most `Likely` until a recorded run;
    /// `Experimental` for animals.
    EntitySwap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Level {
    /// Best to worst. Blocked sorts last.
    Works,
    Likely,
    Experimental,
    Blocked,
}

/// The PROVEN table: (protagonist, target key, mechanism) tuples with a recorded successful in-game run on this
/// stack. Data, not code: add a row only with a recorded run. Today: Lucia x cs_vicki, appearance replacement.
pub const PROVEN: [(Protagonist, u64, Mechanism); 1] = [(Protagonist::Lucia, VICKI_KEY, Mechanism::AppearanceReplacement)];

/// Third-party claims only (AD tested lists, Kerosene): never Works, at most Likely. Only keys whose catalog name is
/// unambiguous are listed (the AD names boobie, brian, roxy match several catalog rows and are left out).
pub const THIRD_PARTY: [(Protagonist, u64); 4] = [
    (Protagonist::Lucia, 0x9546_0bfd_b390_7738),  // cs_mandy
    (Protagonist::Jason, 0x78b2_6fde_4636_0cd8),  // cs_cal
    (Protagonist::Jason, 0x7bec_e054_2858_499b),  // cs_drequan
    (Protagonist::Jason, 0x0520_920f_df95_1443),  // cs_raul
];

/// What is known about a target model. `None` = not measured (never guessed). Every field is a DATA fact (AF s3):
/// none is about age or sex. `marker_matches` is a body-rig fact (the gender marker equals the protagonist's), not a
/// policy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModelFacts {
    /// Catalog kind; `None` = the key is not in the catalog.
    pub kind: Option<Kind>,
    /// The key resolves in this build's model map.
    pub key_resolves: Option<bool>,
    /// The record has a MetaPed (human rig with a look system).
    pub meta_ped: Option<bool>,
    /// A default look exists and passes the +0x21C consistency test.
    pub look_data: Option<bool>,
    /// The body marker equals the protagonist's.
    pub marker_matches: Option<bool>,
    /// The filed hash (+0x21C) equals the protagonist's.
    pub filed_hash_matches: Option<bool>,
    /// At least 10 of 13 shared body pieces derivable.
    pub body_pieces_ok: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub level: Level,
    /// One plain sentence, always set.
    pub reason: &'static str,
}

impl Verdict {
    /// Whether Apply may be enabled: Works and Likely always; Experimental only with the visible experimental toggle
    /// on; Blocked never. Apply stays disabled for anything else (including an `Unknown` protagonist that only reaches
    /// Experimental).
    pub fn allows_apply(&self, experimental_enabled: bool) -> bool {
        match self.level {
            Level::Works | Level::Likely => true,
            Level::Experimental => experimental_enabled,
            Level::Blocked => false,
        }
    }
}

/// The compatibility verdict, computed from data BEFORE anything is applied (rules: findings/AF-model-capability-map.md
/// s3). Pure.
/// 1. Blocked, data reasons only: vehicle; key does not resolve; (appearance replacement) animal/non-human or no
///    MetaPed; (appearance replacement) no look data. Never for age or sex. Modmee's adult gate is NOT adopted.
/// 2. Works only for a tuple in `PROVEN` (recorded in-game run).
/// 3. Likely: appearance replacement, protagonist known, every data fact measured and passing, and the filed hash
///    equals the protagonist's, or a third-party claim exists for this (protagonist, key), or the key is proven for the
///    other protagonist (sibling donor).
/// 4. Experimental otherwise: entity swap (always), `Unknown` protagonist, gender marker mismatch, unmeasured facts,
///    not in the catalog.
/// `Unknown` protagonist: no protagonist-specific claim exists, so never Works or Likely; Blocked still applies.
pub fn verdict_for(model_key: u64, protagonist: Protagonist, facts: &ModelFacts, mechanism: Mechanism) -> Verdict {
    let v = |level, reason| Verdict { level, reason };
    let a = mechanism == Mechanism::AppearanceReplacement;
    if facts.kind == Some(Kind::Vehicle) {
        return v(Level::Blocked, "This is a vehicle, not a character.");
    }
    if facts.key_resolves == Some(false) {
        return v(Level::Blocked, "This model does not exist in this build of the game.");
    }
    if a {
        if facts.kind == Some(Kind::Animal) {
            return v(Level::Blocked, "Animals have no wardrobe or look system to apply.");
        }
        if facts.meta_ped == Some(false) {
            return v(Level::Blocked, "This model has no human look system (no MetaPed).");
        }
        if facts.look_data == Some(false) {
            return v(Level::Blocked, "This model has no usable look data.");
        }
    }
    if !a {
        if facts.kind == Some(Kind::Animal) {
            return v(Level::Experimental, "An animal can be played but has no wardrobe; a water animal needs water.");
        }
        if matches!(facts.kind, Some(Kind::Ped) | Some(Kind::Player)) {
            return v(Level::Likely, "Become this model where you stand (Kerosene's model change); not yet run here.");
        }
        return v(Level::Experimental, "Not a known character model: the game may refuse it.");
    }
    if PROVEN.iter().any(|&(p, k, m)| p == protagonist && k == model_key && m == mechanism) {
        return v(Level::Works, "Worked in a recorded in-game run.");
    }
    if protagonist == Protagonist::Unknown {
        return v(Level::Experimental, "The playing character could not be identified, so no compatibility claim can be made.");
    }
    if facts.marker_matches == Some(false) {
        return v(Level::Experimental, "The body type differs from the playing character's (can be tried, unproven).");
    }
    let measured = facts.kind.is_some()
        && facts.key_resolves == Some(true)
        && facts.meta_ped == Some(true)
        && facts.look_data == Some(true)
        && facts.marker_matches == Some(true)
        && facts.body_pieces_ok == Some(true);
    if !measured {
        return v(Level::Experimental, "Not yet measured: this model's data has not been checked in this build.");
    }
    let sibling = PROVEN.iter().any(|&(p, k, m)| p != protagonist && p != Protagonist::Unknown && k == model_key && m == mechanism);
    let claim = THIRD_PARTY.iter().any(|&(p, k)| p == protagonist && k == model_key);
    if facts.filed_hash_matches == Some(true) || claim || sibling {
        return v(Level::Likely, "Data checks pass and similar combinations are reported to work; not yet run here.");
    }
    v(Level::Experimental, "Data checks pass but nothing shows this combination works.")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# c\n\
        0x63073d1ee4a0783a\tcs_vicki\tVicki\tped\tnpc\tkerosene,menyoo\n\
        0x6b13b6b43f959856\tplayer_story000_00\tLucia\tplayer\tplayer\tkerosene,menyoo\n\
        0xfbf1dae41545b75d\tplayer_story000_01\tJason\tplayer\tplayer\tmenyoo\n\
        0xb829b6f94cbeb681\t\tActivity NPC (M) #B829\tped\tnpc\tmenyoo\n\
        0x0000000000000042\t\t\tped\tnpc\tmenyoo\n\
        0x00408eadca42bef4\t\tHulls Seacab\tvehicle\tvehicle\tmenyoo\n";

    #[test]
    fn loads_and_looks_up_by_key() {
        let c = ModelCatalog::from_tsv(SAMPLE).unwrap();
        assert_eq!(c.len(), 6);
        assert_eq!(c.get(0x63073d1ee4a0783a).unwrap().model, "cs_vicki");
        assert!(c.get(LUCIA_KEY).unwrap().is_protagonist() && c.get(JASON_KEY).unwrap().is_protagonist());
        assert!(!c.get(0x63073d1ee4a0783a).unwrap().is_protagonist());
        assert!(c.get(1).is_none());
    }

    #[test]
    fn unnamed_models_show_their_key_and_are_hidden_by_default() {
        let c = ModelCatalog::from_tsv(SAMPLE).unwrap();
        assert_eq!(c.get(0x42).unwrap().shown(), "Model 0x0000000000000042");
        assert!(!c.get(0x42).unwrap().is_named());
        assert_eq!(c.search(None, None, false, "").len(), 4, "vehicles never; the anonymous one only when asked");
        assert_eq!(c.search(None, None, true, "").len(), 5);
    }

    #[test]
    fn vehicles_are_never_character_models() {
        let c = ModelCatalog::from_tsv(SAMPLE).unwrap();
        assert!(c.search(None, None, true, "seacab").is_empty());
        assert!(!c.categories().contains(&"vehicle"));
        assert_eq!(c.categories(), vec!["npc", "player"]);
    }

    #[test]
    fn search_filters_by_words_category_and_kind() {
        let c = ModelCatalog::from_tsv(SAMPLE).unwrap();
        assert_eq!(c.search(None, None, false, "vicki").len(), 1);
        assert_eq!(c.search(None, None, false, "story000").len(), 2, "model names are searched too");
        assert_eq!(c.search(Some("player"), None, false, "").len(), 2);
        assert_eq!(c.search(None, Some(Kind::Player), false, "jason").len(), 1);
        assert_eq!(c.search(None, Some(Kind::Animal), true, "").len(), 0);
    }

    #[test]
    fn malformed_input_is_an_error_with_a_line_number() {
        for (text, line) in [("zz\tm\td\tped\tnpc\n", 1), ("# c\n0x1\tm\td\tdog\tnpc\n", 2), ("0x1\tm\td\tped\n", 1), ("0x1\tm\td\tped\tnpc\tbogus\n", 1), ("0x1\ta\tb\tped\tnpc\n0x1\ta\tb\tped\tnpc\n", 2)] {
            let e = ModelCatalog::from_tsv(text).unwrap_err();
            assert_eq!(e.line, line, "{text:?}: {}", e.what);
        }
        let long = format!("0x1\t{}\td\tped\tnpc\n", "x".repeat(MAX_LINE));
        assert!(ModelCatalog::from_tsv(&long).is_err());
        assert!(ModelCatalog::from_tsv("\u{feff}0x1\tm\td\tped\tnpc\n").is_ok());
        assert_eq!(ModelCatalog::from_tsv("").unwrap().len(), 0);
    }

    fn facts_ok() -> ModelFacts {
        ModelFacts { kind: Some(Kind::Ped), key_resolves: Some(true), meta_ped: Some(true), look_data: Some(true), marker_matches: Some(true), filed_hash_matches: Some(false), body_pieces_ok: Some(true) }
    }
    const A: Mechanism = Mechanism::AppearanceReplacement;
    const B: Mechanism = Mechanism::EntitySwap;
    const ALL_P: [Protagonist; 3] = [Protagonist::Lucia, Protagonist::Jason, Protagonist::Unknown];

    #[test]
    fn protagonist_comes_only_from_the_leads_own_keys() {
        assert_eq!(Protagonist::from_model_key(LUCIA_KEY), Protagonist::Lucia);
        assert_eq!(Protagonist::from_model_key(JASON_KEY), Protagonist::Jason);
        for k in [0, 1, VICKI_KEY, u64::MAX] {
            assert_eq!(Protagonist::from_model_key(k), Protagonist::Unknown);
        }
        for p in ALL_P {
            assert_eq!(Protagonist::from_code(p.code()), p);
        }
    }

    #[test]
    fn blocked_only_for_data_reasons_for_every_protagonist() {
        for p in ALL_P {
            let mut f = facts_ok();
            f.kind = Some(Kind::Vehicle);
            assert_eq!(verdict_for(1, p, &f, A).level, Level::Blocked);
            assert_eq!(verdict_for(1, p, &f, B).level, Level::Blocked);
            let mut f = facts_ok();
            f.key_resolves = Some(false);
            assert_eq!(verdict_for(1, p, &f, A).level, Level::Blocked);
            assert_eq!(verdict_for(1, p, &f, B).level, Level::Blocked);
            let mut f = facts_ok();
            f.meta_ped = Some(false);
            assert_eq!(verdict_for(1, p, &f, A).level, Level::Blocked);
            let mut f = facts_ok();
            f.kind = Some(Kind::Animal);
            assert_eq!(verdict_for(1, p, &f, A).level, Level::Blocked);
            let mut f = facts_ok();
            f.look_data = Some(false);
            assert_eq!(verdict_for(1, p, &f, A).level, Level::Blocked);
            // every block carries a sentence
            assert!(!verdict_for(1, p, &f, A).reason.is_empty());
        }
    }

    #[test]
    fn only_lucia_with_cs_vicki_appearance_replacement_works() {
        let f = facts_ok();
        assert_eq!(verdict_for(VICKI_KEY, Protagonist::Lucia, &f, A).level, Level::Works);
        // not other protagonists, not entity swap, not other keys
        assert_ne!(verdict_for(VICKI_KEY, Protagonist::Jason, &f, A).level, Level::Works);
        assert_ne!(verdict_for(VICKI_KEY, Protagonist::Unknown, &f, A).level, Level::Works);
        assert_ne!(verdict_for(VICKI_KEY, Protagonist::Lucia, &f, B).level, Level::Works);
        assert_ne!(verdict_for(THIRD_PARTY[0].1, Protagonist::Lucia, &f, A).level, Level::Works);
        for p in ALL_P {
            for k in [0u64, 7, LUCIA_KEY, JASON_KEY, u64::MAX] {
                assert_ne!(verdict_for(k, p, &facts_ok(), A).level, Level::Works);
            }
        }
        // the proven table is exactly one row
        assert_eq!(PROVEN.len(), 1);
    }

    #[test]
    fn likely_needs_measured_data_and_a_filed_hash_a_claim_or_a_sibling() {
        let mut f = facts_ok();
        // third-party claim, per its protagonist
        for &(p, k) in THIRD_PARTY.iter() {
            assert_eq!(verdict_for(k, p, &f, A).level, Level::Likely);
        }
        // the claim is per protagonist: Mandy on Jason is not Likely by claim
        assert_eq!(verdict_for(THIRD_PARTY[0].1, Protagonist::Jason, &f, A).level, Level::Experimental);
        // filed hash equal
        f.filed_hash_matches = Some(true);
        for p in [Protagonist::Lucia, Protagonist::Jason] {
            assert_eq!(verdict_for(0xabc, p, &f, A).level, Level::Likely);
        }
        // sibling: Works for Lucia on cs_vicki makes Jason x cs_vicki Likely
        assert_eq!(verdict_for(VICKI_KEY, Protagonist::Jason, &facts_ok(), A).level, Level::Likely);
        // unmeasured data stops Likely
        f.body_pieces_ok = None;
        assert_eq!(verdict_for(0xabc, Protagonist::Lucia, &f, A).level, Level::Experimental);
        let mut f = facts_ok();
        f.filed_hash_matches = Some(true);
        f.kind = None;
        assert_eq!(verdict_for(0xabc, Protagonist::Lucia, &f, A).level, Level::Experimental);
    }

    #[test]
    fn experimental_cases_never_refuse() {
        // gender marker mismatch, either protagonist
        for p in [Protagonist::Lucia, Protagonist::Jason] {
            let mut f = facts_ok();
            f.marker_matches = Some(false);
            f.filed_hash_matches = Some(true);
            assert_eq!(verdict_for(5, p, &f, A).level, Level::Experimental);
        }
        // Unknown protagonist: Experimental for an otherwise perfect model, and an arbitrary or unlisted key
        let mut f = facts_ok();
        f.filed_hash_matches = Some(true);
        assert_eq!(verdict_for(ARB, Protagonist::Unknown, &f, A).level, Level::Experimental);
        assert_eq!(verdict_for(ARB, Protagonist::Lucia, &ModelFacts::default(), A).level, Level::Experimental);
        // entity swap: Likely for a known character model, Experimental for an animal
        for p in ALL_P {
            assert_eq!(verdict_for(VICKI_KEY, p, &facts_ok(), B).level, Level::Likely);
            let mut f = facts_ok();
            f.kind = Some(Kind::Animal);
            f.meta_ped = Some(false);
            assert_eq!(verdict_for(1, p, &f, B).level, Level::Experimental);
        }
    }

    const ARB: u64 = 0x1234_5678_9abc_def0;

    #[test]
    fn apply_is_allowed_only_when_the_verdict_allows() {
        let v = |level| Verdict { level, reason: "x" };
        assert!(v(Level::Works).allows_apply(false) && v(Level::Likely).allows_apply(false));
        assert!(!v(Level::Experimental).allows_apply(false) && v(Level::Experimental).allows_apply(true));
        assert!(!v(Level::Blocked).allows_apply(true));
        // an unknown protagonist with an arbitrary model cannot apply without the experimental toggle
        let r = verdict_for(ARB, Protagonist::Unknown, &facts_ok(), A);
        assert!(!r.allows_apply(false));
    }
}
