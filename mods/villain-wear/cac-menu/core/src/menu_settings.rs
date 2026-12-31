//! The menu's Settings page (owner 12-11): a small, generic list of options, each a toggle or a stepped range. The
//! values start from the render config (villain-wear-render.txt, same keys: the defaults), then the settings file
//! (villain-wear-settings.txt beside the DLL, `key = value` lines, written by the menu) overrides them. The menu
//! changes them live through `ui_set` / `ui_step`; the DLL reads `snapshot()` every scan and writes the file when the
//! version moved. Nothing here touches the game or the disk.
//!
//! Options today (owner 12-11): fur hostility for ordinary NPCs and for law enforcement, and the existing wildlife
//! aggro (furry_aggro), each with its own radius. New options join `DEFS`; the page draws whatever is listed.

use std::sync::{LazyLock, Mutex, MutexGuard};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// 0 = off, 1 = on.
    Toggle,
    /// A number kept within min..=max; the menu moves it by `step`. With `labels`, value n is shown as `labels[n]`
    /// (a choice of a few named states).
    Range { min: f32, max: f32, step: f32, unit: &'static str, labels: &'static [&'static str] },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Def {
    pub key: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: Kind,
    pub default: f32,
}

const RADIUS: Kind = Kind::Range { min: 5.0, max: 50.0, step: 5.0, unit: "m", labels: &[] };

/// Index of each option in `DEFS` (and in `Values`).
pub const NPC: usize = 0;
pub const NPC_RADIUS: usize = 1;
pub const POLICE: usize = 2;
pub const POLICE_RADIUS: usize = 3;
pub const WILDLIFE: usize = 4;
pub const WILDLIFE_RADIUS: usize = 5;
/// Mask vignette (owner 12-11, dll/src/mask_vignette*.rs): only in first person with a mask on; off by default.
pub const MASK_VIGNETTE: usize = 6;
pub const MASK_VIGNETTE_STRENGTH: usize = 7;
pub const MASK_VIGNETTE_MESH: usize = 8;
/// Opt-out for the Fur tab on the left rail; on by default.
pub const SHOW_FUR_TAB: usize = 9;
/// The built-in Protagonist Swap's options: shown only while it runs, and kept in the settings file by it (its
/// `story_` lines), not by `to_text`.
pub const STORY_SWAP_PLACES: usize = 10;
pub const STORY_LUCIA_MOVES: usize = 11;
pub const STORY_JASON_MOVES: usize = 12;
/// NSFWear's content on or off (owner 12-18): off by default, turned on here; the
/// page lists it only while the add-on is installed.
pub const NSFW: usize = 13;
/// Random look rules (one per group the Random look button touches): Random, Always keep, Never change.
pub const RANDOM_HAIR: usize = 14;
pub const RANDOM_TOPS: usize = 15;
pub const RANDOM_BOTTOMS: usize = 16;
pub const RANDOM_SHOES: usize = 17;
pub const RANDOM_COVERING: usize = 18;
/// Keep It On and Match Body (Kerosene 0.14.0-alpha, MIT): a look swap is put back when the game dresses the lead
/// again; a copied or picked look goes on the lead of its body.
pub const KEEP_IT_ON: usize = 19;
pub const MATCH_BODY: usize = 20;
/// Studio portrait camera (soft background, focus on the section) and neutral studio lamps; both on by default.
pub const STUDIO_PORTRAIT: usize = 21;
pub const STUDIO_LIGHTS: usize = 22;
/// Identical styles the game draws the same show as one card (ExtendedShops 1.1.2 duplicate list); on by default.
pub const MERGE_STYLES: usize = 23;
/// Wider body slider ranges; a size below the usual floor shows only while the character is dressed. Off by default.
pub const EXPERIMENTAL_SLIDERS: usize = 24;
/// How angry people and police get at the fur (owner 12-20): 25% (the default) is the mixed reactions as they were.
pub const FUR_ANGER: usize = 25;
/// Random look rule for accessories (glasses, jewelry, watches, gloves, bags).
pub const RANDOM_ACCESSORIES: usize = 26;
/// How many cards the item browser shows side by side.
pub const CARDS_PER_ROW: usize = 27;
/// Keep Wear look locked instead of letting missions, trunk, wardrobe, mirror, salon & stores update it (off by
/// default: Wear items still stay through cutscenes, while normal in-game changes update properly).
pub const KEEP_WEAR_LOOK: usize = 28;
pub const COUNT: usize = 29;
/// A lead's fighting moves with the character's body: theirs own, the other lead's, or the character's.
const MOVES: Kind = Kind::Range { min: 0.0, max: 2.0, step: 1.0, unit: "", labels: &["Own", "Other lead's", "Character's"] };

const PER_ROW: Kind = Kind::Range { min: 3.0, max: 5.0, step: 1.0, unit: "", labels: &["3 wide", "4 wide", "5 wide"] };
const RULE: Kind = Kind::Range { min: 0.0, max: 2.0, step: 1.0, unit: "", labels: &["Random", "Always keep", "Never change"] };
const PERCENT: Kind = Kind::Range { min: 0.0, max: 100.0, step: 10.0, unit: "%", labels: &[] };
/// Fur hostility, kept as the 0..=100 % anger the reactions scale by, in five named levels.
const FUR_LEVELS: Kind =
    Kind::Range { min: 0.0, max: 100.0, step: 25.0, unit: "", labels: &["Calm", "Wary", "Hostile", "Furious", "Riot"] };
/// What each Fur hostility level does (`fur_hostility_logic`: fight, call and armed shares, cops harassing, pacing).
const FUR_LEVEL_HELP: [&str; 5] = [
    "People stare or keep away; nobody calls the cops",
    "A few people fight, some call the cops, cops hassle you",
    "About 1 in 5 people fight you; armed ones may draw",
    "About 2 in 5 fight you; many others call the cops",
    "Most people fight or call the cops, and react fast",
];

pub const DEFS: [Def; COUNT] = [
    Def { key: "furry_hostility_npc", label: "NPC aggro", help: "People who see you in fur react; some pick a fight", kind: Kind::Toggle, default: 0.0 },
    Def { key: "furry_hostility_npc_radius_m", label: "NPC radius", help: "How far people notice the fur (line of sight)", kind: RADIUS, default: 20.0 },
    Def { key: "furry_hostility_police", label: "Law enforcement aggro", help: "Police who see you in fur harass you; one star", kind: Kind::Toggle, default: 0.0 },
    Def { key: "furry_hostility_police_radius_m", label: "Law enforcement radius", help: "How far police notice the fur (line of sight)", kind: RADIUS, default: 30.0 },
    Def { key: "furry_aggro", label: "Wildlife aggro", help: "Predators that see you in fur attack", kind: Kind::Toggle, default: 0.0 },
    Def { key: "furry_aggro_radius_m", label: "Wildlife radius", help: "How far predators notice the fur (line of sight)", kind: RADIUS, default: 15.0 },
    Def { key: "mask_vignette", label: "Mask vignette", help: "In first person, a mask or mascot head narrows the view", kind: Kind::Toggle, default: 0.0 },
    Def { key: "mask_vignette_strength", label: "Mask vignette strength", help: "How dark the mask's edge is", kind: PERCENT, default: 60.0 },
    Def { key: "mask_vignette_mesh", label: "Mask eye mesh", help: "The fabric screen in a mascot head's eye openings", kind: PERCENT, default: 50.0 },
    Def { key: "show_fur_tab", label: "Show Fur tab", help: "Show the Fur tab on the left rail (turn off to hide furry and mascot items)", kind: Kind::Toggle, default: 1.0 },
    Def { key: "story_swap_places", label: "Swap places", help: "The character you play as stands in for your lead in scenes", kind: Kind::Toggle, default: 1.0 },
    Def { key: "story_lucia_moves", label: "Lucia's fighting moves", help: "With the character's body: whose moves Lucia fights with (after a load)", kind: MOVES, default: 0.0 },
    Def { key: "story_jason_moves", label: "Jason's fighting moves", help: "With the character's body: whose moves Jason fights with (after a load)", kind: MOVES, default: 0.0 },
    Def { key: "nsfw", label: "NSFW content", help: "NSFWear's tab, body layers and presets (turn off to hide them while NSFWear stays installed)", kind: Kind::Toggle, default: 0.0 },
    Def { key: "random_hair", label: "Random look: hairstyle", help: "Always keep: the worn style stays (a random one if none). Never change: left alone", kind: RULE, default: 0.0 },
    Def { key: "random_tops", label: "Random look: tops", help: "Always keep: the worn top stays (a random one if none). Never change: left alone", kind: RULE, default: 0.0 },
    Def { key: "random_bottoms", label: "Random look: bottoms", help: "Always keep: the worn bottom stays (a random one if none). Never change: left alone", kind: RULE, default: 0.0 },
    Def { key: "random_shoes", label: "Random look: shoes", help: "Always keep: the worn shoes stay (random ones if none). Never change: left alone", kind: RULE, default: 0.0 },
    Def { key: "random_covering", label: "Random look: jackets, hats, masks", help: "Random: hats and masks come off; jackets may layer over a top or dress. Always keep or Never change: they stay on", kind: RULE, default: 0.0 },
    Def { key: "keep_it_on", label: "Keep It On", help: "Swapped NPC look stays on through game redresses (when playing another model)", kind: Kind::Toggle, default: 1.0 },
    Def { key: "match_body", label: "Match Body", help: "A woman's look goes on Lucia, a man's on Jason", kind: Kind::Toggle, default: 1.0 },
    Def { key: "studio_portrait", label: "Portrait blur", help: "The studio camera blurs the background and keeps the section sharp", kind: Kind::Toggle, default: 1.0 },
    Def { key: "studio_lights", label: "Studio lights", help: "Two plain lamps light the preview so colours read true", kind: Kind::Toggle, default: 1.0 },
    Def { key: "merge_styles", label: "Merge identical styles", help: "Styles the title draws the same show as one card", kind: Kind::Toggle, default: 1.0 },
    Def { key: "experimental_sliders", label: "Experimental sliders", help: "Body sliders reach further; sizes below 0.80x show only in the menu preview, fully dressed", kind: Kind::Toggle, default: 0.0 },
    Def { key: "furry_hostility_anger", label: "Fur hostility", help: "How people and police react when they see you in fur", kind: FUR_LEVELS, default: 25.0 },
    Def { key: "random_accessories", label: "Random look: accessories", help: "Always keep: worn accessories stay (random ones if none). Never change: left alone", kind: RULE, default: 0.0 },
    Def { key: "cards_per_row", label: "Cards per row", help: "Fewer, larger cards or more, smaller ones", kind: PER_ROW, default: 4.0 },
    Def { key: "keep_wear_look", label: "Keep Wear look", help: "Off (default): stays through cutscenes; missions, trunk, wardrobe, mirror, salon & stores update", kind: Kind::Toggle, default: 0.0 },
];

/// What a Random look does with one group of categories.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RandomRule {
    /// Pick a new piece (covering pieces come off).
    Random,
    /// The worn piece stays; with nothing worn, a random one is picked.
    Keep,
    /// The group is not touched at all, worn or not.
    Never,
}

impl RandomRule {
    pub fn from_value(v: f32) -> RandomRule {
        match v.round() as i32 {
            1 => RandomRule::Keep,
            2 => RandomRule::Never,
            _ => RandomRule::Random,
        }
    }

    /// Whether the group gets a new random pick, given whether it has a worn piece.
    pub fn picks(self, worn: bool) -> bool {
        match self {
            RandomRule::Random => true,
            RandomRule::Keep => !worn,
            RandomRule::Never => false,
        }
    }

    /// Whether the group's worn pieces may come off (replaced by a pick, or covered up by the look).
    pub fn may_remove(self) -> bool {
        self == RandomRule::Random
    }
}

impl Values {
    /// The rule for random-look option `i` (`RANDOM_HAIR..=RANDOM_COVERING` or `RANDOM_ACCESSORIES`).
    pub fn random_rule(&self, i: usize) -> RandomRule {
        RandomRule::from_value(self.0[i])
    }
}

pub const FILE: &str = "villain-wear-settings.txt";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Values(pub [f32; COUNT]);

impl Default for Values {
    fn default() -> Self {
        let mut v = [0.0; COUNT];
        for (i, d) in DEFS.iter().enumerate() {
            v[i] = d.default;
        }
        Values(v)
    }
}

/// `v` made valid for `d`: a toggle is 0 or 1, a range is kept within its bounds (not snapped: a config value of 17
/// stays 17; the menu's steps snap).
pub fn clamp(d: &Def, v: f32) -> f32 {
    match d.kind {
        Kind::Toggle => {
            if v != 0.0 && v.is_finite() {
                1.0
            } else {
                0.0
            }
        }
        Kind::Range { min, max, .. } => {
            if v.is_finite() {
                v.clamp(min, max)
            } else {
                d.default
            }
        }
    }
}

impl Values {
    pub fn on(&self, i: usize) -> bool {
        self.0[i] != 0.0
    }

    pub fn get(&self, i: usize) -> f32 {
        self.0[i]
    }

    pub fn set(&mut self, i: usize, v: f32) {
        self.0[i] = clamp(&DEFS[i], v);
    }

    /// The menu's step: a toggle flips (any `d`), a range moves by `d` steps from the nearest step, kept in bounds.
    pub fn step(&mut self, i: usize, d: i32) {
        match DEFS[i].kind {
            Kind::Toggle => self.0[i] = if self.on(i) { 0.0 } else { 1.0 },
            Kind::Range { min, max, step, .. } => {
                let k = (self.0[i] / step).round() + d as f32;
                self.0[i] = (k * step).clamp(min, max);
            }
        }
    }

    /// Reads the keys of `DEFS` from `text` (render config or settings file) over the current values. `#` starts a
    /// comment. Toggles take on|off (also true|false, 1|0); ranges a number (kept within bounds, with a warning).
    /// Returns warnings; a refused value keeps what was there.
    pub fn read(&mut self, text: &str) -> Vec<String> {
        let mut w = Vec::new();
        for line in text.lines() {
            let line = line.trim_start_matches('\u{feff}').split('#').next().unwrap_or("").trim();
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().to_ascii_lowercase());
            // the built-in Protagonist Swap reads its own lines (the host shows its values)
            let Some(i) = DEFS.iter().position(|d| d.key == k).filter(|i| !is_story(*i)) else { continue };
            let d = &DEFS[i];
            match d.kind {
                Kind::Toggle => match v.as_str() {
                    "on" | "true" | "1" => self.0[i] = 1.0,
                    "off" | "false" | "0" => self.0[i] = 0.0,
                    _ => w.push(format!("{k} = {v}: on or off; kept {}", if self.on(i) { "on" } else { "off" })),
                },
                Kind::Range { min, max, .. } => match v.parse::<f32>() {
                    Ok(x) if x.is_finite() => {
                        let c = clamp(d, x);
                        if c != x {
                            w.push(format!("{k} = {v}: kept to {c} ({min}..{max})"));
                        }
                        self.0[i] = c;
                    }
                    _ => w.push(format!("{k} = {v}: not a number; kept {}", self.0[i])),
                },
            }
        }
        w
    }

    /// The settings file's text (every option, one `key = value` line each).
    pub fn to_text(&self) -> String {
        let mut s = String::from("# Villain Wear settings, written by the menu's Settings page. key = value; these override villain-wear-render.txt.\n");
        for (i, d) in DEFS.iter().enumerate().filter(|(i, _)| !is_story(*i)) {
            match d.kind {
                Kind::Toggle => s.push_str(&format!("{} = {}\n", d.key, if self.on(i) { "on" } else { "off" })),
                Kind::Range { .. } => s.push_str(&format!("{} = {}\n", d.key, self.0[i])),
            }
        }
        s
    }

    /// Defaults, then the render config, then the settings file. Warnings are prefixed with the source.
    pub fn load(render_cfg: &str, settings_file: Option<&str>) -> (Values, Vec<String>) {
        let mut v = Values::default();
        let mut w: Vec<String> = v.read(render_cfg).into_iter().map(|x| format!("render config: {x}")).collect();
        if let Some(t) = settings_file {
            w.extend(v.read(t).into_iter().map(|x| format!("{FILE}: {x}")));
        }
        (v, w)
    }
}

/// The step a labelled option's value `v` is on (its label's index).
fn level(i: usize, v: f32) -> usize {
    match DEFS[i].kind {
        Kind::Range { min, step, .. } => ((v - min) / step).round().max(0.0) as usize,
        Kind::Toggle => 0,
    }
}

/// Option `i`'s value `v` on its step: what a level option acts on (a hand-edited 30 % anger acts as Wary, 25 %).
pub fn on_step(i: usize, v: f32) -> f32 {
    match DEFS[i].kind {
        Kind::Range { min, max, step, .. } => (min + level(i, v) as f32 * step).clamp(min, max),
        Kind::Toggle => v,
    }
}

/// The help under option `i` at value `v`: Fur hostility and Keep Wear look explain their active state.
pub fn help(i: usize, v: f32) -> &'static str {
    if i == FUR_ANGER {
        return FUR_LEVEL_HELP.get(level(i, v)).copied().unwrap_or(DEFS[i].help);
    }
    if i == KEEP_WEAR_LOOK {
        return if v != 0.0 {
            "On: Wear look stays locked through cutscenes, missions, trunk, wardrobe, mirror, salon & stores"
        } else {
            "Off (default): stays through cutscenes; missions, trunk, wardrobe, mirror, salon & stores update"
        };
    }
    DEFS[i].help
}

/// The value as the page shows it: "On" / "Off", or "20 m".
pub fn shown(i: usize, v: f32) -> String {
    match DEFS[i].kind {
        Kind::Toggle => if v != 0.0 { "On" } else { "Off" }.into(),
        Kind::Range { labels, .. } if !labels.is_empty() => labels.get(level(i, v)).copied().unwrap_or("").into(),
        Kind::Range { unit, .. } => format!("{} {unit}", v.round() as i64),
    }
}

// ---- shared state (DLL host installs, menu changes, DLL reads)

#[derive(Debug, Default)]
pub struct Shared {
    pub vals: Values,
    /// Bumped on every change from the menu.
    pub version: u64,
    /// The host installed the loaded values (until then the page shows the defaults and changes still count).
    pub installed: bool,
    /// The built-in Protagonist Swap runs: its option is shown.
    pub story: bool,
}

static SHARED: LazyLock<Mutex<Shared>> = LazyLock::new(|| Mutex::new(Shared::default()));

pub fn lock() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Host, once at load: the values read from the render config and the settings file.
pub fn install(v: Values) {
    let mut s = lock();
    s.vals = v;
    s.installed = true;
}

/// Whether option `i` is the built-in Protagonist Swap's.
pub fn is_story(i: usize) -> bool {
    (STORY_SWAP_PLACES..=STORY_JASON_MOVES).contains(&i)
}

/// Whether option `i` is shown on the Character tab, not the Settings page: Keep Wear look, the built-in Protagonist
/// Swap's options, Keep It On and Match Body.
pub fn is_character_option(i: usize) -> bool {
    is_story(i) || i == KEEP_WEAR_LOOK || i == KEEP_IT_ON || i == MATCH_BODY
}

/// Host: the built-in Protagonist Swap's values onto the page, not counted as a menu change. Shows its options.
pub fn show_story(swap_places: bool, moves: [u8; 2]) {
    let mut s = lock();
    s.vals.set(STORY_SWAP_PLACES, swap_places as u8 as f32);
    s.vals.set(STORY_LUCIA_MOVES, moves[0] as f32);
    s.vals.set(STORY_JASON_MOVES, moves[1] as f32);
    s.story = true;
}

/// Held by every writer of the settings file (the Settings page's values and the built-in Protagonist Swap's lines
/// share it), across its read, merge and write.
pub static FILE_WRITE: Mutex<()> = Mutex::new(());

/// The settings file's text as it stands: `Some("")` when there is none yet, `None` when it is there but cannot be
/// read (locked, no access, not text). A writer must not write then: its merge would drop every line it cannot see.
pub fn read_existing(path: &std::path::Path) -> Option<String> {
    match std::fs::read_to_string(path) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(String::new()),
        Err(_) => None,
    }
}

fn line_key(line: &str) -> Option<String> {
    // a Windows editor's byte-order mark before the first key is not part of it
    let body = line.trim_start_matches('\u{feff}').split(['#', ';']).next().unwrap_or("");
    body.split_once('=').map(|(k, _)| k.trim().to_ascii_lowercase()).filter(|k| !k.is_empty())
}

/// The settings file's `old` text with one writer's lines (`ours`, `key = value` and comment lines) in it: a line of
/// `old` with one of our keys becomes our line for it (where it was), our comment lines already there stay, every
/// other line of `old` is kept as it is, and what is new is added at the end.
pub fn merge(old: &str, ours: &str) -> String {
    let mut ours_left: Vec<(Option<String>, &str)> = ours.lines().map(|l| (line_key(l), l)).collect();
    let mut out = String::with_capacity(old.len() + ours.len());
    for line in old.lines() {
        let key = line_key(line);
        if let Some(k) = &key {
            if !ours.lines().any(|l| line_key(l).as_deref() == Some(k)) {
                out.push_str(line);
            } else if let Some(i) = ours_left.iter().position(|(ok, _)| ok.as_ref() == Some(k)) {
                // the first line of the key takes our value; a repeat of it goes
                out.push_str(ours_left.remove(i).1);
            } else {
                continue;
            }
        } else if let Some(i) = ours_left.iter().position(|(ok, l)| ok.is_none() && *l == line) {
            out.push_str(ours_left.remove(i).1);
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    for (_, l) in ours_left {
        out.push_str(l);
        out.push('\n');
    }
    out
}

/// The current values and their version.
pub fn snapshot() -> (Values, u64) {
    let s = lock();
    (s.vals, s.version)
}

/// Menu: set option `i` to `v` (kept valid). Returns the new version.
pub fn ui_set(i: usize, v: f32) -> u64 {
    let mut s = lock();
    let before = s.vals.0[i];
    s.vals.set(i, v);
    if s.vals.0[i] != before {
        s.version += 1;
    }
    s.version
}

/// Menu: step option `i` (toggle flips; range by `d` steps). Returns the new version.
pub fn ui_step(i: usize, d: i32) -> u64 {
    let mut s = lock();
    let before = s.vals.0[i];
    s.vals.step(i, d);
    if s.vals.0[i] != before {
        s.version += 1;
    }
    s.version
}

/// Held by every test that changes the shared settings (tests run in parallel).
#[cfg(test)]
pub(crate) static SHARED_TEST: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_writer_merges_its_lines_and_keeps_the_others() {
        let old = "# Villain Wear settings\nmask_vignette = on\n# Protagonist Swap\nstory_lucia = vicki ; picked\nstory_lucia = mandy\nmy_note = 1\n";
        let ours = "# Protagonist Swap\nstory_lucia = roxy\nstory_jason = cal\n";
        let m = merge(old, ours);
        assert_eq!(merge("\u{feff}story_lucia = vicki\n", "story_lucia = roxy\n"), "story_lucia = roxy\n", "a byte-order mark does not hide a key");
        let mut v = Values::default();
        v.read("\u{feff}mask_vignette = on\n");
        assert!(v.on(MASK_VIGNETTE));
        assert_eq!(m, "# Villain Wear settings\nmask_vignette = on\n# Protagonist Swap\nstory_lucia = roxy\nmy_note = 1\nstory_jason = cal\n");
        assert_eq!(merge(&m, ours), m, "merging again changes nothing");
        let page = Values::default().to_text();
        let both = merge(&m, &page);
        assert!(both.contains("story_lucia = roxy\n") && both.contains("mask_vignette = off\n"));
        assert!(!page.contains("story_"), "the page does not write the built-in Protagonist Swap's lines");
    }

    #[test]
    fn moves_show_their_names() {
        let mut v = Values::default();
        assert_eq!(shown(STORY_LUCIA_MOVES, v.get(STORY_LUCIA_MOVES)), "Own");
        v.step(STORY_LUCIA_MOVES, 5);
        assert_eq!(shown(STORY_LUCIA_MOVES, v.get(STORY_LUCIA_MOVES)), "Character's");
    }

    #[test]
    fn defaults_are_the_owner_values() {
        let v = Values::default();
        assert!(!v.on(NPC) && !v.on(POLICE) && !v.on(WILDLIFE));
        assert_eq!((v.get(NPC_RADIUS), v.get(POLICE_RADIUS), v.get(WILDLIFE_RADIUS)), (20.0, 30.0, 15.0));
        // on by default: everything but fur hostility, the mask vignette, NSFW content, the experimental sliders, and Keep Wear look
        for (i, d) in DEFS.iter().enumerate().filter(|(_, d)| d.kind == Kind::Toggle) {
            assert_eq!(
                v.on(i),
                ![NPC, POLICE, WILDLIFE, MASK_VIGNETTE, NSFW, EXPERIMENTAL_SLIDERS, KEEP_WEAR_LOOK].contains(&i),
                "{}",
                d.key
            );
        }
        assert_eq!(DEFS[NPC].key, "furry_hostility_npc");
        assert_eq!(DEFS[POLICE_RADIUS].key, "furry_hostility_police_radius_m");
        assert_eq!(DEFS[WILDLIFE].key, "furry_aggro");
    }

    #[test]
    fn mask_vignette_defaults_and_keys() {
        let v = Values::default();
        assert!(!v.on(MASK_VIGNETTE), "optional: off by default");
        assert_eq!((v.get(MASK_VIGNETTE_STRENGTH), v.get(MASK_VIGNETTE_MESH)), (60.0, 50.0));
        let (v, w) = Values::load("", Some("mask_vignette = on\nmask_vignette_strength = 130\nmask_vignette_mesh = 0\n"));
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(v.on(MASK_VIGNETTE));
        assert_eq!((v.get(MASK_VIGNETTE_STRENGTH), v.get(MASK_VIGNETTE_MESH)), (100.0, 0.0));
        assert_eq!(shown(MASK_VIGNETTE_STRENGTH, 60.0), "60 %");
    }

    #[test]
    fn show_fur_tab_defaults_on_and_persists() {
        let v = Values::default();
        assert!(v.on(SHOW_FUR_TAB), "Fur tab shown by default");
        let (v, w) = Values::load("", Some("show_fur_tab = off\n"));
        assert!(w.is_empty(), "{w:?}");
        assert!(!v.on(SHOW_FUR_TAB));
        assert!(v.to_text().contains("show_fur_tab = off\n"));
    }

    #[test]
    fn render_config_then_settings_file_overrides() {
        let render = "furry_hostility_npc = off # x\nfurry_hostility_npc_radius_m = 35\nfurry_aggro_radius_m = 12\nother = 3\n";
        let file = "furry_hostility_npc = on\nfurry_aggro_radius_m = 45\n";
        let (v, w) = Values::load(render, Some(file));
        assert!(w.is_empty(), "{w:?}");
        assert!(v.on(NPC), "file wins");
        assert_eq!(v.get(NPC_RADIUS), 35.0, "render config value kept where the file says nothing");
        assert_eq!(v.get(WILDLIFE_RADIUS), 45.0);
        let (v, _) = Values::load(render, None);
        assert!(!v.on(NPC));
        assert_eq!(v.get(WILDLIFE_RADIUS), 12.0, "not snapped to a step");
    }

    #[test]
    fn clamps_and_bad_values() {
        let mut v = Values::default();
        let w = v.read("furry_hostility_police_radius_m = 400\nfurry_hostility_npc_radius_m = 1\nfurry_aggro = maybe\nfurry_aggro_radius_m = x\n");
        assert_eq!(w.len(), 4, "{w:?}");
        assert_eq!((v.get(POLICE_RADIUS), v.get(NPC_RADIUS)), (50.0, 5.0));
        assert!(!v.on(WILDLIFE), "refused value keeps the old one");
        assert_eq!(v.get(WILDLIFE_RADIUS), 15.0);
        v.set(NPC, 7.0);
        assert_eq!(v.get(NPC), 1.0);
        v.set(NPC_RADIUS, f32::NAN);
        assert_eq!(v.get(NPC_RADIUS), 20.0);
    }

    #[test]
    fn fur_hostility_names_each_level_and_says_what_it_does() {
        let mut v = Values::default();
        assert_eq!((shown(FUR_ANGER, v.get(FUR_ANGER)), help(FUR_ANGER, 25.0)), ("Wary".into(), FUR_LEVEL_HELP[1]));
        let names: Vec<String> = [0.0, 25.0, 50.0, 75.0, 100.0].iter().map(|&x| shown(FUR_ANGER, x)).collect();
        assert_eq!(names, ["Calm", "Wary", "Hostile", "Furious", "Riot"]);
        v.step(FUR_ANGER, 1);
        assert_eq!(v.get(FUR_ANGER), 50.0, "one step is one level");
        // a value saved by the old 10 % slider shows and acts as its nearest level
        assert_eq!((shown(FUR_ANGER, 30.0), on_step(FUR_ANGER, 30.0)), ("Wary".into(), 25.0));
        assert_eq!((shown(FUR_ANGER, 90.0), on_step(FUR_ANGER, 90.0)), ("Riot".into(), 100.0));
        assert_eq!(help(NPC, 1.0), DEFS[NPC].help);
    }

    #[test]
    fn steps_snap_and_stop_at_the_bounds() {
        let mut v = Values::default();
        v.step(NPC_RADIUS, 1);
        assert_eq!(v.get(NPC_RADIUS), 25.0);
        v.set(NPC_RADIUS, 17.0);
        v.step(NPC_RADIUS, 1);
        assert_eq!(v.get(NPC_RADIUS), 20.0, "17 rounds to 15, then one step");
        for _ in 0..20 {
            v.step(NPC_RADIUS, 1);
        }
        assert_eq!(v.get(NPC_RADIUS), 50.0);
        for _ in 0..20 {
            v.step(NPC_RADIUS, -1);
        }
        assert_eq!(v.get(NPC_RADIUS), 5.0);
        v.step(POLICE, 1);
        assert!(v.on(POLICE));
        v.step(POLICE, -1);
        assert!(!v.on(POLICE));
    }

    #[test]
    fn file_round_trip() {
        let mut v = Values::default();
        v.set(POLICE, 0.0);
        v.set(POLICE_RADIUS, 40.0);
        v.set(WILDLIFE_RADIUS, 25.0);
        let t = v.to_text();
        assert!(t.contains("furry_hostility_police = off\n") && t.contains("furry_hostility_police_radius_m = 40\n"));
        let (back, w) = Values::load("", Some(&t));
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(back, v);
        assert_eq!(shown(POLICE_RADIUS, 40.0), "40 m");
        assert_eq!(shown(POLICE, 0.0), "Off");
    }

    #[test]
    fn shared_state_versions_only_on_change() {
        let _s = SHARED_TEST.lock().unwrap_or_else(|e| e.into_inner());
        install(Values::default());
        let (_, v0) = snapshot();
        let v1 = ui_step(NPC, 1);
        assert_eq!(v1, v0 + 1);
        assert!(snapshot().0.on(NPC));
        let v2 = ui_set(NPC, 1.0);
        assert_eq!(v2, v1, "no change, no new version");
        let v3 = ui_set(WILDLIFE_RADIUS, 99.0);
        assert_eq!(v3, v1 + 1);
        assert_eq!(snapshot().0.get(WILDLIFE_RADIUS), 50.0);
        install(Values::default());
    }

    #[test]
    fn random_rules_default_save_and_decide() {
        let mut v = Values::default();
        assert_eq!(v.random_rule(RANDOM_SHOES), RandomRule::Random);
        assert_eq!(v.random_rule(RANDOM_ACCESSORIES), RandomRule::Random);
        let w = v.read("random_hair = always keep\nrandom_tops = 1\nrandom_shoes = 2\nrandom_covering = 9\nrandom_accessories = 1\n");
        assert_eq!(v.random_rule(RANDOM_HAIR), RandomRule::Random, "a name is not a number; kept");
        assert_eq!(v.random_rule(RANDOM_TOPS), RandomRule::Keep);
        assert_eq!(v.random_rule(RANDOM_SHOES), RandomRule::Never);
        assert_eq!(v.random_rule(RANDOM_COVERING), RandomRule::Never, "clamped to the top");
        assert_eq!(v.random_rule(RANDOM_ACCESSORIES), RandomRule::Keep);
        assert_eq!(w.len(), 2, "{w:?}");
        v.set(RANDOM_HAIR, 1.0);
        let (back, w) = Values::load("", Some(&v.to_text()));
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(back, v);
        assert_eq!(shown(RANDOM_BOTTOMS, 1.0), "Always keep");
        assert!(RandomRule::Random.picks(true) && RandomRule::Random.picks(false));
        assert!(!RandomRule::Keep.picks(true) && RandomRule::Keep.picks(false));
        assert!(!RandomRule::Never.picks(false));
        assert!(RandomRule::Random.may_remove() && !RandomRule::Keep.may_remove() && !RandomRule::Never.may_remove());
        assert_eq!(RandomRule::from_value(f32::NAN), RandomRule::Random);
    }
}
