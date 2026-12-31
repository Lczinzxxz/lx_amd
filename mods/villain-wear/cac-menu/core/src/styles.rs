//! Wear styles: the second half of an outfit pair (findings/CS-wear-styles.md). The game's outfit collection holds
//! `(item, variant)` pairs; the variant selects which drawable of the item's metaped record is drawn: a T-shirt tucked
//! or untucked or with rolled sleeves, a jacket open or closed, a hood up or down, a cap's second cut, a shoe's shaft
//! height. Variant 0x44E21C90 (`DEFAULT_PACK`) is the record's first element. Hair has a hidden-mesh variant
//! (`HAT_HAIR_VAR`, drawable `scextrahiddenpoly...`) that the game uses for hair under a hat.
//!
//! Loaded from `villain-wear-styles.tsv` beside the DLL (a copy of findings/CS-styles/item-variants.tsv). Plain
//! tab-separated text, `#` starts a comment line:
//!
//! `item(8 hex)  var(8 hex)  label(joaat dictionary word, may be empty; INFERRED)  drawable name(PROVEN)  source record`
//!
//! Only what can be drawn differently is offered: variants that map to the same drawable as an earlier one of the same
//! item are one style (the first is kept, the default variant first), hidden-mesh variants are never offered. Labels
//! come from the drawable name's cut tokens that differ between the item's styles (`tu` Tucked, `o` Open, `hu` Hood
//! up, `roll` Rolled sleeves, ...), then the joaat label column, then a neutral "Style N".

use crate::fasthash::{FastMap, FastSet};

use crate::catalog::{ParseError, MAX_ITEMS, MAX_LINE};
use crate::outfit::DEFAULT_PACK;

/// Hair (and beard) completely hidden (`joaat("hairhidden")`): drawable `scextrahiddenpoly_fr1_001_regular_ws00_full`.
pub const HAT_HAIR_VAR: u32 = 0x612d_31ea;
/// Hair adapted under a hat or cap (`joaat("hathairalt")`): non-hidden tucked/squashed hair mesh.
pub const HATHAIR_ALT_VAR: u32 = 0x93be_327e;
/// Hair adapted under a helmet (`joaat("helmethairalt")`): non-hidden helmet-tucked hair mesh.
pub const HELMETHAIR_ALT_VAR: u32 = 0xd04e_7876;
/// Hair adapted under a mask (`joaat("maskhairalt")`): non-hidden mask-tucked hair mesh.
pub const MASKHAIR_ALT_VAR: u32 = 0x5468_5207;

/// True for any automatic headwear-adaptation hair variant (`hairhidden`, `hathairalt`, `helmethairalt`, `maskhairalt`).
pub fn is_headwear_hair_var(var: u32) -> bool {
    matches!(var, HAT_HAIR_VAR | HATHAIR_ALT_VAR | HELMETHAIR_ALT_VAR | MASKHAIR_ALT_VAR)
}

/// Strongest headwear kind worn in a look, determining which hair adaptation variant the game uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum HeadwearKind {
    None = 0,
    Mask = 1,
    Hat = 2,
    Helmet = 3,
    FullMask = 4,
}
/// Most styles one item offers (the rest are dropped; the largest records have 10 drawables).
pub const MAX_STYLES: usize = 16;
/// Longest drawable name kept.
pub const MAX_DRAWABLE: usize = 256;
/// Catalog categories of headwear that hides the hair (the hair goes to `HAT_HAIR_VAR` while one is worn).
pub const HAIR_HIDING_CATEGORIES: [&str; 2] = ["Hats & Caps", "Helmets"];
/// Full-head fur/mascot masks that hide hair (`HAT_HAIR_VAR`) even though half-face masks in "Masks" do not: head-cover
/// meshes (`masksnovelty_*_059/060_hc_*`) and the Animal head masks. Face-cover masks (`masksnovelty_*_048_fc_*`, the
/// Rabbit masks) keep the hair (owner 12-13: "the front face masks can keep her hair").
pub const HAIR_HIDING_ITEMS: [u32; 9] = [
    0xf253_ef95, 0xc698_79c5, 0xed18_ae9d, 0x5e56_9f2f, 0xb6f2_da7a,
    0x86d1_eaad, 0xef7e_b545, 0x73a6_2cb1, 0xe97f_e5f6,
];
/// Catalog categories of hair that has a hat variant.
pub const HAIR_CATEGORIES: [&str; 1] = ["Hairstyles"];

/// One wear style of an item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Style {
    /// The variant for the outfit pair.
    pub var: u32,
    /// Readable label ("Tucked, long", "Open", "Hood up", "Style 2").
    pub label: String,
    /// The drawable the variant selects (proven name).
    pub drawable: String,
    /// Other variants of the item that select the same drawable (they mean this style).
    pub same: Vec<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct StyleTable {
    /// Items with two or more styles to offer, in table order (default first).
    styles: FastMap<u32, Vec<Style>>,
    /// Items with no element for the default variant (`DEFAULT_PACK`): the first variant the table lists for them
    /// (DO-fur-on-lucia.md: novelty shoes 7c92e429 / 37d14207 list only low_fh / mid_fh / calf variants, and a pair
    /// with the default variant is accepted but never worn, on Jason and Lucia alike).
    first_var: FastMap<u32, u32>,
    /// Items that have the hidden hat variant (`hairhidden` = `0x612d31ea`).
    hat_hair: FastSet<u32>,
    /// Items that have a non-hidden hat hair variant (`hathairalt` = `0x93be327e`).
    hathair_alt: FastSet<u32>,
    /// Items that have a non-hidden helmet hair variant (`helmethairalt` = `0xd04e7876`).
    helmethair_alt: FastSet<u32>,
    /// Items that have a non-hidden mask hair variant (`maskhairalt` = `0x54685207`).
    maskhair_alt: FastSet<u32>,
    rows: usize,
    skipped: usize,
}

/// One table row while the file is read: the texts are slices of it (copied only when they have capitals to lower).
struct Raw<'a> {
    var: u32,
    label: std::borrow::Cow<'a, str>,
    drawable: std::borrow::Cow<'a, str>,
    /// Other variants of the item that select the same drawable.
    same: Vec<u32>,
}

/// The trimmed text, lower-cased (as ASCII), borrowed when it has nothing to lower.
fn lowered(s: &str) -> std::borrow::Cow<'_, str> {
    let s = s.trim();
    if s.bytes().any(|b| b.is_ascii_uppercase()) {
        std::borrow::Cow::Owned(s.to_ascii_lowercase())
    } else {
        std::borrow::Cow::Borrowed(s)
    }
}

fn hex32(s: &str) -> Option<u32> {
    let s = s.trim();
    let s = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s);
    if s.is_empty() || s.len() > 8 {
        return None;
    }
    u32::from_str_radix(s, 16).ok()
}

impl StyleTable {
    pub fn new() -> StyleTable {
        StyleTable::default()
    }

    /// Parses the table. A bad item or variant hash, a missing field, an over-long line or too many rows is an error
    /// (nothing is loaded); an over-long or control-character drawable name is skipped and counted.
    pub fn from_tsv(text: &str) -> Result<StyleTable, ParseError> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut raw: FastMap<u32, Vec<Raw>> = FastMap::default();
        let mut t = StyleTable::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.trim_end_matches('\r');
            if line.len() > MAX_LINE {
                return Err(ParseError { line: n + 1, what: "line too long" });
            }
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            t.rows += 1;
            if t.rows > MAX_ITEMS {
                return Err(ParseError { line: n + 1, what: "too many rows" });
            }
            let mut fields = line.splitn(6, '\t');
            let (Some(f0), Some(f1), Some(f2), Some(f3)) = (fields.next(), fields.next(), fields.next(), fields.next()) else {
                return Err(ParseError { line: n + 1, what: "fewer than 4 fields" });
            };
            let item = hex32(f0).ok_or(ParseError { line: n + 1, what: "bad item hash" })?;
            let var = hex32(f1).ok_or(ParseError { line: n + 1, what: "bad variant hash" })?;
            let drawable = lowered(f3);
            let label = lowered(f2);
            if drawable.is_empty() || drawable.len() > MAX_DRAWABLE || drawable.chars().any(|c| c.is_control()) || label.len() > MAX_DRAWABLE || label.chars().any(|c| c.is_control()) {
                t.skipped += 1;
                continue;
            }
            if var == HAT_HAIR_VAR {
                t.hat_hair.insert(item);
            } else if !is_hidden_drawable(&drawable) {
                match var {
                    HATHAIR_ALT_VAR => {
                        t.hathair_alt.insert(item);
                    }
                    HELMETHAIR_ALT_VAR => {
                        t.helmethair_alt.insert(item);
                    }
                    MASKHAIR_ALT_VAR => {
                        t.maskhair_alt.insert(item);
                    }
                    _ => {}
                }
            }
            let list = raw.entry(item).or_default();
            if list.iter().any(|r| r.var == var) {
                continue; // a repeated pair: the first row wins
            }
            if list.len() < 4 * MAX_STYLES {
                list.push(Raw { var, label, drawable, same: Vec::new() });
            }
        }
        // (each item stands alone, so the order they are taken in changes nothing)
        let mut shown: Vec<Raw> = Vec::new();
        for (item, mut list) in raw {
            if !list.is_empty() && !list.iter().any(|r| r.var == DEFAULT_PACK) {
                if let Some(r) = list.iter().find(|r| r.var != HAT_HAIR_VAR && !is_hidden_drawable(&r.drawable)) {
                    t.first_var.insert(item, r.var);
                }
            }
            // the default variant first (it is what a pair without a chosen style draws)
            if let Some(i) = list.iter().position(|r| r.var == DEFAULT_PACK) {
                list[..=i].rotate_right(1);
            }
            shown.clear();
            for r in list {
                if is_hidden_drawable(&r.drawable) {
                    continue;
                }
                if let Some(s) = shown.iter_mut().find(|s| s.drawable == r.drawable) {
                    s.same.push(r.var);
                    continue;
                }
                if shown.len() < MAX_STYLES {
                    shown.push(r);
                }
            }
            // most items offer one drawable only: nothing of theirs is kept
            if shown.len() < 2 {
                continue;
            }
            let drawables: Vec<&str> = shown.iter().map(|s| &*s.drawable).collect();
            let joaat: Vec<&str> = shown.iter().map(|s| &*s.label).collect();
            let labels = style_labels(&drawables, &joaat);
            let styles: Vec<Style> = shown
                .drain(..)
                .zip(labels)
                .map(|(s, label)| Style { var: s.var, label, drawable: s.drawable.into_owned(), same: s.same })
                .collect();
            t.styles.insert(item, styles);
        }
        Ok(t)
    }

    /// The item's styles when it has two or more to offer (else empty).
    pub fn styles(&self, item: u32) -> &[Style] {
        self.styles.get(&item).map_or(&[], |v| v.as_slice())
    }

    /// The variant to send instead of the default one for an item whose record has no default element (None: the
    /// item has one, or the table does not list the item).
    pub fn no_default_var(&self, item: u32) -> Option<u32> {
        self.first_var.get(&item).copied()
    }

    /// The item has the hidden hat variant (`HAT_HAIR_VAR` = `hairhidden`).
    pub fn has_hat_hair(&self, item: u32) -> bool {
        self.hat_hair.contains(&item)
    }

    /// Game-accurate hair variation for `item` under `hw`:
    /// - `FullMask` (full-head fur/mascot masks): `hairhidden` (`0x612d31ea`)
    /// - `Helmet`: `helmethairalt` (`0xd04e7876`) if non-hidden, else `hairhidden` (`0x612d31ea`)
    /// - `Hat` (Hats & Caps): `hathairalt` (`0x93be327e`) if non-hidden, else `None` (keeps base hair, never bald)
    /// - `Mask` (regular masks): `maskhairalt` (`0x54685207`) if non-hidden, else `None`
    pub fn headwear_hair_var(&self, item: u32, hw: HeadwearKind) -> Option<u32> {
        match hw {
            HeadwearKind::FullMask => self.hat_hair.contains(&item).then_some(HAT_HAIR_VAR),
            HeadwearKind::Helmet => {
                if self.helmethair_alt.contains(&item) {
                    Some(HELMETHAIR_ALT_VAR)
                } else if self.hat_hair.contains(&item) {
                    Some(HAT_HAIR_VAR)
                } else {
                    None
                }
            }
            HeadwearKind::Hat => self.hathair_alt.contains(&item).then_some(HATHAIR_ALT_VAR),
            HeadwearKind::Mask => self.maskhair_alt.contains(&item).then_some(MASKHAIR_ALT_VAR),
            HeadwearKind::None => None,
        }
    }

    /// Which of the item's styles a pair's variant draws: 0 or the default variant = the first style; a variant
    /// that maps to the same drawable as a style = that style. None: the item offers no styles, or the variant is not
    /// one of them (the hat variant, or one this table does not list).
    pub fn style_index(&self, item: u32, var: u32) -> Option<usize> {
        let s = self.styles(item);
        if s.is_empty() {
            return None;
        }
        if var == 0 || var == DEFAULT_PACK {
            return Some(s.iter().position(|x| x.var == DEFAULT_PACK || x.same.contains(&DEFAULT_PACK)).unwrap_or(0));
        }
        s.iter().position(|x| x.var == var || x.same.contains(&var))
    }

    /// The item offers `var` as a style (or as a variant of the same drawable as one).
    pub fn offers(&self, item: u32, var: u32) -> bool {
        self.style_index(item, var).is_some()
    }

    /// Items with two or more styles.
    pub fn len(&self) -> usize {
        self.styles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.styles.is_empty() && self.hat_hair.is_empty()
    }

    /// Items with the hat variant.
    pub fn hat_hair_count(&self) -> usize {
        self.hat_hair.len()
    }

    /// Data rows read (comments and blank lines not counted).
    pub fn rows(&self) -> usize {
        self.rows
    }

    /// Rows skipped (bad drawable or label text).
    pub fn skipped(&self) -> usize {
        self.skipped
    }
}

/// A hidden-mesh drawable (hair under a hat): never offered as a style.
pub fn is_hidden_drawable(d: &str) -> bool {
    d.starts_with("scextrahiddenpoly")
}

/// The cut tokens of a drawable name and its garment word: the tokens after `fr1_NNN` / `mr1_NNN` (the garment word
/// is the token before them), e.g. `tshirtcrewneck_fr1_000_slim_cc_tu_long_full` -> ("tshirtcrewneck", [slim, cc, tu,
/// long, full]). Without that marker every token is a cut token and the garment is the first.
pub fn cut_tokens(drawable: &str) -> (String, Vec<String>) {
    let (garment, toks) = cut_tokens_ref(drawable);
    (garment.to_string(), toks.iter().map(|s| s.to_string()).collect())
}

/// `cut_tokens` as slices of the name.
fn cut_tokens_ref(drawable: &str) -> (&str, Vec<&str>) {
    let t: Vec<&str> = drawable.split('_').filter(|x| !x.is_empty()).collect();
    let marker = t.windows(2).position(|w| {
        let a = w[0].as_bytes();
        a.len() >= 3 && (a[0] == b'f' || a[0] == b'm') && a[1] == b'r' && a[2..].iter().all(u8::is_ascii_digit) && !w[1].is_empty() && w[1].bytes().all(|b| b.is_ascii_digit())
    });
    match marker {
        Some(i) => (if i > 0 { t[i - 1] } else { "" }, t[i + 2..].to_vec()),
        None => (t.first().copied().unwrap_or(""), t),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Top,
    Bottom,
    Feet,
    Other,
}

fn kind_of(garment: &str) -> Kind {
    const FEET: [&str; 10] = ["shoe", "boot", "sneaker", "sandal", "heel", "flipflop", "sock", "loafer", "slipper", "trainer"];
    const BOTTOM: [&str; 7] = ["pants", "jeans", "shorts", "skirt", "trouser", "legging", "jogger"];
    const TOP: [&str; 19] = ["shirt", "hoodie", "jacket", "coat", "blazer", "tanktop", "top", "polo", "sweater", "cardigan", "jumper", "vest", "gilet", "parka", "dress", "bodysuit", "blouse", "crop", "sweat"];
    if FEET.iter().any(|w| garment.contains(w)) {
        Kind::Feet
    } else if BOTTOM.iter().any(|w| garment.contains(w)) {
        Kind::Bottom
    } else if TOP.iter().any(|w| garment.contains(w)) {
        Kind::Top
    } else {
        Kind::Other
    }
}

/// The word for one cut token of a drawable name; None = a token with no known meaning (fit, collar code, cut
/// number `ws01`, `alt_00`).
fn token_word(tok: &str, kind: &mut impl FnMut() -> Kind) -> Option<&'static str> {
    Some(match tok {
        "tu" => "tucked",
        "un" => "untucked",
        "ht" => "half tucked",
        "o" => "open",
        "c" => "closed",
        "hu" => "hood up",
        "hd" => "hood down",
        "roll" if kind() == Kind::Top => "rolled sleeves",
        "roll" => "rolled up",
        "tied" => "tied",
        "tieup" => "tied up",
        "long" if kind() == Kind::Top => "long",
        "long" => "full length",
        "mid" if kind() == Kind::Feet => "mid height",
        "mid" => "mid length",
        "short" => "short",
        "low" if kind() == Kind::Feet => "low",
        "calf" => "calf height",
        "high" if kind() == Kind::Feet => "high",
        "ankle" => "ankle",
        "knee" => "knee high",
        "cropped" => "cropped",
        "raised" => "raised",
        "up" => "up",
        "down" => "down",
        _ => return None,
    })
}

/// Words of the joaat label column (INFERRED dictionary matches): `tucked_long_tshirt` -> tucked, long.
fn label_words(label: &str) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for w in label.split('_') {
        let word = match w {
            "open" => "open",
            "closed" => "closed",
            "tucked" => "tucked",
            "untucked" => "untucked",
            "hoodup" => "hood up",
            "hooddown" => "hood down",
            "rolled" => "rolled",
            "raised" => "raised",
            "down" => "down",
            "up" => "up",
            "tieup" => "tied up",
            "long" => "long",
            "short" => "short",
            "mid" => "mid length",
            "pulled" => "pulled",
            _ => continue,
        };
        if !out.contains(&word) {
            out.push(word);
        }
    }
    out
}

fn sentence(words: &[&str]) -> String {
    let s = words.join(", ");
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => s,
    }
}

/// Labels for one item's styles (`drawables` in table order, default first; `joaat` the label column, may be
/// empty). Each label names what differs between the styles: the drawable's cut tokens that are not shared by all of
/// them, in name order, else the label column's words, else "Style N" (N = its place, from 1). Labels are unique: a
/// repeated one becomes "Style N".
pub fn style_labels(drawables: &[&str], joaat: &[&str]) -> Vec<String> {
    let cut: Vec<(&str, Vec<&str>)> = drawables.iter().map(|d| cut_tokens_ref(d)).collect();
    let common: Vec<&str> = cut.first().map(|(_, t)| t.iter().copied().filter(|x| cut.iter().all(|(_, o)| o.contains(x))).collect()).unwrap_or_default();
    let mut out: Vec<String> = Vec::with_capacity(drawables.len());
    for (i, (garment, toks)) in cut.iter().enumerate() {
        // the garment's kind is worked out only for the few tokens that read differently by it
        let mut kind = || kind_of(garment);
        let mut words: Vec<&str> = Vec::new();
        for t in toks.iter().filter(|t| !common.contains(t)) {
            if let Some(w) = token_word(t, &mut kind) {
                if !words.contains(&w) {
                    words.push(w);
                }
            }
        }
        if words.is_empty() {
            words = label_words(joaat.get(i).copied().unwrap_or(""));
        }
        let label = if words.is_empty() { format!("Style {}", i + 1) } else { sentence(&words) };
        out.push(label);
    }
    for i in 1..out.len() {
        if out[..i].contains(&out[i]) {
            out[i] = format!("Style {}", i + 1);
        }
    }
    out
}

/// The `(item, variant)` choices the headwear of a look makes for its hair (owner 12-11: "hats are worn but hidden": the
/// full hair was drawn over the hat). With a hair-hiding hat or helmet in `look`, every hair item there that has the
/// hat variant gets `HAT_HAIR_VAR`; without one, none does. Returns (headwear on, hair items with the hat variant).
pub fn hat_hair(look: &[u32], cat: &mut dyn FnMut(u32) -> Option<String>, has_hat_hair: &dyn Fn(u32) -> bool) -> (bool, Vec<u32>) {
    let mut hat = false;
    let mut hair = Vec::new();
    for &i in look {
        if HAIR_HIDING_ITEMS.contains(&i) {
            hat = true;
            continue;
        }
        match cat(i) {
            Some(c) if HAIR_HIDING_CATEGORIES.contains(&c.as_str()) => hat = true,
            Some(c) if HAIR_CATEGORIES.contains(&c.as_str()) && has_hat_hair(i) => {
                if !hair.contains(&i) {
                    hair.push(i);
                }
            }
            _ => {}
        }
    }
    (hat, hair)
}

/// Resolves game-accurate headwear hair variations for a look: determines the strongest `HeadwearKind` present
/// (`FullMask > Helmet > Hat > Mask > None`), collects all hairstyles in `look`, and returns `(hw, resolved_pairs, all_hair)`.
pub fn headwear_hair(
    look: &[u32],
    cat: &mut dyn FnMut(u32) -> Option<String>,
    resolve: &dyn Fn(u32, HeadwearKind) -> Option<u32>,
) -> (HeadwearKind, Vec<(u32, u32)>, Vec<u32>) {
    let mut hw = HeadwearKind::None;
    let mut hair = Vec::new();
    for &i in look {
        if HAIR_HIDING_ITEMS.contains(&i) {
            hw = hw.max(HeadwearKind::FullMask);
            continue;
        }
        match cat(i).as_deref() {
            Some("Helmets") => hw = hw.max(HeadwearKind::Helmet),
            Some("Hats & Caps") => hw = hw.max(HeadwearKind::Hat),
            Some("Masks") => hw = hw.max(HeadwearKind::Mask),
            Some(c) if HAIR_CATEGORIES.contains(&c) => {
                if !hair.contains(&i) {
                    hair.push(i);
                }
            }
            _ => {}
        }
    }
    let mut pairs = Vec::new();
    if hw != HeadwearKind::None {
        for &h in &hair {
            if let Some(v) = resolve(h, hw) {
                pairs.push((h, v));
            }
        }
    }
    (hw, pairs, hair)
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: &str = "# item\tvar\tlabel\tdrawable\tsource\n\
4b470893\t44e21c90\tbase\ttshirtcrewneck_fr1_000_slim_cc_un_long_full\t1\n\
4b470893\t7374b376\ttucked_long_tshirt\ttshirtcrewneck_fr1_000_slim_cc_tu_long_full\t1\n\
4b470893\tf8a80346\ttucked_mid_tshirt\ttshirtcrewneck_fr1_000_slim_cc_tu_mid_full\t1\n\
4b470893\t8b0d4335\tuntucked_rolled_tshirt\ttshirtcrewneck_fr1_000_slim_cc_un_roll_full\t1\n\
de432000\t668eb5c3\t\tjacketbomber_fr1_000_regular_c_hl_long_full\t2\n\
de432000\t44e21c90\tbase\tjacketbomber_fr1_000_regular_o_hl_long_full\t2\n\
a4d4c2d6\ta03cdd16\thoodup\thoodiezip_fr1_002_regular_c_hu_long_full\t3\n\
a4d4c2d6\t9ed83011\thooddown\thoodiezip_fr1_002_regular_c_hd_long_full\t3\n\
a4d4c2d6\td859b1dc\topen_hooddown\thoodiezip_fr1_002_regular_o_hd_long_full\t3\n\
a4d4c2d6\tfe3c0583\topen_hoodup\thoodiezip_fr1_002_regular_o_hu_long_full\t3\n\
a21aa81f\t44e21c90\tbase\thatcapcasual_fr1_000_regular_ws00_full\t4\n\
a21aa81f\t1465a09b\t\thatcapcasual_fr1_000_regular_ws01_full\t4\n\
a21aa81f\te8cddf6b\t\thatcapcasual_fr1_000_regular_ws00_full\t4\n\
4341f9ad\t44e21c90\tbase\tbootscasual_fr1_000_mid_mh_full\t5\n\
4341f9ad\t6fa34840\tleft\tbootscasual_fr1_000_mid_mh_full\t5\n\
a238d55d\t44e21c90\tbase\thairbob_fr1_000_straight_l06_non_sr_n_full\t6\n\
a238d55d\t612d31ea\t\tscextrahiddenpoly_fr1_001_regular_ws00_full\t6\n";

    #[test]
    fn parses_the_research_rows() {
        let t = StyleTable::from_tsv(T).unwrap();
        assert_eq!(t.rows(), 17);
        assert_eq!(t.skipped(), 0);
        // shirt, jacket, hoodie, cap: boots have one drawable, the hair only its hidden variant
        assert_eq!(t.len(), 4);
        let tee: Vec<(u32, &str)> = t.styles(0x4b47_0893).iter().map(|s| (s.var, s.label.as_str())).collect();
        assert_eq!(tee, vec![(DEFAULT_PACK, "Untucked, long"), (0x7374_b376, "Tucked, long"), (0xf8a8_0346, "Tucked, mid length"), (0x8b0d_4335, "Untucked, rolled sleeves")]);
        // the default variant goes first even when the table lists it later
        let jacket: Vec<(u32, &str)> = t.styles(0xde43_2000).iter().map(|s| (s.var, s.label.as_str())).collect();
        assert_eq!(jacket, vec![(DEFAULT_PACK, "Open"), (0x668e_b5c3, "Closed")]);
        let hood: Vec<&str> = t.styles(0xa4d4_c2d6).iter().map(|s| s.label.as_str()).collect();
        assert_eq!(hood, vec!["Closed, hood up", "Closed, hood down", "Open, hood down", "Open, hood up"]);
        // a cut number has no known meaning: neutral labels
        let cap: Vec<(u32, &str)> = t.styles(0xa21a_a81f).iter().map(|s| (s.var, s.label.as_str())).collect();
        assert_eq!(cap, vec![(DEFAULT_PACK, "Style 1"), (0x1465_a09b, "Style 2")]);
        assert!(t.styles(0x4341_f9ad).is_empty(), "left / right of one drawable are not styles");
        assert!(t.styles(0xa238_d55d).is_empty(), "the hidden hair variant is never offered");
        assert!(t.has_hat_hair(0xa238_d55d));
        assert!(!t.has_hat_hair(0x4b47_0893));
        assert_eq!(t.hat_hair_count(), 1);
    }

    #[test]
    fn style_index_maps_default_zero_and_same_drawable() {
        let t = StyleTable::from_tsv(T).unwrap();
        assert_eq!(t.style_index(0x4b47_0893, 0), Some(0));
        assert_eq!(t.style_index(0x4b47_0893, DEFAULT_PACK), Some(0));
        assert_eq!(t.style_index(0x4b47_0893, 0x8b0d_4335), Some(3));
        assert_eq!(t.style_index(0x4b47_0893, 0x1234), None);
        // e8cddf6b draws the same ws00 cut as the default
        assert_eq!(t.style_index(0xa21a_a81f, 0xe8cd_df6b), Some(0));
        assert!(t.offers(0xa21a_a81f, 0x1465_a09b));
        assert_eq!(t.style_index(0x4341_f9ad, DEFAULT_PACK), None);
        // an item without the default variant: the first listed style stands for it
        let t2 = StyleTable::from_tsv("1\taa\t\tshirtcasual_fr1_000_slim_c_oc_tu_roll_full\tx\n1\tbb\t\tshirtcasual_fr1_000_slim_o_oc_un_tied_full\tx\n").unwrap();
        assert_eq!(t2.style_index(1, DEFAULT_PACK), Some(0));
        let l: Vec<&str> = t2.styles(1).iter().map(|s| s.label.as_str()).collect();
        assert_eq!(l, vec!["Closed, tucked, rolled sleeves", "Open, untucked, tied"]);
    }

    #[test]
    fn labels_fall_back_to_the_label_column_then_neutral() {
        assert_eq!(style_labels(&["a_fr1_000_x_ws00", "a_fr1_000_x_ws01"], &["", "raised"]), vec!["Style 1", "Raised"]);
        assert_eq!(style_labels(&["a_fr1_000_x_ws00", "a_fr1_000_x_ws01", "a_fr1_000_x_ws02"], &["", "", ""]), vec!["Style 1", "Style 2", "Style 3"]);
        // shoes: shaft heights
        assert_eq!(style_labels(&["shoessneakers_fr1_000_low_fh_full", "shoessneakers_fr1_000_mid_fh_full", "shoessneakers_fr1_000_calf_fh_full"], &[]), vec!["Low", "Mid height", "Calf height"]);
        // a repeated label becomes neutral
        assert_eq!(style_labels(&["a_fr1_000_tu_ws00", "a_fr1_000_tu_ws01", "a_fr1_000_un_ws00"], &[]), vec!["Tucked", "Style 2", "Untucked"]);
        // no marker: every token counts
        assert_eq!(cut_tokens("player_x_tu").1, vec!["player", "x", "tu"]);
        assert_eq!(cut_tokens("player_story000_00_jacketbomber_fr1_000_loose_c_hl_long_full").0, "jacketbomber");
    }

    #[test]
    fn hostile_input_is_refused_or_bounded() {
        assert!(StyleTable::from_tsv("zz\t44e21c90\t\td\tx\n").is_err());
        assert!(StyleTable::from_tsv("1\t123456789\t\td\tx\n").is_err());
        assert!(StyleTable::from_tsv("1\t2\n").is_err());
        let long = format!("1\t2\t\t{}\tx\n", "a".repeat(MAX_LINE + 1));
        assert!(StyleTable::from_tsv(&long).is_err());
        let t = StyleTable::from_tsv(&format!("1\t2\t\t{}\tx\n1\t3\t\tb\u{7}c\tx\n", "a".repeat(MAX_DRAWABLE + 1))).unwrap();
        assert_eq!(t.skipped(), 2);
        assert!(t.is_empty());
        // many variants of one item: at most MAX_STYLES offered
        let many: String = (0..40).map(|i| format!("5\t{:08x}\t\tx_fr1_000_ws{i:02}\ts\n", i + 1)).collect();
        assert_eq!(StyleTable::from_tsv(&many).unwrap().styles(5).len(), MAX_STYLES);
        // a repeated pair keeps its first row; BOM and CRLF are fine
        let t = StyleTable::from_tsv("\u{feff}6\t44e21c90\t\ta_fr1_000_tu\ts\r\n6\t44e21c90\t\ta_fr1_000_un\ts\r\n6\t7\t\ta_fr1_000_un\ts\r\n").unwrap();
        assert_eq!(t.styles(6).iter().map(|s| s.label.as_str()).collect::<Vec<_>>(), vec!["Tucked", "Untucked"]);
    }

    #[test]
    fn hat_hair_needs_headwear_and_the_hair_variant() {
        let cat = |i: u32| -> Option<String> {
            Some(match i {
                1 => "Hats & Caps",
                2 => "Hairstyles",
                3 => "Hairstyles",
                4 => "Helmets",
                5 => "Masks",
                _ => return None,
            }
            .to_string())
        };
        let has = |i: u32| i == 2;
        assert_eq!(hat_hair(&[1, 2, 3], &mut |i| cat(i), &has), (true, vec![2]));
        assert_eq!(hat_hair(&[4, 2], &mut |i| cat(i), &has), (true, vec![2]));
        assert_eq!(hat_hair(&[5, 2], &mut |i| cat(i), &has), (false, vec![2]), "a mask is not listed as hiding the hair");
        assert_eq!(hat_hair(&[2, 3], &mut |i| cat(i), &has), (false, vec![2]));
        assert_eq!(hat_hair(&[], &mut |i| cat(i), &has), (false, vec![]));
    }

    #[test]
    fn headwear_hair_resolves_game_alt_variants_per_headwear_kind() {
        let tsv = "\
10000001\t44e21c90\tbase\thairlong_fr1_000_full\t1\n\
10000001\t93be327e\t\thairlong_fr1_000_hat\t1\n\
10000001\td04e7876\t\thairponytail_fr1_000_full\t1\n\
10000001\t54685207\t\thairbun_fr1_000_full\t1\n\
10000001\t612d31ea\t\tscextrahiddenpoly_fr1_001_regular_ws00_full\t1\n\
10000002\t44e21c90\tbase\thairshort_mr1_000_full\t2\n\
10000002\t612d31ea\t\tscextrahiddenpoly_mr1_000_regular_ws00_full\t2\n";
        let st = StyleTable::from_tsv(tsv).unwrap();
        let (long, short) = (0x1000_0001, 0x1000_0002);
        // Long hair uses dedicated non-hidden alt variants for Hat / Helmet / Mask, and hairhidden for FullMask
        assert_eq!(st.headwear_hair_var(long, HeadwearKind::Hat), Some(HATHAIR_ALT_VAR));
        assert_eq!(st.headwear_hair_var(long, HeadwearKind::Helmet), Some(HELMETHAIR_ALT_VAR));
        assert_eq!(st.headwear_hair_var(long, HeadwearKind::Mask), Some(MASKHAIR_ALT_VAR));
        assert_eq!(st.headwear_hair_var(long, HeadwearKind::FullMask), Some(HAT_HAIR_VAR));
        assert_eq!(st.headwear_hair_var(long, HeadwearKind::None), None);
        // Short hair without hathairalt keeps normal hair under Hat / Mask (never bald), hides under Helmet / FullMask
        assert_eq!(st.headwear_hair_var(short, HeadwearKind::Hat), None);
        assert_eq!(st.headwear_hair_var(short, HeadwearKind::Mask), None);
        assert_eq!(st.headwear_hair_var(short, HeadwearKind::Helmet), Some(HAT_HAIR_VAR));
        assert_eq!(st.headwear_hair_var(short, HeadwearKind::FullMask), Some(HAT_HAIR_VAR));
    }

    /// The research table, when present beside the crate (findings/CS-styles/item-variants.tsv): it parses, and the
    /// owner's examples come out labelled.
    #[test]
    fn the_research_table_parses_when_present() {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../findings/CS-styles/item-variants.tsv");
        let Ok(text) = std::fs::read_to_string(p) else { return };
        let t = StyleTable::from_tsv(&text).unwrap();
        assert!(t.len() > 3000, "{} items with styles", t.len());
        assert!(t.hat_hair_count() > 500);
        assert_eq!(t.styles(0x4b47_0893).len(), 4);
        assert!(t.styles(0xa4d4_c2d6).iter().any(|s| s.label == "Open, hood up"));
        // novelty shoes: no default element (DO-fur-on-lucia.md)
        assert_eq!(t.no_default_var(0x7c92_e429), Some(0x1e2f_0834));
        assert_eq!(t.no_default_var(0x37d1_4207), Some(0x1e2f_0834));
        assert_eq!(t.no_default_var(0x4b47_0893), None);
    }

    #[test]
    fn no_default_var_only_for_items_without_the_default_element() {
        let text = "7c92e429\t1e2f0834\t\tshoesnovelty_mr1_000_low_fh_full\t7c92e429\n\
7c92e429\t3d26f8c9\t\tshoesnovelty_mr1_000_low_fh_full\t7c92e429\n\
918a3c27\t44e21c90\tbase\tbeltattachmentnovelty_mr1_000_large_ws00_full\t5e478c3c\n\
11111111\t612d31ea\t\tscextrahiddenpoly_fr1_001_regular_ws00_full\t1\n\
11111111\t22222222\t\thair_fr1_001_full\t1\n";
        let t = StyleTable::from_tsv(text).unwrap();
        assert_eq!(t.no_default_var(0x7c92_e429), Some(0x1e2f_0834), "first listed variant");
        assert_eq!(t.no_default_var(0x918a_3c27), None, "has the default element");
        assert_eq!(t.no_default_var(0x1111_1111), Some(0x2222_2222), "never the hidden hat variant");
        assert_eq!(t.no_default_var(0x3333_3333), None, "not listed");
    }
}
