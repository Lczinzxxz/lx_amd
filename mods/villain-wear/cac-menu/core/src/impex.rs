//! Ported from Modmee impex_fmt.h and impex.inc v0.30.1 (KLVS, Z-ROX), GPL-3.0-or-later: a character as one text file
//! to share (export from the Looks tab, import the files of the shared folder as look cards). Our own format, the same
//! rules as theirs: a first line with the format and its version (a newer one is refused, said so), a header, `---`,
//! then the look. The file is never trusted: only known lines are read, unknown pieces are skipped and named, anything
//! malformed or too big is refused with the reason, and adults only (a child's model or piece refuses the file).
//!
//! ```text
//! villain-wear character 1
//! name Beach day
//! who lucia                  lucia | jason | person
//! sex female                 female | male (shown only)
//! ---
//! model cs_vicki             optional: the model the look sits on
//! height 171.5               optional
//! slider 0000002a 0.75       body slider: game morph id, value
//! piece 9d40f390 44e21c90 Sunset Tee   item, variant, its name (names a skipped piece in the log)
//! size 1.05                  format 2: the Saved Looks extras, space after the key
//! face eye_s 0.08            (size, face, eye, haircol, colourway, mat)
//! hidden dmVyc2lvbi...       format 2: add-on data (base64, not plain text): add-on pieces and add-on lines
//! ```
//!
//! Format 2 carries the whole character, so it moves between launchers and installs (owner 12-18). Add-on data
//! (NSFWear: its pieces, its tone lines) is kept out of the plain text: base64 `hidden` lines, read back only by a
//! Villain Wear that has the add-on (its pieces must be known). Obscured, not encrypted.

use crate::appearance::Appearance;
use crate::outfit::{Outfit, Piece, MAX_PIECES};

pub const MAGIC: &str = "villain-wear character";
pub const VERSION: u32 = 2;
/// The shared folder beside our data (one file per character).
pub const FOLDER: &str = "villain-wear-characters";
/// A character file is a few KB; anything bigger is not one.
pub const MAX_BYTES: usize = 256 * 1024;
pub const MAX_LINE: usize = 1024;
pub const MAX_LINES: usize = 4000;
/// Most files the import lists.
pub const MAX_FILES: usize = 200;
const MAX_NAME: usize = 80;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who {
    Lucia,
    Jason,
    Person,
}

impl Who {
    fn word(self) -> &'static str {
        match self {
            Who::Lucia => "lucia",
            Who::Jason => "jason",
            Who::Person => "person",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Character {
    pub name: String,
    pub who: Who,
    /// `Some(true)` female, `Some(false)` male, `None` not said.
    pub female: Option<bool>,
    pub look: Appearance,
    /// Add-on lines (format 2 `hidden`, other than its pieces): opaque here, the host files them (`characters.rs`).
    pub addon: Vec<String>,
}

impl Character {
    /// Whose saved looks the character belongs in: the named lead, else the said sex, else `None` (not said: the
    /// host files it with whoever is open).
    pub fn lead(&self) -> Option<crate::catalog::Gender> {
        use crate::catalog::Gender;
        match (self.who, self.female) {
            (Who::Lucia, _) => Some(Gender::Female),
            (Who::Jason, _) => Some(Gender::Male),
            (Who::Person, Some(true)) => Some(Gender::Female),
            (Who::Person, Some(false)) => Some(Gender::Male),
            (Who::Person, None) => None,
        }
    }
}

/// A file read: the character, the pieces this game does not have (skipped, "Name (1a2b3c4d)" or "1a2b3c4d"), and how
/// many lines were not read (unknown or malformed).
#[derive(Clone, Debug, PartialEq)]
pub struct Imported {
    pub character: Character,
    pub skipped: Vec<String>,
    pub dropped: usize,
}

/// Shown text: printable characters only, at most `max`, trimmed.
pub fn clean_text(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect::<String>().trim().to_string()
}

/// A file name for a character: letters, digits, space - _ ( ) only, no dots at all (nothing like "..\" can come of
/// it), no device names, never empty; with ".txt".
pub fn file_name(name: &str) -> String {
    let mut o: String = name.chars().take(60).map(|c| if c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '(' | ')') { c } else { '_' }).collect();
    o = o.trim_matches(|c| c == ' ' || c == '_').to_string();
    const DEV: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if DEV.contains(&o.to_ascii_uppercase().as_str()) {
        o.insert(0, '_');
    }
    if o.is_empty() {
        o = "character".to_string();
    }
    format!("{o}.txt")
}

/// The whole file as text. `name_of` names a piece (written after it, for the reader's log).
pub fn export(c: &Character, name_of: impl Fn(u32) -> Option<String>) -> String {
    export_hiding(c, name_of, |_| false)
}

/// [`export`], with the pieces `hidden` says are an add-on's written into the base64 `hidden` block with
/// `c.addon`, not as plain `piece` lines.
pub fn export_hiding(c: &Character, name_of: impl Fn(u32) -> Option<String>, hidden: impl Fn(u32) -> bool) -> String {
    let mut t = format!("{MAGIC} {VERSION}\nname {}\nwho {}\n", clean_text(&c.name, MAX_NAME), c.who.word());
    if let Some(f) = c.female {
        t.push_str(if f { "sex female\n" } else { "sex male\n" });
    }
    t.push_str("---\n");
    if let Some(m) = &c.look.model {
        t.push_str(&format!("model {}\n", clean_text(m, 64)));
    }
    if let Some(h) = c.look.height_cm {
        t.push_str(&format!("height {h}\n"));
    }
    for (id, v) in c.look.sliders() {
        t.push_str(&format!("slider {id:08x} {v}\n"));
    }
    t.push_str(&crate::store::write_extras(&c.look, ' '));
    let mut secret = String::new();
    for p in c.look.outfit.pieces() {
        if hidden(p.item) {
            secret.push_str(&format!("piece {:08x} {:08x}\n", p.item, p.pack));
            continue;
        }
        match name_of(p.item).map(|n| clean_text(&n, MAX_NAME)).filter(|n| !n.is_empty()) {
            Some(n) => t.push_str(&format!("piece {:08x} {:08x} {n}\n", p.item, p.pack)),
            None => t.push_str(&format!("piece {:08x} {:08x}\n", p.item, p.pack)),
        }
    }
    for l in &c.addon {
        secret.push_str(&clean_text(l, MAX_LINE));
        secret.push('\n');
    }
    if !secret.is_empty() {
        let b = b64_encode(secret.as_bytes());
        for chunk in b.as_bytes().chunks(HIDDEN_CHUNK) {
            t.push_str("hidden ");
            t.push_str(std::str::from_utf8(chunk).unwrap_or_default());
            t.push('\n');
        }
    }
    t
}

/// Base64 characters per `hidden` line (under `MAX_LINE`).
const HIDDEN_CHUNK: usize = 900;
const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64_encode(data: &[u8]) -> String {
    let mut o = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for (i, sh) in [18, 12, 6, 0].into_iter().enumerate() {
            o.push(if i <= c.len() { B64[(n >> sh) as usize & 63] as char } else { '=' });
        }
    }
    o
}

fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let s = s.trim_end_matches('=');
    let mut o = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for ch in s.bytes() {
        acc = (acc << 6) | B64.iter().position(|&b| b == ch)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            o.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(o)
}

fn hex32(s: &str) -> Option<u32> {
    (!s.is_empty() && s.len() <= 8).then(|| u32::from_str_radix(s, 16).ok()).flatten()
}

/// Reads a character file. `known`: a piece this game has (the catalog, or what the game was seen wearing). Err: why
/// it is not read, in plain words.
pub fn import(text: &str, known: impl Fn(u32) -> bool) -> Result<Imported, String> {
    if text.len() > MAX_BYTES {
        return Err("too big to be a character file".into());
    }
    if text.contains('\0') {
        return Err("not a text file".into());
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() > MAX_LINES {
        return Err("too many lines".into());
    }
    if lines.iter().any(|l| l.len() > MAX_LINE) {
        return Err("a line is too long".into());
    }
    let mut it = lines.iter().map(|l| l.trim()).skip_while(|l| l.is_empty());
    let first = it.next().ok_or("empty")?;
    let version = first
        .strip_prefix(MAGIC)
        .and_then(|r| r.strip_prefix(' '))
        .and_then(|v| v.trim().parse::<u32>().ok())
        .ok_or("not a Villain Wear character file (no 'villain-wear character' first line)")?;
    if version == 0 {
        return Err("not a Villain Wear character file (version 0)".into());
    }
    if version > VERSION {
        return Err(format!("made by a newer Villain Wear (format {version}; this one reads {VERSION})"));
    }
    let (mut name, mut who, mut female, mut dropped) = (String::new(), None, None, 0usize);
    let mut ended = false;
    for l in it.by_ref() {
        if l == "---" {
            ended = true;
            break;
        }
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let (k, v) = l.split_once(' ').map_or((l, ""), |(k, v)| (k, v.trim()));
        match k {
            "name" => name = clean_text(v, MAX_NAME),
            "who" => {
                who = match v {
                    "lucia" => Some(Who::Lucia),
                    "jason" => Some(Who::Jason),
                    "person" => Some(Who::Person),
                    _ => return Err(format!("of a kind this Villain Wear does not know ('{}')", clean_text(v, 20))),
                }
            }
            "sex" => female = matches!(v, "female").then_some(true).or(matches!(v, "male").then_some(false)),
            _ => dropped += 1,
        }
    }
    if !ended {
        return Err("no '---' line after the header".into());
    }
    let who = who.ok_or("does not say whose it is (no 'who' line)")?;
    let mut look = Appearance::new();
    let mut pieces = Vec::new();
    let mut skipped = Vec::new();
    let mut secret = String::new();
    for l in it {
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        if let Some(h) = l.strip_prefix("hidden ") {
            if secret.len() + h.len() > MAX_BYTES {
                return Err("too big to be a character file".into());
            }
            secret.push_str(h.trim());
            continue;
        }
        if let Some((k, v)) = l.split_once(' ') {
            match crate::store::read_extra(&mut look, &format!("{k}\t{v}")) {
                Some(Ok(())) => continue,
                Some(Err(_)) => {
                    dropped += 1;
                    continue;
                }
                None => {}
            }
        }
        let w: Vec<&str> = l.splitn(4, ' ').collect();
        match w[0] {
            "model" if w.len() >= 2 => {
                let m = w[1].to_ascii_lowercase();
                if m.len() > 64 || !m.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                    return Err("its model line is not a model name".into());
                }
                // adults only (owner 12-11): any known child signifier refuses the file
                if let Some(why) = crate::people::child_signifier(crate::people::model_key(&m), &m, &[]) {
                    return Err(format!("adults only: {why}"));
                }
                look.model = Some(m);
            }
            "height" if w.len() >= 2 => match w[1].parse::<f32>() {
                Ok(h) if (50.0..=300.0).contains(&h) => {
                    look.set_height(h);
                }
                _ => dropped += 1,
            },
            "slider" if w.len() >= 3 => match (hex32(w[1]), w[2].parse::<f32>()) {
                (Some(id), Ok(v)) if v.is_finite() && v.abs() <= 100.0 => {
                    if !look.set_slider(id, v) {
                        dropped += 1;
                    }
                }
                _ => dropped += 1,
            },
            "piece" if w.len() >= 3 => match (hex32(w[1]), hex32(w[2])) {
                (Some(item), Some(pack)) if item != 0 => {
                    if crate::people::is_child_item(item) {
                        return Err("adults only: it holds a child's piece".into());
                    }
                    if !known(item) {
                        let n = w.get(3).map(|n| clean_text(n, MAX_NAME)).unwrap_or_default();
                        if skipped.len() < 200 {
                            skipped.push(if n.is_empty() { format!("{item:08x}") } else { format!("{n} ({item:08x})") });
                        }
                    } else if pieces.len() >= MAX_PIECES {
                        return Err("more pieces than a look can hold".into());
                    } else {
                        pieces.push(Piece { item, pack: if pack == 0 { crate::outfit::DEFAULT_PACK } else { pack } });
                    }
                }
                _ => dropped += 1,
            },
            _ => dropped += 1,
        }
    }
    // the add-on block: its pieces only when this game knows them (the add-on is there), its lines kept as they are
    let mut addon = Vec::new();
    if !secret.is_empty() {
        let text = b64_decode(&secret).and_then(|b| String::from_utf8(b).ok()).ok_or("its hidden block is damaged")?;
        for l in text.lines().take(MAX_LINES) {
            let w: Vec<&str> = l.split(' ').collect();
            if w[0] == "piece" {
                if let (Some(item), Some(pack)) = (w.get(1).and_then(|x| hex32(x)), w.get(2).and_then(|x| hex32(x))) {
                    if crate::people::is_child_item(item) {
                        return Err("adults only: it holds a child's piece".into());
                    }
                    if item != 0 && known(item) && pieces.len() < MAX_PIECES && !pieces.iter().any(|p: &Piece| p.item == item) {
                        pieces.push(Piece { item, pack: if pack == 0 { crate::outfit::DEFAULT_PACK } else { pack } });
                    }
                }
            } else if !l.is_empty() && l.len() <= MAX_LINE {
                addon.push(l.to_string());
            }
        }
    }
    look.outfit = Outfit::from_pieces(pieces);
    if name.is_empty() {
        name = if who == Who::Person { "A person".into() } else { "A character".into() };
    }
    Ok(Imported { character: Character { name, who, female, look, addon }, skipped, dropped })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_goes_to_the_lead_it_names_or_its_sex() {
        use crate::catalog::Gender;
        let c = |who, female| Character { name: "x".into(), who, female, look: Appearance::new(), addon: Vec::new() };
        assert_eq!(c(Who::Lucia, None).lead(), Some(Gender::Female));
        assert_eq!(c(Who::Jason, Some(true)).lead(), Some(Gender::Male), "the named lead wins over the sex line");
        assert_eq!(c(Who::Person, Some(true)).lead(), Some(Gender::Female));
        assert_eq!(c(Who::Person, Some(false)).lead(), Some(Gender::Male));
        assert_eq!(c(Who::Person, None).lead(), None);
    }

    fn sample() -> Character {
        let mut look = Appearance::new();
        look.model = Some("cs_vicki".into());
        look.set_height(171.5);
        look.set_slider(0x2a, 0.75);
        look.outfit = Outfit::from_pieces([Piece { item: 0x9d40f390, pack: 0x44e21c90 }, Piece { item: 0xc84d8134, pack: 7 }]);
        Character { name: "Beach day".into(), who: Who::Lucia, female: Some(true), look, addon: Vec::new() }
    }

    #[test]
    fn whole_character_and_hidden_addon_block() {
        let mut c = sample();
        c.look.set_body_size(1.05);
        c.look.face_sliders.push(("eye_s".into(), 0.08));
        c.look.eye_rgb = Some([0x2e, 0x6c, 0xc8]);
        c.look.mat_overrides.push((0xc698_79c5, 0, [0xbc, 0x4a, 0x00]));
        c.look.outfit = Outfit::from_pieces([Piece { item: 0x9d40f390, pack: 0x44e21c90 }, Piece { item: 0xfffb_3001, pack: 7 }]);
        c.addon = vec!["file villain-wear-areola.txt areola 0123 aabbcc 50 50 50".into()];
        let t = export_hiding(&c, |_| None, |i| i == 0xfffb_3001);
        assert!(t.contains("size 1.05\n") && t.contains("eye 2e6cc8\n") && t.contains("face eye_s 0.08\n"));
        assert!(!t.contains("fffb3001") && !t.contains("areola"), "add-on data stays out of the plain text: {t}");
        assert!(t.contains("\nhidden "));
        let with = import(&t, |_| true).unwrap().character;
        assert_eq!(with.look.outfit.len(), 2);
        assert_eq!(with.addon, c.addon);
        assert_eq!((with.look.body_size, with.look.eye_rgb), (Some(1.05), Some([0x2e, 0x6c, 0xc8])));
        assert_eq!(with.look.mat_overrides, c.look.mat_overrides);
        let without = import(&t, |i| i != 0xfffb_3001).unwrap().character;
        assert_eq!(without.look.outfit.len(), 1, "add-on pieces only when the add-on is there");
        for n in 0..7 {
            let d: Vec<u8> = (0..n).map(|i| (i * 37 + 1) as u8).collect();
            assert_eq!(b64_decode(&b64_encode(&d)).unwrap(), d);
        }
    }

    #[test]
    fn round_trip() {
        let c = sample();
        let t = export(&c, |i| (i == 0x9d40f390).then(|| "Sunset Tee".to_string()));
        assert!(t.starts_with("villain-wear character 2\nname Beach day\nwho lucia\nsex female\n---\n"));
        assert!(t.contains("piece 9d40f390 44e21c90 Sunset Tee\n"));
        let r = import(&t, |_| true).unwrap();
        assert_eq!(r.character, c);
        assert_eq!((r.skipped.len(), r.dropped), (0, 0));
    }

    #[test]
    fn unknown_pieces_are_skipped_and_named_unknown_lines_dropped() {
        let t = "villain-wear character 1\nwho jason\nfuture header\n---\npiece 00000001 44e21c90 Gone Hat\npiece 00000002 0\nwings on\npiece zz 1\npiece 00000003 44e21c90\n";
        let r = import(t, |i| i == 2).unwrap();
        assert_eq!(r.skipped, vec!["Gone Hat (00000001)".to_string(), "00000003".to_string()]);
        assert_eq!(r.dropped, 3);
        assert_eq!(r.character.look.outfit.pieces(), &[Piece::new(2)], "variant 0 is the base variant");
        assert_eq!((r.character.name.as_str(), r.character.who, r.character.female), ("A character", Who::Jason, None));
    }

    #[test]
    fn refusals_say_why() {
        let ok = |_| true;
        assert!(import("", ok).unwrap_err().contains("empty"));
        assert!(import("modmee character 1\n---\n", ok).unwrap_err().contains("not a Villain Wear character file"));
        assert!(import("villain-wear character 3\nwho lucia\n---\n", ok).unwrap_err().contains("newer"));
        assert!(import("villain-wear character 0\n", ok).unwrap_err().contains("version 0"));
        assert!(import("villain-wear character 1\nwho lucia\n", ok).unwrap_err().contains("'---'"));
        assert!(import("villain-wear character 1\n---\n", ok).unwrap_err().contains("whose"));
        assert!(import("villain-wear character 1\nwho alien\n---\n", ok).unwrap_err().contains("does not know"));
        assert!(import(&"x".repeat(MAX_BYTES + 1), ok).unwrap_err().contains("too big"));
        assert!(import("villain-wear character 1\n\0", ok).unwrap_err().contains("not a text"));
        assert!(import(&format!("villain-wear character 1\n{}\n", "y".repeat(MAX_LINE + 1)), ok).unwrap_err().contains("too long"));
        assert!(import("villain-wear character 1\nwho lucia\n---\nmodel ../../x\n", ok).unwrap_err().contains("not a model name"));
    }

    #[test]
    fn adults_only() {
        let ok = |_| true;
        let child_item = crate::minor_facts::CHILD_ITEMS[0];
        let e = import(&format!("villain-wear character 1\nwho lucia\n---\npiece {child_item:08x} 44e21c90\n"), ok).unwrap_err();
        assert!(e.contains("child's piece"), "{e}");
        assert!(import("villain-wear character 1\nwho person\n---\nmodel cs_tomas_kid\n", ok).unwrap_err().contains("adults only"));
        assert!(import("villain-wear character 1\nwho person\n---\nmodel cs_cousin_00\n", ok).unwrap_err().contains("adults only"));
        assert!(import("villain-wear character 1\nwho person\n---\nmodel cs_nobody_on_the_list\n", ok).is_ok(), "no signifier: an adult");
        assert!(import("villain-wear character 1\nwho person\n---\nmodel a_f_y_aa_sugarbaby_casual_mixed_mid_00\n", ok).is_ok());
        assert!(import("villain-wear character 1\nwho person\n---\nmodel cs_royce\n", ok).is_ok());
    }

    #[test]
    fn hostile_values_are_dropped() {
        let t = "villain-wear character 1\nwho lucia\n---\nheight NaN\nheight 9999\nslider 0000002a inf\nslider 0000002a 1e9\n";
        let r = import(t, |_| true).unwrap();
        assert_eq!(r.dropped, 4);
        assert_eq!((r.character.look.height_cm, r.character.look.sliders().len()), (None, 0));
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(file_name("Beach day"), "Beach day.txt");
        assert_eq!(file_name("../../evil"), "evil.txt");
        assert_eq!(file_name("..\\x.y"), "x_y.txt");
        assert_eq!(file_name("con"), "_con.txt");
        assert_eq!(file_name("..."), "character.txt");
        assert_eq!(file_name(""), "character.txt");
    }
}
