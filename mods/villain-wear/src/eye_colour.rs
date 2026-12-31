//! The player character's own eye colour ("Any colour"), drawn into an eye texture by PengVIn's texture override
//! (`pengvin_gpu::d3d12x::texture_override`). The eye shader has no colour constant that reaches the iris
//! (findings/EY-eye-rgb.md s1.2), so the BC7 eye texture is recoloured: iris only, by its alpha mask.
//!
//! `eye_tint_scope = lead|global` in villain-wear-render.txt (default lead):
//! - `lead` (player only, any character model): `add_items` dresses the character in a child of their eye item whose
//!   element names the private texture 1_3:4821 (no NPC head uses it), and only that texture is recoloured, so NPC
//!   eyes never change. Needs `add_items = on`.
//! - `global` (old mode, Lucia and Jason only): drawn into the leads' own textures 0_3:1766 / 1_3:884, which about 700
//!   NPC heads share: those NPCs' eyes change too.
//!
//! The colours are kept per character model in [`EYE_FILE`] beside the DLL (`eye <model key hex> rrggbb`; the old
//! `eye lucia|jason rrggbb` lines still read). Off only with `texture_override = off`.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::{Acquire, Relaxed}};

use crate::target_logic::{JASON_MODEL, LUCIA_MODEL};

/// Host ABI discriminant for `gpu_ext.tex_set_eye_scope`: `0 = Lead`, `1 = Global`.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EyeScope {
    #[default]
    Lead = 0,
    Global = 1,
}

/// Host ABI discriminant for `gpu_ext.tex_set_eye_colour`: `0 = Lucia`, `1 = Jason`.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lead {
    Lucia = 0,
    Jason = 1,
}

fn tex_enabled() -> bool {
    crate::platform::tex::draws_eyes()
}

/// A backend can recolour eyes: the texture path, else the platform's native one (Windows: `iris_native`).
fn backend_enabled() -> bool {
    tex_enabled() || crate::platform::iris::available()
}

pub const EYE_FILE: &str = "villain-wear-eye-colours.txt";

/// `eye_tint_scope` from the render config: `global` or (anything else, the default) `lead`.
pub fn parse_scope(cfg_text: &str) -> EyeScope {
    match crate::probe_logic::config_value(cfg_text, "eye_tint_scope") {
        Some(v) if v.eq_ignore_ascii_case("global") => EyeScope::Global,
        _ => EyeScope::Lead,
    }
}

/// The per-model colours of [`EYE_FILE`] (model key, colour); malformed lines are skipped, a later line wins.
pub fn parse_book(text: &str) -> Vec<(u64, [u8; 3])> {
    let mut out: Vec<(u64, [u8; 3])> = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split('#').next().unwrap_or("").split_whitespace().collect();
        let [key, who, hex] = f[..] else { continue };
        let model = match who.to_ascii_lowercase().as_str() {
            "lucia" => Some(LUCIA_MODEL),
            "jason" => Some(JASON_MODEL),
            w => u64::from_str_radix(w.trim_start_matches("0x"), 16).ok().filter(|m| *m != 0),
        };
        let rgb = u32::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 6);
        if let (true, Some(m), Some(v)) = (key == "eye", model, rgb) {
            out.retain(|e| e.0 != m);
            out.push((m, [(v >> 16) as u8, (v >> 8) as u8, v as u8]));
        }
    }
    out
}

pub fn format_book(book: &[(u64, [u8; 3])]) -> String {
    let mut out = String::from("# Villain Wear eye colours per character model (texture override; scope: eye_tint_scope)\n# format: eye <model key hex> <rrggbb>\n");
    for (m, [r, g, b]) in book {
        out.push_str(&format!("eye {m:016x} {r:02x}{g:02x}{b:02x}\n"));
    }
    out
}

fn colour_of(book: &[(u64, [u8; 3])], model: u64) -> Option<[u8; 3]> {
    book.iter().find(|e| e.0 == model).map(|e| e.1)
}

fn lead_of(model: u64) -> Option<Lead> {
    match model {
        LUCIA_MODEL => Some(Lead::Lucia),
        JASON_MODEL => Some(Lead::Jason),
        _ => None,
    }
}

/// Sets the scope from the config; the global scope hands the leads' saved colours to PengVIn. Call after
/// `mask_texture::configure` (the kill switch) and before the title streams textures.
pub fn configure(cfg_text: &str) {
    let scope = parse_scope(cfg_text);
    SCOPE_GLOBAL.store(scope == EyeScope::Global, Relaxed);
    crate::platform::tex::set_eye_scope(scope as u8);
    let book = read_book();
    if scope == EyeScope::Global {
        for lead in [Lead::Lucia, Lead::Jason] {
            let m = if lead == Lead::Lucia { LUCIA_MODEL } else { JASON_MODEL };
            crate::platform::tex::set_eye_colour(lead as u8, colour_of(&book, m));
        }
    } else if !book.is_empty() {
        // Preload player's saved Lead-scope eye colour if player model is already known; otherwise
        // `menu_tick` / first player-model load applies it.
        let pm = crate::coll_dress::PLAYER_MODEL.load(Relaxed);
        if pm != 0 {
            LAST_LIVE_MODEL.store(pm, Relaxed);
            if let Some(rgb) = colour_of(&book, pm) {
                apply(pm, Some(rgb));
            }
        }
    }
    if backend_enabled() {
        crate::log(&format!("eye_colour: scope {scope:?}, {} saved colours (native={})", book.len(), !tex_enabled()));
    }
}

static SCOPE_GLOBAL: AtomicBool = AtomicBool::new(false);

static LAST_MODEL: AtomicU64 = AtomicU64::new(0);
/// Last live player model synced outside the menu (Lead scope updates on character/model swaps without opening menu).
static LAST_LIVE_MODEL: AtomicU64 = AtomicU64::new(0);
/// Last non-zero model edited in the menu (kept across `TARGET_MODEL -> 0` on close so `menu_closed()` can revert).
static LAST_EDITED_MODEL: AtomicU64 = AtomicU64::new(0);
/// `COPY_PED` pointer we last confirmed `EYE_ON` was bumped for (re-bumps once the copy finishes spawning).
static EYE_BUMPED_FOR_COPY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// `COPY_PED` pointer we last re-bumped on first Eyes-tab hover (ensures `1_3:4821` equips even if `EYE_ON` was already true).
static EYE_HOVER_BUMPED_COPY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static APPLIED: AtomicU64 = AtomicU64::new(0);
/// The colour last put on the character in the menu (0 = None, 0x01RRGGBB = Some), lock-free for 120 Hz `menu_tick`.
static SHOWN_PACKED: AtomicU32 = AtomicU32::new(0);
/// In-memory cache of `EYE_FILE` so `menu_tick`, `sync_live_player`, and `menu_closed` avoid repeated disk reads.
static BOOK_CACHE: std::sync::Mutex<Option<Vec<(u64, [u8; 3])>>> = std::sync::Mutex::new(None);

#[inline]
fn pack_rgb(rgb: Option<[u8; 3]>) -> u32 {
    match rgb {
        Some([r, g, b]) => 0x0100_0000 | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32),
        None => 0,
    }
}

#[inline]
fn unpack_rgb(v: u32) -> Option<[u8; 3]> {
    ((v >> 24) != 0).then(|| [(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

/// Each overlay frame while the menu is open: tells the menu's Eyes tab whether eye colour works and whose eyes its
/// character has, and shows the tab's changes live (at most every 100 ms while a slider drags; the last change
/// always lands). Saved only by Wear (`wear_save`, owner 12-13); Just exit puts the saved colour back
/// (`menu_closed`).
pub fn menu_tick() {
    use cac_body_pure::eyes as ey;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static LAST_AT: Mutex<Option<Instant>> = Mutex::new(None);
    let model = crate::preview_copy::TARGET_MODEL.load(Acquire);
    let global = SCOPE_GLOBAL.load(Relaxed);
    let character = match (model, lead_of(model)) {
        (0, _) => None,
        (_, Some(Lead::Lucia)) => Some("Lucia"),
        (_, Some(Lead::Jason)) => Some("Jason"),
        // the old global mode recolours only the leads' textures
        (_, None) if global && tex_enabled() => None,
        _ => Some("This character"),
    };
    let mut g = ey::lock();
    g.enabled = backend_enabled();
    if model == 0 {
        g.character = None;
        g.hover = None;
        LAST_MODEL.store(0, Relaxed);
        EYE_BUMPED_FOR_COPY.store(0, Relaxed);
        EYE_HOVER_BUMPED_COPY.store(0, Relaxed);
        return;
    }
    LAST_EDITED_MODEL.store(model, Relaxed);
    let prev_model = LAST_MODEL.swap(model, Relaxed);
    if model != prev_model || (prev_model == 0 && g.character != character) {
        // another character: show its saved colour and put it on the private texture
        g.character = character;
        g.rgb = character.and_then(|_| colour_of(&read_book(), model));
        g.loaded_rev = g.rev;
        g.hover = None;
        APPLIED.store(g.rev, Relaxed);
        let rgb = g.rgb;
        SHOWN_PACKED.store(pack_rgb(rgb), Relaxed);
        drop(g);
        apply(model, rgb);
        return;
    }
    // If `EYE_ON` was turned on before `COPY_PED` finished spawning, re-bump once the copy exists so
    // `1_3:4821` streams onto the copy immediately on first menu open.
    let copy = crate::preview_copy::COPY_PED.load(Acquire);
    if !global && copy != 0 && crate::add_items::EYE_ON.load(Relaxed) && EYE_BUMPED_FOR_COPY.swap(copy, Relaxed) != copy {
        crate::probe_logic::bump_takeover_pick();
    }
    let shown = ey::shown(&g);
    let hovering = g.hover.is_some();
    if g.rev == APPLIED.load(Relaxed) && pack_rgb(shown) == SHOWN_PACKED.load(Relaxed) {
        return;
    }
    let mut at = LAST_AT.lock().unwrap_or_else(|e| e.into_inner());
    if at.is_some_and(|t| t.elapsed() < Duration::from_millis(100)) {
        return;
    }
    *at = Some(Instant::now());
    APPLIED.store(g.rev, Relaxed);
    SHOWN_PACKED.store(pack_rgb(shown), Relaxed);
    if g.character.is_none() {
        return;
    }
    drop(g);
    apply(model, shown);
    // Guarantee `1_3:4821` is equipped on `COPY_PED` on first hover even if `EYE_ON` was already true from a saved colour.
    if !global && hovering && copy != 0 && EYE_HOVER_BUMPED_COPY.swap(copy, Relaxed) != copy {
        crate::probe_logic::bump_takeover_pick();
    }
}

/// True when `eye_tint_scope = global` (edits the shared lead eye texture directly without swapping eye items).
pub fn is_global_scope() -> bool {
    SCOPE_GLOBAL.load(Relaxed)
}

/// Wear confirmed: the menu character's eye colour is saved (and put on, if a slider change was still waiting).
/// Returns `true` when an unsaved eye colour edit was committed (used by `player_wear` to re-dress under Lead scope).
pub fn wear_save() -> bool {
    use cac_body_pure::eyes as ey;
    let mut g = ey::lock();
    let model = LAST_EDITED_MODEL.load(Relaxed);
    if g.rev == g.loaded_rev || g.character.is_none() || model == 0 {
        return false;
    }
    g.loaded_rev = g.rev;
    APPLIED.store(g.rev, Relaxed);
    let rgb = g.rgb;
    drop(g);
    set_model_eye(model, rgb);
    true
}

/// Keeps Lead-scope eye RGB in sync when the live player model changes outside the menu (game character switch,
/// `model_swap`, or save-load). Safe to call repeatedly from `probe_live` / `vise_link` / script thread
/// (fast-path single atomic load when unchanged). No-op in Global scope or while the menu is open (`menu_tick` owns preview edits).
pub fn sync_live_player(model: u64) {
    if model == 0 || !backend_enabled() || SCOPE_GLOBAL.load(Relaxed) || crate::preview_copy::WANT.load(Relaxed) {
        return;
    }
    if LAST_LIVE_MODEL.load(Relaxed) == model {
        return;
    }
    if LAST_LIVE_MODEL.swap(model, Relaxed) == model {
        return;
    }
    let rgb = colour_of(&read_book(), model);
    apply(model, rgb);
}

/// Explicit notification after a model swap or SwitchBack finishes: forces Lead-scope eye RGB refresh.
pub fn on_player_model_changed(model: u64) {
    LAST_LIVE_MODEL.store(0, Relaxed);
    sync_live_player(model);
}

/// The stand-in ped is gone (released, destroyed, save load): its address may be reused, so bump again next time.
pub(crate) fn forget_copy() {
    EYE_BUMPED_FOR_COPY.store(0, Relaxed);
    EYE_HOVER_BUMPED_COPY.store(0, Relaxed);
}

/// The menu closed: an eye colour not taken by Wear (Just exit) goes back to the saved one.
pub fn menu_closed() {
    use cac_body_pure::eyes as ey;
    let mut g = ey::lock();
    let model = LAST_EDITED_MODEL.load(Relaxed);
    LAST_MODEL.store(0, Relaxed);
    EYE_BUMPED_FOR_COPY.store(0, Relaxed);
    EYE_HOVER_BUMPED_COPY.store(0, Relaxed);
    let hovered = g.hover.take().is_some();
    if model == 0 {
        return;
    }
    if g.rev == g.loaded_rev {
        // nothing unsaved; a swatch still hovered at close comes off again
        let rgb = g.rgb;
        let was = unpack_rgb(SHOWN_PACKED.swap(pack_rgb(rgb), Relaxed));
        drop(g);
        if hovered && was != rgb {
            apply(model, rgb);
        }
        // If the menu was editing another target (Partner / NPC), put the live player's own saved colour back immediately
        // (cannot rely solely on `sync_live_player` here because `preview_copy::WANT` may still be true during close).
        let pm = crate::coll_dress::PLAYER_MODEL.load(Relaxed);
        if !SCOPE_GLOBAL.load(Relaxed) && pm != 0 && pm != model {
            LAST_LIVE_MODEL.store(0, Relaxed);
            apply(pm, colour_of(&read_book(), pm));
        } else {
            LAST_LIVE_MODEL.store(pm, Relaxed);
        }
        return;
    }
    let book = read_book();
    g.rgb = colour_of(&book, model);
    g.rev += 1;
    g.loaded_rev = g.rev;
    APPLIED.store(g.rev, Relaxed);
    let rgb = g.rgb;
    SHOWN_PACKED.store(pack_rgb(rgb), Relaxed);
    drop(g);
    apply(model, rgb);
    let pm = crate::coll_dress::PLAYER_MODEL.load(Relaxed);
    if !SCOPE_GLOBAL.load(Relaxed) && pm != 0 && pm != model {
        LAST_LIVE_MODEL.store(0, Relaxed);
        apply(pm, colour_of(&book, pm));
    } else {
        LAST_LIVE_MODEL.store(pm, Relaxed);
    }
    crate::log(&format!("eye_colour: unsaved change dropped model={model:#x}"));
}

fn read_book() -> Vec<(u64, [u8; 3])> {
    if let Ok(mut cache) = BOOK_CACHE.lock() {
        if let Some(ref b) = *cache {
            return b.clone();
        }
        let loaded = match crate::read_beside(EYE_FILE, 1 << 16) {
            Some(Ok(text)) => parse_book(&text),
            Some(Err(why)) => {
                crate::log(&format!("eye_colour: {EYE_FILE} not read ({why})"));
                Vec::new()
            }
            None => Vec::new(),
        };
        *cache = Some(loaded.clone());
        return loaded;
    }
    Vec::new()
}

/// Puts `model`'s colour on: the player scope recolours the private texture and dresses (or undresses) the eye
/// child through a re-dress when it turns on or off; the global scope recolours the lead's own texture.
fn apply(model: u64, rgb: Option<[u8; 3]>) -> bool {
    apply_with(model, rgb, false)
}

/// [`apply`]; `committed` is a colour Wear saved (not a hover or a drag), which the native iris path also puts on the
/// player while the menu's preview copy is still up (it wanted the copy only, so the player's eyes never changed).
fn apply_with(model: u64, rgb: Option<[u8; 3]>, committed: bool) -> bool {
    if !tex_enabled() && crate::platform::iris::available() {
        let is_preview = crate::preview_copy::WANT.load(Relaxed);
        let player_model = crate::coll_dress::PLAYER_MODEL.load(Relaxed);
        let (copy, player) = cac_body_pure::eyes::iris_targets(model, player_model, is_preview, committed);
        if copy {
            crate::platform::iris::set_want(model, rgb, true);
        }
        if player {
            crate::platform::iris::set_want(model, rgb, false);
        }
        return true;
    }
    if SCOPE_GLOBAL.load(Relaxed) {
        return lead_of(model).is_some_and(|l| crate::platform::tex::set_eye_colour(l as u8, rgb));
    }
    let changed = crate::platform::tex::set_player_eye(rgb);
    let want_on = tex_enabled() && rgb.is_some();
    if crate::add_items::EYE_ON.swap(want_on, Relaxed) != want_on {
        let copy = crate::preview_copy::COPY_PED.load(Acquire);
        EYE_BUMPED_FOR_COPY.store(if want_on { copy } else { 0 }, Relaxed);
        crate::probe_logic::bump_takeover_pick();
    }
    changed
}

/// Sets (or clears) a character model's eye colour, saves the book and puts it on: for the menu's Eyes tab.
pub fn set_model_eye(model: u64, rgb: Option<[u8; 3]>) -> bool {
    let book = read_book();
    // untouched means no write: an unchanged colour (or a clear of a model that has none) leaves the file alone
    if let Some(next) = book_with(&book, model, rgb) {
        if let Ok(mut cache) = BOOK_CACHE.lock() {
            *cache = Some(next.clone());
        }
        if !crate::write_beside_atomic(EYE_FILE, &format_book(&next)) {
            crate::log(&format!("eye_colour: {EYE_FILE} not written"));
        }
    }
    apply_with(model, rgb, true)
}

/// The book with `model`'s colour set (`None`: cleared); None when that changes nothing. Pure.
fn book_with(book: &[(u64, [u8; 3])], model: u64, rgb: Option<[u8; 3]>) -> Option<Vec<(u64, [u8; 3])>> {
    if colour_of(book, model) == rgb {
        return None;
    }
    let mut next: Vec<(u64, [u8; 3])> = book.iter().filter(|e| e.0 != model).copied().collect();
    if let Some(c) = rgb {
        next.push((model, c));
    }
    Some(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scope_is_lead_unless_global_is_asked() {
        let cases = [
            ("", EyeScope::Lead),
            ("eye_tint_scope = global", EyeScope::Global),
            ("eye_tint_scope = GLOBAL # NPCs too", EyeScope::Global),
            ("eye_tint_scope = lead", EyeScope::Lead),
            ("eye_tint_scope = global\neye_tint_scope = lead", EyeScope::Lead),
            ("eye_tint_scope = everyone", EyeScope::Lead),
        ];
        for (text, want) in cases {
            assert_eq!(parse_scope(text), want, "{text:?}");
        }
    }

    #[test]
    fn an_unchanged_colour_writes_nothing() {
        let book = vec![(5u64, [1u8, 2, 3])];
        assert_eq!(book_with(&book, 5, Some([1, 2, 3])), None);
        assert_eq!(book_with(&book, 6, None), None, "clearing a model with no colour is not a write");
        assert_eq!(book_with(&book, 5, None), Some(vec![]));
        assert_eq!(book_with(&book, 6, Some([9, 9, 9])), Some(vec![(5, [1, 2, 3]), (6, [9, 9, 9])]));
    }

    #[test]
    fn the_book_reads_back_what_it_writes_and_skips_bad_lines() {
        let book = vec![(0x1234_5678_9abc_def0, [0x30, 0xc0, 0x60]), (LUCIA_MODEL, [1, 2, 3])];
        assert_eq!(parse_book(&format_book(&book)), book);
        let text = "eye lucia 30c060\neye jason A0B0C0 # a note\neye nobody 112233\neye lucia 12345\nhair jason 000000\neye lucia 010203\neye 0 112233\n";
        assert_eq!(parse_book(text), [(JASON_MODEL, [0xa0, 0xb0, 0xc0]), (LUCIA_MODEL, [1, 2, 3])]);
    }
}
