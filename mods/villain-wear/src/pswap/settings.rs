//! The mod's settings: `protagonist-swap.ini` beside the DLL, read again every second while the game
//! runs, and set from the F5 menu (which writes the file). For each of the two leads: which
//! character's look they wear, and which of that character's looks.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering::Relaxed};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Wardrobe {
    Off,
    On,
    Auto,
}

/// A character a lead can wear the look of: the name in the file, the name in the menu, and the
/// game's 64-bit key of the character's model (0: the lead as the game has them). The keys are
/// those of Menyoo DX12 3.1.0's names.json (MIT), whose keys for cs_vicki and the two leads are
/// the ones this mod had already.
#[derive(Clone, Copy)]
pub struct Character {
    pub id: &'static str,
    pub name: &'static str,
    pub key: u64,
}

/// The leads: 0 Lucia, 1 Jason.
pub const LEADS: usize = 2;

/// The characters seen working for each lead (by id), in the order the menu has had them: the
/// "main cast", first in the lead's list. Everyone else of `roster::ALL` follows, for both leads
/// alike (asked for on Discord, 2026-12-06 and 07: Mia, Kat, "Mathias" = cs_mattia, and a man for
/// Lucia or a woman for Jason): the lead's own kind by name, then those whose name does not tell,
/// then the other kind. The other kind is experimental: a man's look on Lucia's own skeleton has
/// stretched hands (the user, 2026-12-07); women on Lucia and men on Jason looked right. One
/// that cannot be worn is said so in the menu.
const TESTED: [&[&str]; LEADS] = [&["vicki", "mandy", "baelux", "roxy"], &["cal", "boobie", "drequan", "raul", "brian"]];
const OWN_KIND: [u8; LEADS] = [b'f', b'm'];
/// The leads' own models (player_story000_00 and _01). Each lead is offered the other one, at
/// the end of the main cast (asked for on 2026-12-07: "why can't Lucy be Jason and Jason Lucia"):
/// in Lucia's list "jason" is Jason the character, in Jason's "lucia" is Lucia.
pub const LEAD_KEYS: [u64; LEADS] = [0x6b13_b6b4_3f95_9856, 0xfbf1_dae4_1545_b75d];
static ROSTERS: [OnceLock<Vec<Character>>; LEADS] = [OnceLock::new(), OnceLock::new()];

/// The characters offered for a lead: the lead, the main cast, then all the others by group.
pub fn roster(lead: usize) -> &'static [Character] {
    ROSTERS[lead].get_or_init(|| {
        let all = super::roster::ALL;
        let make = |c: &(&'static str, &'static str, u64, u8)| Character { id: c.0, name: c.1, key: c.2 };
        let mut list = vec![Character { id: ["lucia", "jason"][lead], name: ["Lucia (herself)", "Jason (himself)"][lead], key: 0 }];
        list.extend(TESTED[lead].iter().filter_map(|id| all.iter().find(|c| c.0 == *id)).map(make));
        list.push(Character { id: ["jason", "lucia"][lead], name: ["Jason", "Lucia"][lead], key: LEAD_KEYS[1 - lead] });
        let rest = |kind: u8| all.iter().filter(move |c| c.3 == kind && !TESTED[lead].contains(&c.0));
        let other = if lead == 0 { b'm' } else { b'f' };
        list.extend(rest(OWN_KIND[lead]).map(make));
        list.extend(rest(b'?').map(make));
        list.extend(rest(other).map(make));
        list
    })
}

/// The characters a lead was last given in the picker (ids, newest first, five at most), kept
/// in the file: the picker shows them first.
static RECENT: Mutex<[Vec<&'static str>; LEADS]> = Mutex::new([Vec::new(), Vec::new()]);
/// EXPERIMENTAL (alpha 1.5): the lead is built from the character's own model, skeleton and
/// all, where otherwise the lead keeps their own model and wears the character's look. Off
/// unless the file or the menu says so. See `wears::build_entered`.
static BODY: [AtomicBool; LEADS] = [AtomicBool::new(false), AtomicBool::new(false)];
/// Whether the body switch is offered at all. Off since alpha 1.5 test 6: on test 4 it worked
/// (a new game with Lucia built from Raul's model and Jason from Vicki's), but the lead built
/// that way had no voice once rebuilt, no melee, and a red health bar until a save and load
/// made while playing as them (the user, 2026-12-07). Left out of the release until what a
/// playable lead's model carries can be given to the other model. The file's lines are still
/// read and kept, so turning this on brings a setting back as it was.
pub const BODY_SWITCH: bool = true;
/// TEST 22: whose moves (the brawling style) a lead built from a character's model gets:
/// 0 the lead's own, 1 the other lead's, 2 the character's own. See `wears::body_lend`.
static MOVES: [AtomicU8; LEADS] = [AtomicU8::new(0), AtomicU8::new(0)];

/// Alpha 2.2: the key that opens and closes the menu (`menu_key` in the file: F1 to F12, or a
/// Windows virtual-key code like 0x77). F5 unless the file says otherwise.
static MENU_KEY: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0x74);

/// Named keys besides F1-F12, A-Z, 0-9 and Numpad0-9.
const KEY_NAMES: [(u16, &str); 13] = [
    (0x2D, "Insert"), (0x2E, "Delete"), (0x24, "Home"), (0x23, "End"), (0x21, "PageUp"), (0x22, "PageDown"),
    (0x13, "Pause"), (0x91, "ScrollLock"), (0x09, "Tab"), (0x08, "Backspace"), (0xC0, "Tilde"), (0x6A, "NumpadMultiply"), (0x6D, "NumpadMinus"),
];

/// A key's name for the menu and the file: "F8", "Insert", "M", "Numpad5", or the code as "0x77".
pub fn key_name(k: u16) -> String {
    match k {
        0x70..=0x7B => format!("F{}", k - 0x6F),
        0x41..=0x5A | 0x30..=0x39 => (k as u8 as char).to_string(),
        0x60..=0x69 => format!("Numpad{}", k - 0x60),
        _ => KEY_NAMES.iter().find(|n| n.0 == k).map_or_else(|| format!("{k:#04x}"), |n| n.1.to_string()),
    }
}

/// Whether a key may open the menu: not the keys the menu itself uses (arrows, Enter, Escape),
/// not mouse buttons, Shift, Ctrl, Alt or the Windows keys.
pub fn key_allowed(k: u16) -> bool {
    (0x08..=0xFE).contains(&k) && !matches!(k, 0x0D | 0x1B | 0x25..=0x28 | 0x10..=0x12 | 0xA0..=0xA5 | 0x5B | 0x5C)
}

fn parse_menu_key(v: &str) -> Option<u16> {
    let v = v.trim();
    let k = if let Some(hex) = v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
        u16::from_str_radix(hex, 16).ok()?
    } else {
        (0x08..=0xFEu16).find(|k| key_name(*k).eq_ignore_ascii_case(v))?
    };
    key_allowed(k).then_some(k)
}

pub fn moves(lead: usize) -> u8 {
    MOVES[lead].load(Relaxed).min(2)
}

fn moves_text(lead: usize) -> &'static str {
    ["own", "other", "theirs"][moves(lead) as usize]
}

/// TEST 25: further words of a lead's model record (offsets) lent with Body: Theirs, from the ini
/// line `lend_extra` (hex offsets, comma separated): to find the one behind the health bar.
static LEND_EXTRA: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Test 28: the full spoof found on 2026-12-09 (every word of the lead's record that loads safely
/// on a character's body; 1c0 among them cures the red health bar). Used when the ini names none.
const LEND_DEFAULT: [usize; 19] = [0x170, 0x17c, 0x1fc, 0x218, 0x228, 0x240, 0x244, 0x19c, 0x1c0, 0x1cc, 0x1d4, 0x1d8, 0x204, 0x208, 0x234, 0x268, 0x26c, 0x288, 0x294];

pub fn lend_extra() -> Vec<usize> {
    let v = LEND_EXTRA.lock().map(|v| v.clone()).unwrap_or_default();
    if v.is_empty() { LEND_DEFAULT.to_vec() } else { v }
}

fn lend_extra_text() -> String {
    lend_extra().iter().map(|o| format!("{o:x}")).collect::<Vec<_>>().join(", ")
}

fn recent_text(lead: usize) -> String {
    RECENT.lock().map(|r| r[lead].join(", ")).unwrap_or_default()
}

/// Whether the lead is to be built from the character's own model (experimental).
pub fn body_theirs(lead: usize) -> bool {
    BODY_SWITCH && BODY[lead].load(Relaxed)
}

/// What the file says of the body switch, kept as it is while the switch is not offered.
fn body_text(lead: usize) -> &'static str {
    if BODY[lead].load(Relaxed) { "theirs" } else { "own" }
}
/// Both leads start as themselves; a character is chosen in the menu.
static CHARACTER: [AtomicUsize; LEADS] = [AtomicUsize::new(0), AtomicUsize::new(0)];
static LOOK: [AtomicUsize; LEADS] = [AtomicUsize::new(0), AtomicUsize::new(0)];
/// On unless the file says off: Lucia's 2 (`Auto` = `wardrobe = on`, blocks outfits made for Lucia herself so spawn
/// keeps the swapped character), Jason's 1 (`On`), matching upstream Protagonist Swap.
static WARDROBE: [AtomicU8; LEADS] = [AtomicU8::new(2), AtomicU8::new(1)];
/// Per lead: a story character was just picked in the model menu (Apply), so the game's own outfits stay off the
/// look until the owner turns the wardrobe on or picks a look in the menu. This session only: never written to the
/// file, so `wardrobe = always` in it still applies at the next start.
static PICK_HOLD: [AtomicBool; LEADS] = [const { AtomicBool::new(false) }; LEADS];
static RESTORE: AtomicBool = AtomicBool::new(false);
/// Set once the first read of the file has put the spawn hold ([`startup_hold`]).
static STARTUP_DONE: AtomicBool = AtomicBool::new(false);
/// "Swap places" (alpha 1.3): the character a lead plays as is shown as that lead wherever the
/// game has them, so that no scene shows the same character twice (off unless the file or the
/// menu says on).
static PLACES: AtomicBool = AtomicBool::new(true);
/// Whether Lucia has ever played as another character with this settings file. Only then does
/// the mod give her her own look back when she is herself again (`wears::Lead::worn`, "the way
/// back"). Before alpha 1.3.1 that ran for everyone, also with nothing chosen yet: a report of
/// 2026-12-06 (alpha 1.2 and 1.3, another build of the runtime, nobody chosen) crashed at every
/// load right after the mod had read an outfit of Lucia's own with only her head in it, which
/// that rule took for one made as another character.
static SWAPPED: [AtomicBool; LEADS] = [AtomicBool::new(false), AtomicBool::new(false)];
/// Held while the file is read or written, so that a read never puts back what the menu has
/// just changed.
static FILE: Mutex<()> = Mutex::new(());

pub fn character_index(lead: usize) -> usize {
    CHARACTER[lead].load(Relaxed).min(roster(lead).len() - 1)
}

/// A person of any model a lead wears instead of a roster character (Villain Wear's random character, owner 12-16):
/// its model key, 0 = none. Set by `<lead> = 0x<key>` in the file.
static PERSON: [AtomicU64; LEADS] = [AtomicU64::new(0), AtomicU64::new(0)];

pub fn character(lead: usize) -> Character {
    match PERSON[lead].load(Relaxed) {
        0 => roster(lead)[character_index(lead)],
        key => Character { id: "person", name: "this person", key },
    }
}

/// The file's value for a lead's character: a roster id, or the person's key.
fn character_text(lead: usize) -> String {
    match PERSON[lead].load(Relaxed) {
        0 => character(lead).id.to_string(),
        key => format!("{key:#018x}"),
    }
}

/// `0x<hex>` as a model key.
fn person_key(v: &str) -> Option<u64> {
    u64::from_str_radix(v.strip_prefix("0x")?, 16).ok().filter(|k| *k != 0)
}

pub fn look(lead: usize) -> usize {
    let n = LOOK[lead].load(Relaxed);
    if character(lead).key == crate::appearance_logic::VICKI_KEY && !crate::addon_host::is_loaded() && matches!(n, 13 | 14) {
        return 0;
    }
    n
}

/// Whether the game's own composed outfits (its wardrobe, barber, shops, a save's) go on a
/// lead who wears a character. AUTO is Lucia's only; for Jason it counts as ON.
/// What is in force now: the file's value, OFF while a pick in the model menu holds the look ([`hold_pick`]).
pub fn wardrobe(lead: usize) -> Wardrobe {
    held_over(lead, wardrobe_saved(lead), PICK_HOLD[lead].load(Relaxed))
}

/// The value the file keeps (what the menu's wardrobe switch set, or the file said), without the session hold.
pub fn wardrobe_saved(lead: usize) -> Wardrobe {
    match WARDROBE[lead].load(Relaxed) {
        1 => Wardrobe::On,
        2 => Wardrobe::Auto,
        _ => Wardrobe::Off,
    }
}

/// The wardrobe in force: a pick hold only clamps Lucia's `always` (`Wardrobe::On`) down to `Auto` (`wardrobe = on`)
/// so Lucia's own story outfits cannot overwrite the swapped character, while in-game stores, barber, and home wardrobe
/// stay editable by default for both Lucia (`Auto`) and Jason (`On`).
fn held_over(lead: usize, saved: Wardrobe, hold: bool) -> Wardrobe {
    if hold && lead == 0 && saved == Wardrobe::On {
        Wardrobe::Auto
    } else {
        saved
    }
}

/// Villain Wear 12-13 (owner): Apply of a story character in the model menu. The look picked must be what the lead
/// wears, also with `wardrobe = always` (the game re-dressed Lucia in its own outfits seconds after Apply). The game's
/// wardrobe stays off for this lead, this session only, until the owner switches the wardrobe on in the menu or picks
/// a look there ([`set_wardrobe`], [`set_look`]).
pub fn hold_pick(lead: usize) {
    if let Some(h) = PICK_HOLD.get(lead) {
        h.store(true, Relaxed);
    }
}

/// Whether the game's own outfits are held off at spawn: Lucia (`lead == 0`) plays a story character (`character_key`
/// not 0, keeping her own model and wearing the look) and the file's wardrobe lets every game outfit win (`always`,
/// stored as `Wardrobe::On`). Jason's `jason_wardrobe = on` also parses as `Wardrobe::On` (he has no `Auto`), so he
/// must not be held off at startup. Without this for Lucia the save's own outfit (made for Lucia herself) went on
/// seconds after the first dressing at every spawn/load (owner 12-13: `lucia = mandy`, `wardrobe = always`);
/// [`hold_pick`] covered only an Apply made in the same session.
pub fn startup_hold(lead: usize, character_key: u64, saved: Wardrobe) -> bool {
    lead == 0 && character_key != 0 && saved == Wardrobe::On
}

/// The mod off: nobody is dressed in another look, and Lucia gets her own look back.
pub fn restore() -> bool {
    RESTORE.load(Relaxed)
}

/// Whether a lead has ever played as another character (see [`SWAPPED`]).
pub fn swapped(lead: usize) -> bool {
    SWAPPED[lead].load(Relaxed)
}

/// Whether the character a lead plays as is shown as that lead (the two swap places).
pub fn swap_places() -> bool {
    PLACES.load(Relaxed)
}

/// The settings file's comment over the built-in Protagonist Swap's lines (`story_` keys). Read again while the
/// title runs, so a hand edit takes effect.
const HEAD: &str = "\
# Protagonist Swap (built in): story_mod on|off; story_lucia / story_jason: the lead, a character's id or a person key 0x...; story_lucia_look / story_jason_look: that character's outfit from 0; story_wardrobe off|on|always and story_jason_wardrobe off|on: the game's outfits on the character; story_swap_places on|off; story_lucia_body / story_jason_body own|theirs (experimental, after a load); story_lucia_moves / story_jason_moves own|other|theirs (with body theirs); story_lend_extra: test offsets; story_*_recent and story_*_was_swapped are kept by Villain Wear";

/// How every wording of [`HEAD`] starts.
const HEAD_START: &str = "# Protagonist Swap (built in)";

/// Keys in the settings file carry this prefix; the old file (protagonist-swap.ini) has none.
const PREFIX: &str = "story_";

/// The old file of the standalone mod and of earlier builds: read once into the settings file, never written again
/// (left in place, so an earlier build still finds it).
const OLD_FILE: &str = "protagonist-swap.ini";

pub fn file() -> Option<PathBuf> {
    super::DATA_DIR.get().map(|dir| dir.join(cac_core::menu_settings::FILE))
}

fn old_file() -> Option<PathBuf> {
    super::DATA_DIR.get().map(|dir| dir.join(OLD_FILE))
}

fn text_now() -> String {
    let lines: [(&str, String); 16] = [
        ("mod", if restore() { "off" } else { "on" }.into()),
        ("lucia", character_text(0)),
        ("lucia_look", look(0).to_string()),
        ("wardrobe", match wardrobe_saved(0) { Wardrobe::Off => "off", Wardrobe::On => "always", Wardrobe::Auto => "on" }.into()),
        ("jason", character_text(1)),
        ("jason_look", look(1).to_string()),
        ("jason_wardrobe", if wardrobe_saved(1) == Wardrobe::Off { "off" } else { "on" }.into()),
        ("swap_places", if swap_places() { "on" } else { "off" }.into()),
        ("lucia_was_swapped", if swapped(0) { "yes" } else { "no" }.into()),
        ("jason_was_swapped", if swapped(1) { "yes" } else { "no" }.into()),
        ("lucia_body", body_text(0).into()),
        ("jason_body", body_text(1).into()),
        ("lucia_moves", moves_text(0).into()),
        ("jason_moves", moves_text(1).into()),
        ("lend_extra", lend_extra_text()),
        ("lucia_recent", recent_text(0)),
    ];
    let mut out = format!("{HEAD}\n");
    for (k, v) in lines.iter().map(|(k, v)| (*k, v.as_str())).chain(std::iter::once(("jason_recent", recent_text(1).as_str()))) {
        out.push_str(&format!("{PREFIX}{k} = {v}\n"));
    }
    out
}

fn summary() -> String {
    format!(
        "settings: mod {}, Lucia as {} look {}, wardrobe {:?}, Jason as {} look {}, wardrobe {:?}, swap places {}",
        if restore() { "OFF" } else { "ON" },
        character(0).name,
        look(0),
        wardrobe(0),
        character(1).name,
        look(1),
        wardrobe(1),
        if swap_places() { "ON" } else { "OFF" }
    )
}

/// Reads the file (writing one if there is none). Returns a line for the log when something
/// changed.
/// Modification time and length of the settings file as last read or written by us.
static SEEN: Mutex<Option<(std::time::SystemTime, u64)>> = Mutex::new(None);

fn stamp_of(path: &std::path::Path) -> Option<(std::time::SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

pub fn reload() -> Option<String> {
    let _held = FILE.lock().unwrap_or_else(|e| e.into_inner());
    let path = file()?;
    // Unchanged since our own last read or write: nothing to parse (the hand-edit reload runs every second).
    let stamp = stamp_of(&path);
    if stamp.is_some() && *SEEN.lock().unwrap_or_else(|e| e.into_inner()) == stamp {
        return None;
    }
    // there but unreadable now (locked by an editor or a scanner): tried again next second, nothing written
    let text = cac_core::menu_settings::read_existing(&path)?;
    *SEEN.lock().unwrap_or_else(|e| e.into_inner()) = stamp;
    let before = summary();
    match source(&text) {
        Source::Settings => parse(&text, Some(PREFIX)),
        // first read of this session with no story_ lines yet: the old file's choices move into the settings file.
        // Once only: a settings file that cannot be written must not have the old file read over this session's
        // choices every second.
        Source::Old if !MIGRATED.swap(true, Relaxed) => {
            let old_path = old_file()?;
            let old = std::fs::read_to_string(&old_path).unwrap_or_default();
            parse(&old, None);
            let into = if save() { "read into" } else { "read, but could NOT be written to" };
            crate::log(&format!("pswap: settings: {} {into} {} (the old file is left as it was)", old_path.display(), path.display()));
        }
        Source::Old | Source::Defaults => {
            save();
        }
    }

    // A file of an earlier version, or one written by hand, with a character for Lucia: she has
    // played as someone else. Kept in the file from here on.
    for lead in 0..LEADS {
        if character(lead).key != 0 && !SWAPPED[lead].swap(true, Relaxed) {
            save();
        }
    }
    // The first read of a session: the picked look holds at spawn too, not only after an Apply (cleared by the menu's
    // wardrobe switch or a look pick, like [`hold_pick`]).
    if !STARTUP_DONE.swap(true, Relaxed) {
        for lead in 0..LEADS {
            if startup_hold(lead, character(lead).key, wardrobe_saved(lead)) {
                hold_pick(lead);
            }
        }
    }
    let after = summary();
    (after != before).then_some(after)
}

/// The menu's changes: applied at once and written to the file, so the next start keeps them.
///
/// Picks a preset look for `lead` while keeping in-game wardrobe/stores editable (`Auto` for Lucia, `On` for Jason).
/// If Lucia had `always` (`Wardrobe::On`), `hold_pick` clamps it to `Auto` (`wardrobe = on`) for this session so
/// Lucia's own story outfits never overwrite the picked character while stores, barber, and home wardrobe stay open.
pub fn set_look(lead: usize, n: usize) {
    if character(lead).key == crate::appearance_logic::VICKI_KEY && !crate::addon_host::is_loaded() && matches!(n, 13 | 14) {
        return;
    }
    let _held = FILE.lock().unwrap_or_else(|e| e.into_inner());
    LOOK[lead].store(n.min(63), Relaxed);
    if lead == 0 && wardrobe_saved(lead) == Wardrobe::On {
        PICK_HOLD[lead].store(true, Relaxed);
    } else {
        PICK_HOLD[lead].store(false, Relaxed);
    }
    save();
}

/// Another character for a lead: their looks are numbered anew, so the look goes back to 0.
#[cfg(test)]
pub fn set_character(lead: usize, index: usize) {
    let _held = FILE.lock().unwrap_or_else(|e| e.into_inner());
    CHARACTER[lead].store(index.min(roster(lead).len() - 1), Relaxed);
    PERSON[lead].store(0, Relaxed);
    LOOK[lead].store(0, Relaxed);
    if character(lead).key != 0 {
        SWAPPED[lead].store(true, Relaxed);
        let id = character(lead).id;
        if let Ok(mut r) = RECENT.lock() {
            r[lead].retain(|x| *x != id);
            r[lead].insert(0, id);
            r[lead].truncate(5);
        }
    }
    save();
}

pub fn set_wardrobe(lead: usize, w: Wardrobe) {
    let _held = FILE.lock().unwrap_or_else(|e| e.into_inner());
    PICK_HOLD[lead].store(false, Relaxed);
    WARDROBE[lead].store(
        match w {
            Wardrobe::Off => 0,
            Wardrobe::On => 1,
            Wardrobe::Auto => 2,
        },
        Relaxed,
    );
    save();
}

/// A lead's fighting moves with the character's body (0 own, 1 the other lead's, 2 the character's).
pub fn set_moves(lead: usize, m: u8) {
    let _held = FILE.lock().unwrap_or_else(|e| e.into_inner());
    MOVES[lead].store(m.min(2), Relaxed);
    save();
}

pub fn set_swap_places(on: bool) {
    let _held = FILE.lock().unwrap_or_else(|e| e.into_inner());
    PLACES.store(on, Relaxed);
    save();
}

pub fn set_restore(off: bool) {
    let _held = FILE.lock().unwrap_or_else(|e| e.into_inner());
    RESTORE.store(off, Relaxed);
    save();
}

/// A lead plays as `id`, in memory and in the file: a roster id (as `lucia = <id>` in the file), the lead's own name
/// (plays as themself), or a person key `0x...`. Does what [`reload`] does for that line, and what a pick in the model
/// menu does: the look goes back to 0, the lead has played as another, the picked character leads the recent list, and
/// the game's own outfits stay off the look this session ([`hold_pick`]).
pub fn set_by_id(lead: usize, id: &str) -> Result<(), String> {
    if lead >= LEADS {
        return Err(format!("no lead {lead}"));
    }
    let _held = FILE.lock().unwrap_or_else(|e| e.into_inner());
    apply_id(lead, id)?;
    save();
    Ok(())
}

/// [`set_by_id`] without the lock and the write.
fn apply_id(lead: usize, id: &str) -> Result<(), String> {
    let v = id.trim().to_ascii_lowercase();
    if let Some(i) = roster(lead).iter().position(|c| c.id == v) {
        CHARACTER[lead].store(i, Relaxed);
        PERSON[lead].store(0, Relaxed);
    } else if let Some(key) = person_key(&v) {
        PERSON[lead].store(key, Relaxed);
    } else {
        return Err(format!("unknown character `{id}`"));
    }
    LOOK[lead].store(0, Relaxed);
    let who = character(lead);
    PICK_HOLD[lead].store(who.key != 0, Relaxed);
    if who.key != 0 {
        RESTORE.store(false, Relaxed);
        SWAPPED[lead].store(true, Relaxed);
        if who.id != "person" {
            if let Ok(mut r) = RECENT.lock() {
                r[lead].retain(|x| *x != who.id);
                r[lead].insert(0, who.id);
                r[lead].truncate(5);
            }
        }
    }
    Ok(())
}

/// A lead plays as the person of `key` on that person's own body (`<lead>_body = theirs`).
pub fn set_person_body_theirs(lead: usize, key: u64) -> Result<(), String> {
    if lead >= LEADS {
        return Err(format!("no lead {lead}"));
    }
    let _held = FILE.lock().unwrap_or_else(|e| e.into_inner());
    apply_id(lead, &format!("{key:#018x}"))?;
    BODY[lead].store(true, Relaxed);
    save();
    Ok(())
}

/// Everything the menu can change, to put back as it was.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    character: [usize; LEADS],
    person: [u64; LEADS],
    look: [usize; LEADS],
    body: [bool; LEADS],
    wardrobe: [u8; LEADS],
    pick_hold: [bool; LEADS],
    swapped: [bool; LEADS],
    recent: [Vec<&'static str>; LEADS],
    restore: bool,
}

impl Snapshot {
    /// Lead `lead` as themself (their own roster entry, first look), in this copy only: the live settings stay.
    pub fn as_themself(&mut self, lead: usize) -> Result<(), String> {
        let own = ["lucia", "jason"].get(lead).ok_or_else(|| format!("no lead {lead}"))?;
        let i = roster(lead).iter().position(|c| c.id == *own).ok_or_else(|| format!("`{own}` not in the roster"))?;
        self.character[lead] = i;
        self.person[lead] = 0;
        self.look[lead] = 0;
        self.pick_hold[lead] = false;
        Ok(())
    }
}

pub fn snapshot() -> Snapshot {
    let _held = FILE.lock().unwrap_or_else(|e| e.into_inner());
    Snapshot {
        character: std::array::from_fn(|i| CHARACTER[i].load(Relaxed)),
        person: std::array::from_fn(|i| PERSON[i].load(Relaxed)),
        look: std::array::from_fn(|i| LOOK[i].load(Relaxed)),
        body: std::array::from_fn(|i| BODY[i].load(Relaxed)),
        wardrobe: std::array::from_fn(|i| WARDROBE[i].load(Relaxed)),
        pick_hold: std::array::from_fn(|i| PICK_HOLD[i].load(Relaxed)),
        swapped: std::array::from_fn(|i| SWAPPED[i].load(Relaxed)),
        recent: RECENT.lock().map(|r| r.clone()).unwrap_or_default(),
        restore: RESTORE.load(Relaxed),
    }
}

/// Puts `s` back in memory and the file. A lead whose character, person or look changes is dressed again by the
/// swap's tick, which sees the change as it does one made by the file ([`wears::tick_now`]).
pub fn restore_snapshot(s: &Snapshot) {
    let _held = FILE.lock().unwrap_or_else(|e| e.into_inner());
    for lead in 0..LEADS {
        CHARACTER[lead].store(s.character[lead], Relaxed);
        PERSON[lead].store(s.person[lead], Relaxed);
        LOOK[lead].store(s.look[lead], Relaxed);
        BODY[lead].store(s.body[lead], Relaxed);
        WARDROBE[lead].store(s.wardrobe[lead], Relaxed);
        PICK_HOLD[lead].store(s.pick_hold[lead], Relaxed);
        SWAPPED[lead].store(s.swapped[lead], Relaxed);
    }
    if let Ok(mut r) = RECENT.lock() {
        *r = s.recent.clone();
    }
    RESTORE.store(s.restore, Relaxed);
    save();
}

/// Where this session's choices come from.
#[derive(Debug, PartialEq)]
enum Source {
    /// The settings file has the built-in Protagonist Swap's lines.
    Settings,
    /// It has none yet, and the old file is there: moved over once.
    Old,
    /// Neither: the defaults, written to the settings file.
    Defaults,
}

/// The old file was read this session (it is read at most once).
static MIGRATED: AtomicBool = AtomicBool::new(false);

fn source(settings_text: &str) -> Source {
    let ours = settings_text.lines().any(|l| l.trim_start_matches('\u{feff}').trim_start().to_ascii_lowercase().starts_with(PREFIX) && l.contains('='));
    if ours {
        Source::Settings
    } else if old_file().is_some_and(|p| p.is_file()) {
        Source::Old
    } else {
        Source::Defaults
    }
}

/// Reads `key = value` lines into the settings: with `prefix`, only the lines whose key has it (the shared settings
/// file); without, every line (the old file).
fn parse(text: &str, prefix: Option<&str>) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for line in text.lines() {
        let line = line.split([';', '#']).next().unwrap_or("").trim();
        let Some((k, v)) = line.split_once('=') else { continue };
        let k = k.trim().to_ascii_lowercase();
        let k = match prefix {
            Some(p) => match k.strip_prefix(p) {
                Some(k) => k.to_owned(),
                None => continue,
            },
            None => k,
        };
        let v = v.trim().to_ascii_lowercase();
        let number = v.parse::<usize>().ok().filter(|n| *n < 64);
        let named = |lead: usize| roster(lead).iter().position(|c| c.id == v);
        match k.as_str() {
            "mod" => RESTORE.store(matches!(v.as_str(), "off" | "0"), Relaxed),
            "wardrobe" | "lucia_wardrobe" => WARDROBE[0].store(
                match v.as_str() {
                    // "on" is what "auto" was (and "auto" is still read): the menu has
                    // only OFF and ON for Lucia since 0.6.0.
                    "on" | "1" | "auto" => 2,
                    // Villain Wear 12-12 (owner): the game's wardrobe, barber and shops always win on Lucia,
                    // also an outfit made for Lucia herself
                    "always" | "2" => 1,
                    _ => 0,
                },
                Relaxed,
            ),
            "jason_wardrobe" => WARDROBE[1].store(if matches!(v.as_str(), "off" | "0") { 0 } else { 1 }, Relaxed),
            "swap_places" => PLACES.store(matches!(v.as_str(), "on" | "1"), Relaxed),
            "lucia_body" => BODY[0].store(v == "theirs", Relaxed),
            "jason_body" => BODY[1].store(v == "theirs", Relaxed),
            "lend_extra" => {
                let list: Vec<usize> = v.split(',').filter_map(|x| usize::from_str_radix(x.trim().trim_start_matches("0x").trim_start_matches('+'), 16).ok()).collect();
                if let Ok(mut e) = LEND_EXTRA.lock() {
                    *e = list;
                }
            }
            "menu_key" => MENU_KEY.store(parse_menu_key(&v).unwrap_or(0x74), Relaxed),
            "lucia_moves" | "jason_moves" => MOVES[usize::from(k == "jason_moves")].store(
                match v.as_str() {
                    "other" => 1,
                    "theirs" => 2,
                    _ => 0,
                },
                Relaxed,
            ),
            "lucia_recent" | "jason_recent" => {
                let lead = usize::from(k == "jason_recent");
                let ids: Vec<&'static str> = v.split(',').filter_map(|id| roster(lead).iter().find(|c| c.key != 0 && c.id == id.trim()).map(|c| c.id)).take(5).collect();
                if let Ok(mut r) = RECENT.lock() {
                    r[lead] = ids;
                }
            }
            "lucia_was_swapped" => {
                // Never taken back by the file: once yes, yes.
                if matches!(v.as_str(), "yes" | "on" | "1") {
                    SWAPPED[0].store(true, Relaxed);
                }
            }
            "jason_was_swapped" => {
                if matches!(v.as_str(), "yes" | "on" | "1") {
                    SWAPPED[1].store(true, Relaxed);
                }
            }
            // `look` is alpha 4.0's name for Lucia's.
            "look" | "lucia_look" => {
                if let Some(n) = number {
                    LOOK[0].store(n, Relaxed);
                }
            }
            "jason_look" => {
                if let Some(n) = number {
                    LOOK[1].store(n, Relaxed);
                }
            }
            "lucia" | "jason" => {
                let lead = usize::from(k == "jason");
                if let Some(i) = named(lead) {
                    CHARACTER[lead].store(i, Relaxed);
                    PERSON[lead].store(0, Relaxed);
                } else if let Some(key) = person_key(&v) {
                    PERSON[lead].store(key, Relaxed);
                }
            }
            _ => {}
        }
    }
}

/// Writes the file with the current values (to a new file, then put in place, so that a read
/// never sees half of it). Called with [`FILE`] held. A file that is there but cannot be read is not written over
/// (the Settings page's lines in it would be lost). Returns whether it was written.
fn save() -> bool {
    let Some(path) = file() else { return false };
    let _file = cac_core::menu_settings::FILE_WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = path.with_extension("txt.new");
    let written = cac_core::menu_settings::read_existing(&path)
        // an earlier build's wording of the head comment goes (else each new wording would be added under it)
        .map(|old| old.lines().filter(|l| !l.starts_with(HEAD_START) || *l == HEAD).map(|l| format!("{l}\n")).collect::<String>())
        .is_some_and(|old| std::fs::write(&tmp, cac_core::menu_settings::merge(&old, &text_now())).is_ok() && std::fs::rename(&tmp, &path).is_ok());
    if written {
        // Our own write is not a hand edit: the reload must not read it back.
        *SEEN.lock().unwrap_or_else(|e| e.into_inner()) = stamp_of(&path);
    } else {
        crate::log(&format!("pswap settings: {} not written; the choice lasts until the title closes", path.display()));
    }
    written
}

/// Host tests that write a lead's settings (character, wardrobe, pick hold) hold this, so they do not see each other's
/// picks.
#[cfg(test)]
static LEAD0_TEST: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod hold_tests {
    use super::*;

    #[test]
    fn a_person_of_any_model_is_worn_by_key_and_a_roster_pick_takes_its_place() {
        let _lead0 = LEAD0_TEST.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(person_key("0x937b49e4afc23440"), Some(0x937b_49e4_afc2_3440));
        assert_eq!(person_key("cs_vicki"), None);
        assert_eq!(person_key("0x0"), None);
        PERSON[0].store(0x937b_49e4_afc2_3440, Relaxed);
        assert_eq!(character(0).key, 0x937b_49e4_afc2_3440);
        assert_eq!(character_text(0), "0x937b49e4afc23440");
        set_character(0, 0);
        assert_eq!(character(0).key, 0, "a roster pick (here Lucia herself) ends the person");
    }

    #[test]
    fn a_pick_hold_clamps_lucia_always_to_auto_and_keeps_stores_editable() {
        for saved in [Wardrobe::Off, Wardrobe::On, Wardrobe::Auto] {
            assert_eq!(held_over(0, saved, false), saved);
            assert_eq!(held_over(1, saved, false), saved);
        }
        assert_eq!(held_over(0, Wardrobe::On, true), Wardrobe::Auto);
        assert_eq!(held_over(0, Wardrobe::Auto, true), Wardrobe::Auto);
        assert_eq!(held_over(0, Wardrobe::Off, true), Wardrobe::Off);
        assert_eq!(held_over(1, Wardrobe::On, true), Wardrobe::On);
        assert_eq!(held_over(1, Wardrobe::Off, true), Wardrobe::Off);
    }

    #[test]
    fn apply_holds_lucia_always_as_auto_and_keeps_jason_stores_editable() {
        // Jason's slot: the snapshot test also writes and compares it, so both hold LEAD0_TEST; no file is set, so
        // save() writes nothing.
        let _lead0 = LEAD0_TEST.lock().unwrap_or_else(|e| e.into_inner());
        WARDROBE[1].store(1, Relaxed);
        hold_pick(1);
        assert_eq!(wardrobe(1), Wardrobe::On);
        assert_eq!(wardrobe_saved(1), Wardrobe::On);
        set_wardrobe(1, Wardrobe::On);
        assert_eq!(wardrobe(1), Wardrobe::On);
        hold_pick(1);
        set_look(1, 3);
        assert_eq!(wardrobe(1), Wardrobe::On, "picking a look keeps in-game stores/wardrobe editable");
        assert!(!PICK_HOLD[1].load(Relaxed));
        hold_pick(7);
    }

    #[test]
    fn spawn_holds_a_story_character_under_wardrobe_always_only() {
        assert!(startup_hold(0, 0x1234, Wardrobe::On));
        assert!(!startup_hold(0, 0, Wardrobe::On), "the lead as themselves: the game's wardrobe stays");
        assert!(!startup_hold(0, 0x1234, Wardrobe::Off));
        assert!(!startup_hold(0, 0x1234, Wardrobe::Auto), "Auto already keeps Lucia's own outfits off");
    }

    #[test]
    fn jason_wardrobe_on_is_not_held_off_at_startup_while_lucia_always_is() {
        // jason_wardrobe = on parses as Wardrobe::On (1), whereas Lucia uses Auto (2) for on and On (1) for always.
        assert!(!startup_hold(1, 0x1234, Wardrobe::On), "Jason with jason_wardrobe = on must not be forced Off at startup");
        assert!(!startup_hold(1, 0x1234, Wardrobe::Auto));
        assert!(!startup_hold(1, 0x1234, Wardrobe::Off));
        assert!(startup_hold(0, 0x1234, Wardrobe::On), "Lucia with wardrobe = always and a swapped character is held off at startup");
    }
}

#[cfg(test)]
mod by_id_tests {
    use super::*;

    #[test]
    fn set_by_id_reads_ids_names_and_keys_and_a_snapshot_puts_them_back() {
        let _lead0 = LEAD0_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let _g = FILE.lock().unwrap_or_else(|e| e.into_inner());
        drop(_g);
        let before = snapshot();
        assert!(set_by_id(0, "no_such_person").is_err());
        assert!(set_by_id(0, "0x0").is_err());
        assert!(set_by_id(0, " Mandy ").is_ok());
        assert_eq!(character(0).id, "mandy");
        assert_eq!(look(0), 0);
        assert!(swapped(0));
        assert_eq!(recent_text(0).split(", ").next(), Some("mandy"));
        assert!(set_by_id(0, "0x937b49e4afc23440").is_ok());
        assert_eq!(character(0).key, 0x937b_49e4_afc2_3440);
        assert!(set_by_id(0, "lucia").is_ok());
        assert_eq!(character(0).key, 0, "the lead's own name plays as themself");
        let mid = snapshot();
        assert!(set_person_body_theirs(1, 0x937b_49e4_afc2_3440).is_ok());
        assert_eq!(character(1).key, 0x937b_49e4_afc2_3440);
        assert!(BODY[1].load(Relaxed));
        assert_ne!(snapshot(), mid);
        restore_snapshot(&mid);
        assert_eq!(snapshot(), mid);
        restore_snapshot(&before);
        assert_eq!(snapshot(), before);
    }
}


#[cfg(test)]
mod file_tests {
    use super::*;

    /// One data folder for this test process (the settings' folder is set once).
    fn dir() -> PathBuf {
        let d = super::super::DATA_DIR.get_or_init(|| {
            let d = std::env::temp_dir().join(format!("vw-pswap-settings-{}", std::process::id()));
            let _ = std::fs::create_dir_all(&d);
            d
        });
        d.clone()
    }

    /// A fresh start: no files, nothing read yet, the defaults in memory.
    fn fresh() -> (PathBuf, PathBuf) {
        let d = dir();
        let (settings, old) = (d.join(cac_core::menu_settings::FILE), d.join(OLD_FILE));
        let _ = std::fs::remove_file(&settings);
        let _ = std::fs::remove_file(&old);
        *SEEN.lock().unwrap() = None;
        for lead in 0..LEADS {
            CHARACTER[lead].store(0, Relaxed);
            LOOK[lead].store(0, Relaxed);
            PERSON[lead].store(0, Relaxed);
            MOVES[lead].store(0, Relaxed);
            SWAPPED[lead].store(false, Relaxed);
            PICK_HOLD[lead].store(false, Relaxed);
        }
        WARDROBE[0].store(2, Relaxed);
        WARDROBE[1].store(1, Relaxed);
        PLACES.store(true, Relaxed);
        RESTORE.store(false, Relaxed);
        MIGRATED.store(false, Relaxed);
        (settings, old)
    }

    fn roster_id(lead: usize, n: usize) -> &'static str {
        roster(lead).iter().filter(|c| c.key != 0).nth(n).expect("a roster character").id
    }

    #[test]
    fn an_old_file_is_moved_into_the_settings_once_and_left_in_place() {
        let _lead0 = LEAD0_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let (settings, old) = fresh();
        let lucia = roster_id(0, 1);
        let old_text = format!("; the standalone mod's file\r\nmod = on\r\nlucia = {lucia}\r\nlucia_look = 3\r\nwardrobe = always\r\njason_wardrobe = off\r\nswap_places = on\r\njason_moves = theirs\r\nmenu_key = F6\r\n");
        std::fs::write(&old, &old_text).unwrap();
        std::fs::write(&settings, "# Villain Wear settings\nmask_vignette = on\n").unwrap();
        reload();
        assert_eq!((character(0).id, look(0), wardrobe_saved(0), wardrobe_saved(1), swap_places(), moves(1)), (lucia, 3, Wardrobe::On, Wardrobe::Off, true, 2));
        let text = std::fs::read_to_string(&settings).unwrap();
        assert!(text.contains("mask_vignette = on\n"), "the page's lines stay: {text}");
        for line in [format!("story_lucia = {lucia}"), "story_lucia_look = 3".into(), "story_wardrobe = always".into(), "story_swap_places = on".into(), "story_jason_moves = theirs".into()] {
            assert!(text.contains(&format!("{line}\n")), "{line} in {text}");
        }
        assert_eq!(std::fs::read_to_string(&old).unwrap(), old_text, "the old file is not touched");
        // a later session: the settings file is the source, the old file (even changed) is not read again
        std::fs::write(&old, "lucia = lucia\nswap_places = off\n").unwrap();
        fresh_memory_only();
        reload();
        assert_eq!((character(0).id, swap_places()), (lucia, true));
    }

    /// The defaults in memory, files kept (a new session).
    fn fresh_memory_only() {
        let d = dir();
        let keep: Vec<(PathBuf, Vec<u8>)> = [cac_core::menu_settings::FILE, OLD_FILE].iter().filter_map(|n| std::fs::read(d.join(n)).ok().map(|b| (d.join(n), b))).collect();
        fresh();
        for (p, b) in keep {
            std::fs::write(p, b).unwrap();
        }
    }

    #[test]
    fn existing_settings_win_over_an_old_file() {
        let _lead0 = LEAD0_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let (settings, old) = fresh();
        std::fs::write(&old, "swap_places = on\nlucia_look = 7\n").unwrap();
        std::fs::write(&settings, "story_swap_places = off\nstory_lucia_look = 2\n").unwrap();
        reload();
        assert_eq!((swap_places(), look(0)), (false, 2));
        let text = std::fs::read_to_string(&settings).unwrap();
        assert!(text.contains("story_lucia_look = 2"));
    }

    #[test]
    fn no_files_give_the_defaults_and_choices_persist() {
        let _lead0 = LEAD0_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let (settings, _) = fresh();
        reload();
        assert_eq!((restore(), character(0).key, wardrobe_saved(0), wardrobe_saved(1), swap_places()), (false, 0, Wardrobe::Auto, Wardrobe::On, true));
        assert!(std::fs::read_to_string(&settings).unwrap().contains("story_wardrobe = on\n"));
        let jason = roster_id(1, 0);
        set_by_id(1, jason).unwrap();
        set_wardrobe(0, Wardrobe::Off);
        set_swap_places(false);
        set_moves(0, 1);
        // a hand edit elsewhere in the file and the page's own write keep these lines
        let text = std::fs::read_to_string(&settings).unwrap();
        std::fs::write(&settings, cac_core::menu_settings::merge(&text, &cac_core::menu_settings::Values::default().to_text())).unwrap();
        fresh_memory_only();
        reload();
        assert_eq!((character(1).id, wardrobe_saved(0), swap_places(), moves(0)), (jason, Wardrobe::Off, false, 1));
    }

    #[cfg(unix)]
    fn mode(p: &std::path::Path, m: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
    }

    /// Read access is real only for a user without the power to ignore it.
    #[cfg(unix)]
    fn modes_apply(p: &std::path::Path) -> bool {
        mode(p, 0o000);
        let blocked = std::fs::read(p).is_err();
        mode(p, 0o644);
        blocked
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_read_is_never_written_over() {
        let _lead0 = LEAD0_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let (settings, _) = fresh();
        let text = "mask_vignette = on\nstory_swap_places = off\n";
        std::fs::write(&settings, text).unwrap();
        if !modes_apply(&settings) {
            return;
        }
        mode(&settings, 0o000);
        assert_eq!(reload(), None, "nothing read");
        set_swap_places(true);
        mode(&settings, 0o644);
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), text, "the Settings page's line and ours are still there");
    }

    #[cfg(unix)]
    #[test]
    fn the_old_file_is_read_once_even_when_the_settings_cannot_be_written() {
        let _lead0 = LEAD0_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let (settings, old) = fresh();
        std::fs::write(&old, "swap_places = on\n").unwrap();
        let d = dir();
        if !modes_apply(&old) {
            return;
        }
        mode(&d, 0o555);
        reload();
        assert!(swap_places(), "the old file's choice is used");
        set_swap_places(false);
        reload();
        reload();
        mode(&d, 0o755);
        assert!(!settings.exists());
        assert!(!swap_places(), "this session's choice is not read over by the old file again");
    }

    #[test]
    fn an_earlier_head_comment_is_replaced_not_kept() {
        let _lead0 = LEAD0_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let (settings, _) = fresh();
        std::fs::write(&settings, "\u{feff}story_swap_places = on\n# Protagonist Swap (built in): older words\nmask_vignette = on\n").unwrap();
        reload();
        assert!(swap_places(), "a byte-order mark does not hide our lines");
        set_moves(1, 2);
        let t = std::fs::read_to_string(&settings).unwrap();
        assert_eq!(t.matches(HEAD_START).count(), 1, "{t}");
        assert_eq!(t.matches("story_swap_places =").count(), 1, "{t}");
        assert!(!t.contains("older words") && !t.contains('\u{feff}'), "{t}");
        assert!(t.contains("mask_vignette = on\n"));
    }

    #[test]
    fn picking_a_story_character_re_enables_story_mod() {
        let _lead0 = LEAD0_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let _ = fresh();
        set_restore(true);
        assert!(restore());
        set_by_id(1, "cal").unwrap();
        assert!(!restore(), "picking Cal while story_mod = off enables Protagonist Swap");
        assert_eq!(character(1).id, "cal");
    }

}
