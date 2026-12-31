//! Shared character files and the Fur tab's list (Looks tab Export / Import; rail tab Fur). Files only, nothing of the
//! game: the format and every check are in `cac_core::impex` (ported from Modmee impex_fmt.h / impex.inc v0.30.1, KLVS,
//! Z-ROX, GPL-3.0-or-later). The folder is `villain-wear-characters` beside the DLL. Every step is logged; a file that
//! cannot be read is skipped with its reason, a write never replaces an existing file.

use std::path::PathBuf;

use cac_core::impex::{self, Character, Who};
use cac_core::{Appearance, Catalog, Gender};

use crate::{beside, log};

fn folder() -> Option<PathBuf> {
    beside(impex::FOLDER)
}

/// Writes one character file; returns the file name or why not.
pub fn export(name: &str, look: &Appearance, catalog: &Catalog, female: Option<bool>) -> Result<String, String> {
    let dir = folder().ok_or("no folder beside the DLL")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot make {}: {e}", impex::FOLDER))?;
    let base = impex::file_name(name);
    let stem = base.trim_end_matches(".txt").to_string();
    let path = (0..100)
        .map(|n| if n == 0 { dir.join(&base) } else { dir.join(format!("{stem} {}.txt", n + 1)) })
        .find(|p| !p.exists())
        .ok_or("too many files of that name")?;
    let who = match female {
        Some(true) => Who::Lucia,
        Some(false) => Who::Jason,
        None => Who::Person,
    };
    let c = Character { name: name.to_string(), who, female, look: look.clone(), addon: addon_lines(look) };
    // add-on pieces (NSFWear's) and its tone lines go into the base64 block, out of the plain text (owner 12-18)
    let text = impex::export_hiding(&c, |i| catalog.get(i).map(|it| it.display()), is_addon_piece);
    // create_new: never replaces a file someone put there in the meantime
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| format!("cannot write: {e}"))?;
    std::io::Write::write_all(&mut f, text.as_bytes()).map_err(|e| format!("cannot write: {e}"))?;
    let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    log(&format!("characters: exported '{name}' ({} pieces) to {}/{file}", look.outfit.len(), impex::FOLDER));
    Ok(file)
}

/// Every saved look also as its own character file in the folder (owner 12-19: players move characters between
/// launchers and installs; copy the files, then Import). A look's file is rewritten when the look changes; a file of
/// that name holding another character (a shared one) is left alone.
pub fn mirror_saved(lead: Gender, looks: &[(String, Appearance)], catalog: &Catalog) {
    let Some(dir) = folder() else { return };
    if looks.is_empty() {
        return;
    }
    if let Err(e) = std::fs::create_dir_all(&dir) {
        log(&format!("characters: cannot make {}: {e}", impex::FOLDER));
        return;
    }
    let female = match lead {
        Gender::Female => Some(true),
        Gender::Male => Some(false),
        Gender::Any => None,
    };
    let who = match female {
        Some(true) => Who::Lucia,
        Some(false) => Who::Jason,
        None => Who::Person,
    };
    let (mut wrote, mut kept) = (0, 0);
    for (name, look) in looks {
        let path = dir.join(impex::file_name(name));
        let c = Character { name: name.clone(), who, female, look: look.clone(), addon: addon_lines(look) };
        let text = impex::export_hiding(&c, |i| catalog.get(i).map(|it| it.display()), is_addon_piece);
        let old = std::fs::metadata(&path).ok().filter(|m| m.is_file() && m.len() <= impex::MAX_BYTES as u64).and_then(|_| std::fs::read_to_string(&path).ok());
        match old {
            Some(t) if t == text => continue,
            Some(t) if !impex::import(&t, |i| catalog.get(i).is_some()).is_ok_and(|r| r.character.name == *name) => {
                kept += 1;
                continue;
            }
            _ => {}
        }
        let tmp = path.with_extension("txt.tmp");
        if std::fs::write(&tmp, &text).and_then(|_| std::fs::rename(&tmp, &path)).is_ok() {
            wrote += 1;
        }
    }
    if wrote > 0 || kept > 0 {
        log(&format!("characters: saved looks as files: {wrote} written to {}, {kept} left (another character has that file name)", impex::FOLDER));
    }
}

/// Reads every `.txt` of the folder (at most `impex::MAX_FILES`, each at most `impex::MAX_BYTES`); the good ones as
/// (name, look, whose book it goes in), and one line per file for the log / notice.
pub fn import(catalog: &Catalog) -> (Vec<(String, Appearance, Option<Gender>)>, Vec<String>) {
    let mut out = Vec::new();
    let mut notes = Vec::new();
    let Some(dir) = folder() else { return (out, vec!["no folder beside the DLL".into()]) };
    let Ok(rd) = std::fs::read_dir(&dir) else {
        log(&format!("characters: no {} folder yet; nothing to import", impex::FOLDER));
        return (out, vec![format!("No shared characters yet (put files in {})", impex::FOLDER)]);
    };
    let mut files: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("txt"))).collect();
    files.sort();
    if files.len() > impex::MAX_FILES {
        let more = files.len() - impex::MAX_FILES;
        log(&format!("characters: {more} more files not read (limit {})", impex::MAX_FILES));
        notes.push(format!("{more} more files not read (limit {})", impex::MAX_FILES));
    }
    for p in files.into_iter().take(impex::MAX_FILES) {
        let file = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let text = match std::fs::metadata(&p) {
            Ok(m) if !m.is_file() || m.len() > impex::MAX_BYTES as u64 => Err("too big to be a character file".to_string()),
            Ok(_) => std::fs::read(&p).map_err(|e| e.to_string()).and_then(|b| String::from_utf8(b).map_err(|_| "not UTF-8 text".to_string())),
            Err(e) => Err(e.to_string()),
        };
        match text.and_then(|t| impex::import(&t, |i| catalog.get(i).is_some())) {
            Ok(r) => {
                log(&format!(
                    "characters: {file}: '{}' read for {:?}, {} pieces, {} unknown pieces skipped{}{}, {} lines not read",
                    r.character.name,
                    r.character.lead(),
                    r.character.look.outfit.len(),
                    r.skipped.len(),
                    if r.skipped.is_empty() { "" } else { ": " },
                    r.skipped.join(", "),
                    r.dropped
                ));
                file_addon_lines(&file, &r.character.addon);
                let lead = r.character.lead();
                out.push((r.character.name, r.character.look, lead));
            }
            Err(why) => {
                log(&format!("characters: {file}: not read ({why})"));
                notes.push(format!("{file}: {why}"));
            }
        }
    }
    (out, notes)
}

/// The game's tint palettes for the Fur tab's zone colours: villain-wear-fur-palette.tsv beside the DLL (built
/// locally by tools/furmat/tint_palettes.py --menu from the user's own files). Missing or unreadable: empty table.
pub fn fur_palettes() -> cac_core::fur_palette::PaletteTable {
    const FILE: &str = "villain-wear-fur-palette.tsv";
    let Some(text) = crate::read_data_or_builtin(FILE, 1024 * 1024) else { return Default::default() };
    let (t, bad) = cac_core::fur_palette::PaletteTable::parse(&text);
    log(&format!("fur tab: {} palettes from {FILE}{}", t.palettes().len(), if bad.is_empty() { String::new() } else { format!("; unreadable lines {bad:?}") }));
    t
}

/// The Fur tab's items: villain-wear-furry.tsv beside the DLL (the furry aggro list), sorted. Missing: empty (no tab).
pub fn fur_list() -> Vec<u32> {
    let Some(text) = crate::read_data_or_builtin(crate::furry_aggro::LIST_FILE, 1024 * 1024) else { return Vec::new() };
    let (v, warn) = crate::furry_aggro_logic::parse_furry_list(&text);
    log(&format!("fur tab: {} items from {}{}", v.len(), crate::furry_aggro::LIST_FILE, if warn.is_empty() { String::new() } else { format!("; {}", warn.join("; ")) }));
    v
}

/// Items the game does not load by default: villain-wear-unavailable.tsv beside the DLL (findings/DQ-unloaded-packs.md).
/// Missing: none (every card shown and previewable as before).
pub fn unavailable_list() -> cac_core::unavailable::Unavailable {
    let file = cac_core::unavailable::FILE;
    let Some(text) = crate::read_data_or_builtin(file, 1024 * 1024) else { return Default::default() };
    let (t, bad) = cac_core::unavailable::parse(&text);
    let mut ids: Vec<u32> = t.keys().copied().collect();
    ids.sort_unstable();
    log(&format!(
        "unavailable: {} items the game does not load, hidden unless \"Show unavailable\", never previewed, from {file}: {ids:08x?}{}",
        t.len(),
        if bad.is_empty() { String::new() } else { format!("; unreadable lines {bad:?}") }
    ));
    t
}

/// Add-on settings files beside our data whose lines travel with a character (NSFWear's per-model tone books:
/// `<kind> <model key hex> ...`).
const ADDON_FILES: [&str; 3] = ["villain-wear-areola.txt", "villain-wear-vulva.txt", "villain-wear-penis.txt"];

/// Whether a piece belongs to an add-on (NSFWear's layers and cards): an add-on item or one of our added skin items.
fn is_addon_piece(item: u32) -> bool {
    cac_core::addon::is_protected_item(item) || crate::add_items_logic::is_added(item) || crate::add_items_logic::is_fur_child(item) || crate::add_items_logic::is_garment_item(item)
}

/// The add-on lines of a character: `file <name> <line>` for every tone line of the add-on files, only when the look
/// has add-on pieces or an add-on is installed (no add-on: nothing is written).
fn addon_lines(look: &Appearance) -> Vec<String> {
    if !cac_core::addon::is_present() && !look.outfit.pieces().iter().any(|p| is_addon_piece(p.item)) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for name in ADDON_FILES {
        let Some(text) = crate::beside(name).and_then(|p| std::fs::read_to_string(p).ok()) else { continue };
        for l in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).take(64) {
            out.push(format!("file {name} {l}"));
        }
    }
    out
}

/// Files a character's add-on lines: a tone line goes into its file when that file has no line for the same kind and
/// model yet (a character moved to a new install brings its tones; one already set here is never replaced).
fn file_addon_lines(file: &str, lines: &[String]) {
    let mut added = 0;
    for name in ADDON_FILES {
        let mine: Vec<&str> = lines.iter().filter_map(|l| l.strip_prefix("file ")?.strip_prefix(name)?.strip_prefix(' ')).collect();
        if mine.is_empty() {
            continue;
        }
        let Some(path) = crate::beside(name) else { continue };
        let mut text = std::fs::read_to_string(&path).unwrap_or_default();
        let key = |l: &str| l.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
        let have: Vec<String> = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(key).collect();
        let mut changed = false;
        for l in mine {
            if l.split_whitespace().count() >= 3 && !have.contains(&key(l)) {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(l);
                text.push('\n');
                changed = true;
                added += 1;
            }
        }
        if changed && !crate::write_beside_atomic(name, &text) {
            log(&format!("characters: {file}: {name} could not be written"));
        }
    }
    if added > 0 {
        log(&format!("characters: {file}: {added} add-on tone lines filed (none replaced)"));
    }
}
