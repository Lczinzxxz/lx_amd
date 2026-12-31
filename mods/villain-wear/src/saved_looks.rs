//! Per-lead Saved Looks and Quick-Outfit persistence beside the DLL, plus live extras capture/restore
//! (body size/sliders, face sculpt sliders, eye RGB, hair colour, zone colourways, material overrides).

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use cac_core::colourway::{ColourwayBook, Lead as CwLead};
use cac_core::fur_palette::PaletteTable;
use cac_core::mat_override::MatOverrideBook;
use cac_core::store::{SlotBook, StoreError};
use cac_core::{Appearance, Gender, Outfit, Piece, DEFAULT_PACK};

use crate::player_wear::Whole;

pub const LOOKS_LUCIA: &str = "villain-wear-looks-lucia.txt";
pub const LOOKS_JASON: &str = "villain-wear-looks-jason.txt";
pub const QUICK_LUCIA: &str = "villain-wear-saved-outfit-lucia.txt";
pub const QUICK_JASON: &str = "villain-wear-saved-outfit-jason.txt";
pub const RESTORE_LUCIA: &str = "villain-wear-restore-lucia.txt";
pub const RESTORE_JASON: &str = "villain-wear-restore-jason.txt";
const LEGACY_FILE: &str = "cac-outfits.txt";
const QUICK_SLOT_NAME: &str = "Saved outfit";
const MAX_SLOTS_BYTES: u64 = 2 * 1024 * 1024;

/// Cached piece counts for the quick-outfit card (0 = Lucia, 1 = Jason), avoiding per-frame disk I/O in `DllControls::read`.
static QUICK_LOADED: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];
static QUICK_COUNT: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

/// Mirror of the live colourway and material override books so headless callers (`controls.rs`) can capture/restore them.
static LIVE_COLOURWAYS: OnceLock<Mutex<ColourwayBook>> = OnceLock::new();
static LIVE_MAT_OVERRIDES: OnceLock<Mutex<MatOverrideBook>> = OnceLock::new();
static FUR_PALETTES: OnceLock<PaletteTable> = OnceLock::new();
/// Pending UI refresh after a headless `apply_live_extras_headless` (e.g. `Put on now` in `controls.rs`).
static UI_REFRESH_BOOKS: OnceLock<Mutex<Option<(ColourwayBook, MatOverrideBook)>>> = OnceLock::new();

fn live_cw() -> &'static Mutex<ColourwayBook> {
    LIVE_COLOURWAYS.get_or_init(|| Mutex::new(ColourwayBook::new()))
}

fn live_mat() -> &'static Mutex<MatOverrideBook> {
    LIVE_MAT_OVERRIDES.get_or_init(|| Mutex::new(MatOverrideBook::default()))
}

fn ui_refresh() -> &'static Mutex<Option<(ColourwayBook, MatOverrideBook)>> {
    UI_REFRESH_BOOKS.get_or_init(|| Mutex::new(None))
}

pub fn set_fur_palettes(palettes: PaletteTable) {
    let _ = FUR_PALETTES.set(palettes);
}

pub fn set_live_books(cw: ColourwayBook, mat: MatOverrideBook) {
    *live_cw().lock().unwrap_or_else(|e| e.into_inner()) = cw;
    *live_mat().lock().unwrap_or_else(|e| e.into_inner()) = mat;
}

pub fn set_live_colourways(cw: &ColourwayBook) {
    *live_cw().lock().unwrap_or_else(|e| e.into_inner()) = cw.clone();
}

pub fn set_live_mat_overrides(mat: &MatOverrideBook) {
    *live_mat().lock().unwrap_or_else(|e| e.into_inner()) = mat.clone();
}

pub fn current_colourways() -> ColourwayBook {
    live_cw().lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn current_mat_overrides() -> MatOverrideBook {
    live_mat().lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Drained by `overlay.rs` so `App` reflects colourway/mat changes made via `controls::put_on_now`.
pub fn take_ui_books() -> Option<(ColourwayBook, MatOverrideBook)> {
    ui_refresh().try_lock().ok()?.take()
}

/// Syncs Wolf mask (`5e569f2f`) zone 0 colourway RGB into `mat_override` for strand dyeing.
pub fn sync_wolf_fur(book: &ColourwayBook, lead: Option<CwLead>, palettes: Option<&PaletteTable>) {
    let owned;
    let table = match palettes.or_else(|| FUR_PALETTES.get()) {
        Some(t) => t,
        None => {
            owned = crate::characters::fur_palettes();
            &owned
        }
    };
    let rgb = lead
        .and_then(|l| book.get(l, 0x5e56_9f2f))
        .and_then(|cw| table.by_hash(cw.palette).and_then(|p| p.rows.iter().find(|s| s.row == cw.rows[0])))
        .map(|s| s.mid);
    crate::mat_override::set_wolf_fur_rgb(rgb);
}

fn lead_index(lead: Gender) -> usize {
    match lead {
        Gender::Male => 1,
        Gender::Female | Gender::Any => 0,
    }
}

/// Lead index into `cac_body_pure::haircol::HairShared::leads` (`JASON = 0`, `LUCIA = 1`).
fn haircol_lead_index(lead: Gender) -> usize {
    match lead {
        Gender::Male => cac_body_pure::haircol::JASON,
        Gender::Female | Gender::Any => cac_body_pure::haircol::LUCIA,
    }
}

pub fn looks_file(lead: Gender) -> &'static str {
    match lead {
        Gender::Male => LOOKS_JASON,
        Gender::Female | Gender::Any => LOOKS_LUCIA,
    }
}

pub fn quick_file(lead: Gender) -> &'static str {
    match lead {
        Gender::Male => QUICK_JASON,
        Gender::Female | Gender::Any => QUICK_LUCIA,
    }
}

fn read_small_path(path: &Path, max: u64) -> Result<String, String> {
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > max {
        return Err(format!("{len} bytes exceeds {max} byte limit"));
    }
    std::fs::read_to_string(path).map_err(|e| e.to_string())
}

fn write_atomic_path(path: &Path, text: &str) -> Result<(), String> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "invalid file path".to_string())?;
    let tmp = path.with_file_name(format!("{name}.new"));
    std::fs::write(&tmp, text).map_err(|e| format!("write {name}.new: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("rename {name}: {e}"))?;
    Ok(())
}

/// Copies a corrupt file to `<name>.bad` (then `.bad.1` .. `.bad.9`): never overwrites a backup, and a file already
/// backed up byte for byte is not copied again. True when a backup of these bytes exists afterwards. (Only the first
/// corruption was kept before: a second one was overwritten by the next save with no copy.)
fn backup_bad_once(path: &Path) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    for k in 0..10 {
        let bad = path.with_file_name(if k == 0 { format!("{name}.bad") } else { format!("{name}.bad.{k}") });
        match std::fs::read(&bad) {
            Ok(b) if b == bytes => return true,
            Ok(_) => continue,
            Err(_) => return std::fs::write(&bad, &bytes).is_ok(),
        }
    }
    false
}

fn load_book_in(dir: &Path, name: &str) -> SlotBook {
    let path = dir.join(name);
    if !path.exists() {
        return SlotBook::new();
    }
    let backup_note = |path: &Path| {
        if backup_bad_once(path) { format!("backed up to {name}.bad") } else { "backup already exists or failed".into() }
    };
    match read_small_path(&path, MAX_SLOTS_BYTES) {
        Ok(text) => match SlotBook::parse_salvage(&text) {
            Ok((book, dropped)) => {
                if !dropped.is_empty() {
                    // the whole slots still load; the file as it was is kept before the next save drops the rest
                    crate::log(&format!(
                        "saved_looks: {name}: kept {} look(s), dropped {} broken part(s) {:?}; {}",
                        book.len(),
                        dropped.len(),
                        dropped.iter().take(8).collect::<Vec<_>>(),
                        backup_note(&path)
                    ));
                }
                book
            }
            Err(e) => {
                crate::log(&format!("saved_looks: {name} failed to parse ({e:?}); {}", backup_note(&path)));
                SlotBook::new()
            }
        },
        Err(e) => {
            crate::log(&format!("saved_looks: {name} unreadable ({e}); {}", backup_note(&path)));
            SlotBook::new()
        }
    }
}

/// Writes `book` as `name`. A book a newer build wrote is never replaced (this build cannot read it, so it showed
/// none of its looks): the save is refused. Any other existing file that does not read whole is backed up first.
fn save_book_in(dir: &Path, name: &str, book: &SlotBook) -> Result<(), String> {
    let path = dir.join(name);
    if path.exists() {
        let existing = read_small_path(&path, MAX_SLOTS_BYTES).map(|t| SlotBook::parse_salvage(&t));
        if let Ok(Err(StoreError::UnsupportedVersion(v))) = existing {
            return Err(format!("{name} was written by a newer Villain Wear (book version {v}); left as it is"));
        }
        if !matches!(existing, Ok(Ok((_, ref dropped))) if dropped.is_empty()) {
            let backed = backup_bad_once(&path);
            crate::log(&format!(
                "saved_looks: existing {name} did not read whole before save; {}",
                if backed { format!("backed up to {name}.bad") } else { "backup already exists or failed".into() }
            ));
        }
    }
    write_atomic_path(&path, &book.serialize())
}

fn book_from_entries(looks: &[(String, Appearance)]) -> SlotBook {
    let mut book = SlotBook::new();
    // stored whole, the model's head and body included: what goes on is decided when a look is applied
    // (`split_look_pieces`), so a look saved on a person keeps their variation (STASxSK 12-19; every save used to strip
    // the head and body pieces of all stored looks)
    for (name, look) in looks {
        if !book.set(name, look.clone()) {
            crate::log(&format!(
                "saved_looks: skipped slot '{name}' (pieces={} face={} hair={} cw={} mat={})",
                look.outfit.len(),
                look.face_sliders.len(),
                look.hair_col.len(),
                look.colourways.len(),
                look.mat_overrides.len()
            ));
        }
    }
    book
}

fn load_all_in(dir: &Path) -> (Vec<(String, Appearance)>, Vec<(String, Appearance)>) {
    let lucia_path = dir.join(LOOKS_LUCIA);
    let lucia = if !lucia_path.exists() {
        let legacy_path = dir.join(LEGACY_FILE);
        if legacy_path.exists() {
            match read_small_path(&legacy_path, MAX_SLOTS_BYTES)
                .ok()
                .and_then(|t| SlotBook::parse_salvage(&t).ok().map(|(b, _)| b))
                .filter(|b| !b.is_empty())
            {
                Some(book) => {
                    let count = book.len();
                    if let Err(e) = save_book_in(dir, LOOKS_LUCIA, &book) {
                        crate::log(&format!("saved_looks: migration write failed ({e})"));
                    } else {
                        crate::log(&format!("saved_looks: migrated {count} look(s) from {LEGACY_FILE} into {LOOKS_LUCIA}"));
                    }
                    book.entries().to_vec()
                }
                None => Vec::new(),
            }
        } else {
            Vec::new()
        }
    } else {
        load_book_in(dir, LOOKS_LUCIA).entries().to_vec()
    };
    let jason = load_book_in(dir, LOOKS_JASON).entries().to_vec();
    (lucia, jason)
}

fn save_lead_in(dir: &Path, lead: Gender, looks: &[(String, Appearance)]) -> Result<(), String> {
    let book = book_from_entries(looks);
    save_book_in(dir, looks_file(lead), &book)
}

fn save_quick_in(dir: &Path, lead: Gender, look: &Appearance) -> Result<usize, String> {
    let count = look.outfit.len();
    if count == 0 {
        return Err("nothing worn to save".into());
    }
    let mut book = SlotBook::new();
    if !book.set(QUICK_SLOT_NAME, look.clone()) {
        return Err("outfit exceeds saved-look limits".into());
    }
    save_book_in(dir, quick_file(lead), &book)?;
    Ok(count)
}

fn load_quick_in(dir: &Path, lead: Gender) -> Option<Appearance> {
    let book = load_book_in(dir, quick_file(lead));
    book.get(QUICK_SLOT_NAME)
        .cloned()
        .or_else(|| book.entries().first().map(|(_, a)| a.clone()))
}

fn clear_quick_in(dir: &Path, lead: Gender) {
    let path = dir.join(quick_file(lead));
    let _ = std::fs::remove_file(path);
}

fn data_dir() -> Option<std::path::PathBuf> {
    crate::beside(LOOKS_LUCIA)?.parent().map(Path::to_path_buf)
}

/// Loads `(lucia_looks, jason_looks)` beside the DLL, migrating legacy `cac-outfits.txt` once if needed.
pub fn load_all() -> (Vec<(String, Appearance)>, Vec<(String, Appearance)>) {
    let Some(dir) = data_dir() else {
        return (Vec::new(), Vec::new());
    };
    let (lucia, jason) = load_all_in(&dir);
    crate::log(&format!(
        "saved_looks: loaded {} Lucia look(s), {} Jason look(s)",
        lucia.len(),
        jason.len()
    ));
    (lucia, jason)
}

/// Atomically persists `looks` for `lead` beside the DLL (backing up any corrupt existing file to `.bad` once).
/// False: the file was not written.
pub fn save_lead(lead: Gender, looks: &[(String, Appearance)]) -> bool {
    let Some(dir) = data_dir() else {
        crate::log("saved_looks: data_dir unavailable; save skipped");
        return false;
    };
    let done = save_lead_in(&dir, lead, looks);
    match &done {
        Ok(()) => crate::log(&format!("saved_looks: wrote {} look(s) to {}", looks.len(), looks_file(lead))),
        Err(e) => crate::log(&format!("saved_looks: {} not written ({e})", looks_file(lead))),
    }
    done.is_ok()
}

/// Piece count of `lead`'s quick-outfit slot (cached atomically after first disk check).
pub fn quick_outfit_count(lead: Gender) -> usize {
    let idx = lead_index(lead);
    if !QUICK_LOADED[idx].load(Relaxed) {
        let count = load_quick_outfit(lead).map_or(0, |a| a.outfit.len());
        QUICK_COUNT[idx].store(count, Relaxed);
        QUICK_LOADED[idx].store(true, Relaxed);
        return count;
    }
    QUICK_COUNT[idx].load(Relaxed)
}

/// Saves `look` into `lead`'s quick-outfit file (`villain-wear-saved-outfit-{lucia,jason}.txt`).
pub fn save_quick_outfit(lead: Gender, look: &Appearance) -> Result<usize, String> {
    let dir = data_dir().ok_or_else(|| "data directory not initialized".to_string())?;
    let count = save_quick_in(&dir, lead, look)?;
    let idx = lead_index(lead);
    QUICK_COUNT[idx].store(count, Relaxed);
    QUICK_LOADED[idx].store(true, Relaxed);
    Ok(count)
}

/// `lead`'s restore-point book (automatic ring + hold-saves), a file of its own beside the other VW saves.
pub fn load_restore_book(lead: Gender) -> SlotBook {
    let Some(dir) = data_dir() else { return SlotBook::new() };
    load_book_in(&dir, restore_file(lead))
}

pub fn save_restore_book(lead: Gender, book: &SlotBook) -> Result<(), String> {
    let dir = data_dir().ok_or_else(|| "data directory not initialized".to_string())?;
    save_book_in(&dir, restore_file(lead), book)
}

fn restore_file(lead: Gender) -> &'static str {
    match lead {
        Gender::Male => RESTORE_JASON,
        Gender::Female | Gender::Any => RESTORE_LUCIA,
    }
}

/// Puts `look` on the edited lead (as the studio's Put on now / restore point).
pub fn put_on_look(lead: Gender, look: Appearance, why: &'static str) -> Result<(), String> {
    let model = match lead {
        Gender::Male => cac_core::JASON_KEY,
        Gender::Female => cac_core::LUCIA_KEY,
        Gender::Any => crate::coll_dress::PLAYER_MODEL.load(Relaxed),
    };
    let own = own_for(model, &look);
    let (items, vars) = split_look_pieces(&look, &own);
    if items.is_empty() {
        return Err("restore point has no pieces".into());
    }
    queue_apply_when_ready(lead, Some(look), items, vars, own, true, why, false);
    Ok(())
}

/// Loads `lead`'s quick-outfit slot if present and valid.
pub fn load_quick_outfit(lead: Gender) -> Option<Appearance> {
    let dir = data_dir()?;
    load_quick_in(&dir, lead)
}

/// Clears `lead`'s quick-outfit file.
pub fn clear_quick_outfit(lead: Gender) {
    if let Some(dir) = data_dir() {
        clear_quick_in(&dir, lead);
    }
    let idx = lead_index(lead);
    QUICK_COUNT[idx].store(0, Relaxed);
    QUICK_LOADED[idx].store(true, Relaxed);
}

/// The Looks tab's Full reset, worn (owner 12-20: a chaos save's looks followed a player into their story save): the
/// character's own body, face, skin, eyes and hair colour, and no material colours on the save's own pieces (`pieces`).
/// What Villain Wear put back at each load stops: the startup outfit, the appearance swap, the pieces only the live dress
/// held. The files these live in are copied first into `villain-wear-before-reset/<seconds>/`.
pub fn wear_full_reset(lead: Gender, pieces: &[Piece], app: &mut cac_ui::app::App) {
    let copied = back_up_state_files();
    let mut stock = Appearance::new();
    stock.outfit = Outfit::from_pieces(pieces.iter().copied());
    // material colours of other items stay theirs (an empty book would clear every item's)
    let worn: Vec<u32> = pieces.iter().map(|p| p.item).collect();
    stock.mat_overrides = current_mat_overrides().entries().filter(|(i, _, _)| !cac_core::mat_override::colour_key_worn(&worn, *i)).collect();
    let _ = apply_live_extras_inner(lead, &stock, Some(app));
    cac_ui::body_panel::reset_body_and_skin();
    cac_body_pure::haircol::commit_wear(haircol_lead_index(lead));
    set_aside_quick_outfit(lead);
    crate::appearance::stand_down();
    crate::player_wear::forget_live_only();
    crate::dress_gate::clear();
    crate::log(&format!("saved_looks: full reset worn ({} pieces), {copied} state files copied first", pieces.len()));
}

/// The files Full reset changes, by name start (beside the DLL).
const RESET_STATE: &[&str] = &[
    "villain-wear-body-",
    "villain-wear-face-",
    "villain-wear-fit-",
    "villain-wear-skin-",
    "villain-wear-jiggle-",
    "villain-wear-haircol-",
    "villain-wear-eye-colours",
    "villain-wear-colourways",
    "villain-wear-mat-colours",
    "villain-wear-appearance",
    "villain-wear-saved-outfit-",
    "villain-wear-hairstyle",
    "villain-wear-worn",
];

/// Copies the state files Full reset changes into a new `villain-wear-before-reset/<unix seconds>/`; the count copied.
fn back_up_state_files() -> usize {
    let Some(dir) = data_dir() else { return 0 };
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    back_up_state_in(&dir, &dir.join("villain-wear-before-reset").join(secs.to_string()))
}

fn back_up_state_in(dir: &Path, to: &Path) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    let mut n = 0;
    for e in rd.flatten() {
        let name = e.file_name();
        let Some(name) = name.to_str() else { continue };
        if !e.path().is_file() || !RESET_STATE.iter().any(|p| name.starts_with(p)) {
            continue;
        }
        if n == 0 && std::fs::create_dir_all(to).is_err() {
            return 0;
        }
        if std::fs::copy(e.path(), to.join(name)).is_ok() {
            n += 1;
        }
    }
    n
}

/// Full reset, worn: `lead`'s startup outfit no longer goes on at each load. Its file is set aside (`.before-reset`, one
/// copy, the newest), never deleted; Set startup makes a new one.
pub fn set_aside_quick_outfit(lead: Gender) {
    if let Some(dir) = data_dir() {
        let path = dir.join(quick_file(lead));
        if path.exists() {
            let _ = std::fs::rename(&path, dir.join(format!("{}.before-reset", quick_file(lead))));
        }
    }
    let idx = lead_index(lead);
    QUICK_COUNT[idx].store(0, Relaxed);
    QUICK_LOADED[idx].store(true, Relaxed);
}

/// The body pieces `look` may put on the ped of `model`: that model's own, and for a lead the whole body the look was saved
/// with (its torso is in it): the lead wore it, as another character. Mandy's saved outfit used to put her head on Lucia's
/// body, because only the body pieces whose slot was known were left out (Hakuna 12-24).
pub fn own_for(model: u64, look: &Appearance) -> Vec<u32> {
    let mut own = crate::outfits_logic::own_pieces(model);
    if model == cac_core::LUCIA_KEY || model == cac_core::JASON_KEY {
        let items: Vec<u32> = look.outfit.pieces().iter().map(|p| p.item).collect();
        if crate::story_body_logic::torso_and_legs(&items).0.is_some() {
            own.extend(items);
        }
    }
    own
}

/// Splits an `Appearance`'s outfit pieces into `(items, vars)` while stripping mock `BASE_PIECES`, zeros, and model anatomy
/// pieces that are not among `own` (the dressed model's own pieces, `outfits_logic::own_pieces`).
pub fn split_look_pieces(look: &Appearance, own: &[u32]) -> (Vec<u32>, Vec<(u32, u32)>) {
    let mut items = Vec::with_capacity(look.outfit.len());
    let mut vars = Vec::new();
    for p in look.outfit.pieces() {
        if p.item == 0
            || (0xB0D1_0001..=0xB0D1_0003).contains(&p.item)
            || (crate::probe_logic::is_model_anatomy_piece(p.item) && !own.contains(&p.item))
        {
            continue;
        }
        if !items.contains(&p.item) {
            items.push(p.item);
        }
        if p.pack != 0 && p.pack != DEFAULT_PACK {
            if let Some(slot) = vars.iter_mut().find(|(i, _)| *i == p.item) {
                slot.1 = p.pack;
            } else {
                vars.push((p.item, p.pack));
            }
        }
    }
    (items, vars)
}

/// Captures a complete live `Appearance` from `pieces` plus all live sliders, eyes, hair colour, colourways and mat overrides.
/// Mirrors `cac_ui::app::App::capture_live_appearance` so both paths record identical fields.
pub fn capture_live_appearance(
    lead: Gender,
    pieces: &[Piece],
    colourways: &ColourwayBook,
    mat_overrides: &MatOverrideBook,
) -> Appearance {
    let mut look = Appearance::new();
    look.outfit = Outfit::from_pieces(pieces.iter().copied());
    {
        let b = cac_body_pure::shared::lock();
        if b.enabled {
            if let Some(sz) = b.ov.size {
                look.set_body_size(sz);
            }
            for &(id, val) in &b.ov.ctl {
                look.set_slider(id, val);
            }
        }
    }
    {
        let f = cac_body_pure::face::lock();
        if f.enabled {
            for (i, ctl) in cac_body_pure::face::FACE_CTLS.iter().enumerate() {
                let v = f.values.0[i];
                if v != 0.0 && v.is_finite() {
                    look.face_sliders.push((ctl.key.to_string(), v));
                }
            }
        }
    }
    {
        let e = cac_body_pure::eyes::lock();
        if e.enabled {
            look.eye_rgb = e.rgb;
        }
    }
    {
        let hc = cac_body_pure::haircol::lock();
        if hc.enabled {
            let idx = haircol_lead_index(lead);
            let spec = hc.shown().filter(|_| hc.edit_lead == Some(idx)).unwrap_or(hc.leads[idx].kept);
            for line in cac_body_pure::haircol::to_lines(&spec).lines() {
                if let Some(rest) = line.strip_prefix("haircol ") {
                    look.hair_col.push(rest.to_string());
                }
            }
        }
    }
    if let Some(cw_lead) = CwLead::of_body(lead) {
        let worn: Vec<u32> = look.outfit.pieces().iter().map(|p| p.item).collect();
        look.colourways = colourways.of_lead(cw_lead).into_iter().filter(|(i, _)| cac_core::mat_override::colour_key_worn(&worn, *i)).collect();
    }
    look.mat_overrides = mat_overrides.entries().collect();
    look
}

/// Which parts of the live state a look put on the player without the menu (startup outfit, Put on now) leaves alone:
/// the parts it was saved without. As with hair colour (owner 12-17: an outfit saved without one wiped the menu's
/// colour at every load), a saved outfit with no eye colour, body or face sliders, colourways or material colours does
/// not reset the player's own. The menu (`app` given) still applies a look whole.
#[derive(Debug, Default, PartialEq, Eq)]
struct Leave {
    body: bool,
    face: bool,
    eye: bool,
    colourways: bool,
    mats: bool,
}

fn leave_alone(look: &Appearance, headless: bool) -> Leave {
    if !headless {
        return Leave::default();
    }
    Leave {
        body: look.body_size.is_none() && look.sliders().is_empty(),
        face: look.face_sliders.is_empty(),
        eye: look.eye_rgb.is_none(),
        colourways: look.colourways.is_empty(),
        mats: look.mat_overrides.is_empty(),
    }
}

fn apply_live_extras_inner(lead: Gender, look: &Appearance, mut app: Option<&mut cac_ui::app::App>) -> bool {
    let mut needs_bump = false;
    let leave = leave_alone(look, app.is_none());

    // 1. Body size + body sliders -> cac_body_pure::shared
    {
        let mut g = cac_body_pure::shared::lock();
        if g.enabled && !leave.body {
            let prev_ids: Vec<u32> = g.ov.ctl.iter().map(|(i, _)| *i).collect();
            let mut new_ov = cac_body_pure::Overrides::new();
            let own = g.own_size;
            if let Some(sz) = look.body_size {
                cac_body_pure::set_size(&mut new_ov, Some(sz), own);
            }
            for &(id, val) in look.sliders() {
                if !cac_body_pure::forbidden(id) && cac_body_pure::offered(id) {
                    if let Some(clamped) = cac_body_pure::clamp_ctl(val) {
                        new_ov.set(id, Some(clamped));
                    }
                }
            }
            if g.ov != new_ov {
                for id in prev_ids {
                    g.moved.push(id);
                }
                for &(id, _) in &new_ov.ctl {
                    if !g.moved.contains(&id) {
                        g.moved.push(id);
                    }
                }
                g.ov = new_ov;
                g.rev += 1;
            }
        }
    }

    // 2. Face sculpt sliders -> cac_body_pure::face
    {
        let mut f = cac_body_pure::face::lock();
        if f.enabled && !leave.face {
            let mut vals = cac_body_pure::face::Values::default();
            for (k, v) in &look.face_sliders {
                if let Some(idx) = cac_body_pure::face::find(k) {
                    vals.set(idx, *v);
                }
            }
            if f.values != vals {
                f.values = vals;
                f.rev += 1;
            }
        }
    }

    // 3. Eye RGB -> cac_body_pure::eyes
    {
        let mut e = cac_body_pure::eyes::lock();
        if e.enabled && !leave.eye && e.rgb != look.eye_rgb {
            e.rgb = look.eye_rgb;
            e.hover = None;
            e.rev += 1;
            needs_bump = true;
        }
    }

    // 4. Hair colour -> cac_body_pure::haircol
    {
        let mut hc = cac_body_pure::haircol::lock();
        if hc.enabled {
            let idx = haircol_lead_index(lead);
            let mut spec = cac_body_pure::haircol::empty_spec();
            for line in &look.hair_col {
                let full = if line.starts_with("haircol ") {
                    line.clone()
                } else {
                    format!("haircol {line}")
                };
                let _ = cac_body_pure::haircol::read_line(&full, &mut spec);
            }
            if app.is_none() {
                // put on the player (startup outfit, Put on now): an outfit saved without a hair colour leaves the
                // hair alone (owner 12-17: it wiped the menu's colour at every load); one with a colour is worn too
                if cac_body_pure::haircol::spec_any(&spec) && (hc.leads[idx].kept != spec || hc.leads[idx].worn != spec) {
                    hc.leads[idx].kept = spec;
                    hc.leads[idx].worn = spec;
                    hc.trial = None;
                    hc.rev += 1;
                }
            } else if hc.leads[idx].kept != spec || hc.trial.is_some() {
                hc.leads[idx].kept = spec;
                hc.trial = None;
                hc.rev += 1;
            }
        }
    }

    // 5. Colourways -> app + add_items + wolf fur sync
    let mut cw_book = current_colourways();
    let mut cw_changed = false;
    if let Some(cw_lead) = CwLead::of_body(lead).filter(|_| !leave.colourways) {
        // only the colours of what the look wears: other items keep theirs, and an old look's colours of items it does
        // not wear (the lead's whole book was saved into it) are not put back
        let worn: Vec<u32> = look.outfit.pieces().iter().map(|p| p.item).collect();
        let owns = |i: u32| cac_core::mat_override::colour_key_worn(&worn, i);
        let existing_items: Vec<u32> = cw_book.of_lead(cw_lead).into_iter().map(|(i, _)| i).filter(|&i| owns(i)).collect();
        for item in existing_items {
            if !look.colourways.iter().any(|(i, _)| *i == item) {
                cw_changed |= cw_book.set(cw_lead, item, None);
            }
        }
        for &(item, cw) in look.colourways.iter().filter(|(i, _)| owns(*i)) {
            cw_changed |= cw_book.set(cw_lead, item, Some(cw));
        }
        if cw_changed {
            set_live_colourways(&cw_book);
            let palettes = app.as_deref().map(|a| a.fur_palettes());
            sync_wolf_fur(&cw_book, Some(cw_lead), palettes);
            crate::add_items::save_colourways(&cw_book);
            crate::add_items::set_colourways(cw_book.clone());
            if let Some(a) = app.as_deref_mut() {
                a.set_colourways(cw_book.clone());
            }
            needs_bump = true;
        }
    }

    // 6. Material overrides -> app + mat_override (also applies mask_texture / texture_override)
    let mut mat_book = MatOverrideBook::default();
    for &(item, part, rgb) in &look.mat_overrides {
        mat_book.set(item, part, Some(rgb));
    }
    // a look holds only the player's own mask colours; the masks keep the colours they take from their suits
    mat_book.keep_suit_of(&current_mat_overrides());
    let mat_changed = !leave.mats && mat_book != current_mat_overrides();
    if mat_changed {
        crate::mat_override::commit(&mat_book);
        if let Some(a) = app.as_deref_mut() {
            a.set_mat_overrides(mat_book.clone());
        }
        needs_bump = true;
    }

    if app.is_none() && (cw_changed || mat_changed) {
        *ui_refresh().lock().unwrap_or_else(|e| e.into_inner()) = Some((cw_book, mat_book));
    }

    needs_bump
}

/// Restores all live extras from `look` (body size/sliders, face sliders, eye RGB, hair colour, colourways, mat overrides).
/// Returns `true` if eye colour, colourways, or material overrides changed and the takeover pick should be bumped.
pub fn apply_live_extras(lead: Gender, look: &Appearance, app: &mut cac_ui::app::App) -> bool {
    apply_live_extras_inner(lead, look, Some(app))
}

/// Headless variant for `controls::put_on_now`, queuing any book updates for `overlay.rs` to sync into `App`.
pub fn apply_live_extras_headless(lead: Gender, look: &Appearance) -> bool {
    apply_live_extras_inner(lead, look, None)
}

/// A saved/startup look waiting for `pack_hold` to finish streaming its NPC pack pieces
/// (e.g. pants from another character's pack) before applying to the ped.
struct PendingLook {
    lead: Gender,
    look: Option<Appearance>,
    items: Vec<u32>,
    vars: Vec<(u32, u32)>,
    /// The dressed model's own pieces (`split_look_pieces`).
    own: Vec<u32>,
    wear_on_player: bool,
    why: &'static str,
    since_ms: u64,
    /// Bump the takeover pick after the look is pushed (the menu's extras changed the preview copy).
    bump: bool,
}

static PENDING_APPLY: OnceLock<Mutex<Option<PendingLook>>> = OnceLock::new();
/// The startup outfit of one lead since the last load.
#[derive(Default)]
struct Startup {
    /// When this lead was first seen as the player (ms; 0: not yet).
    seen_ms: u64,
    asks: u32,
    over: bool,
}

impl Startup {
    const fn new() -> Self {
        Startup { seen_ms: 0, asks: 0, over: false }
    }

    /// Whether to ask for the outfit now. `ready`: a dress asked for now would start.
    fn due(&mut self, now: u64, ready: impl FnOnce() -> bool) -> bool {
        if self.over {
            return false;
        }
        if self.seen_ms == 0 {
            self.seen_ms = now;
            return false;
        }
        if now.saturating_sub(self.seen_ms) < STARTUP_SETTLE_MS || !ready() {
            return false;
        }
        self.asks += 1;
        true
    }

    /// What became of the last ask: one that was dropped is asked for again.
    fn settled(&mut self, as_: Whole) {
        self.over |= as_ != Whole::Dropped || self.asks >= STARTUP_ASKS_MAX;
    }
}

/// The leads' startup outfits, and the lead whose outfit is asked for and not settled yet.
struct Startups {
    leads: [Startup; 2],
    asked: Option<usize>,
}

static STARTUPS: Mutex<Startups> = Mutex::new(Startups { leads: [Startup::new(), Startup::new()], asked: None });
static T0: OnceLock<std::time::Instant> = OnceLock::new();

const PACK_WAIT_MAX_MS: u64 = 3500;
const STARTUP_SETTLE_MS: u64 = 2500;
/// Asks at most per load, for one a guard stops midway.
const STARTUP_ASKS_MAX: u32 = 3;

fn now_ms() -> u64 {
    T0.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 1
}

fn pending_slot() -> &'static Mutex<Option<PendingLook>> {
    PENDING_APPLY.get_or_init(|| Mutex::new(None))
}

fn lead_idx(g: Gender) -> usize {
    match g {
        Gender::Male => 1,
        Gender::Female | Gender::Any => 0,
    }
}

fn dispatch_look(
    lead: Gender,
    look: Option<&Appearance>,
    items: Vec<u32>,
    vars: Vec<(u32, u32)>,
    own: Vec<u32>,
    wear_on_player: bool,
    why: &str,
    waited_ms: u64,
    bump: bool,
) {
    let mut needs_bump = bump;
    if let Some(a) = look {
        needs_bump = apply_live_extras_headless(lead, a);
    }
    let count = items.len();
    crate::probe_logic::push_apply_look(items.clone(), vars.clone(), own);
    if needs_bump {
        crate::probe_logic::bump_takeover_pick();
    }
    if wear_on_player {
        crate::player_wear::publish_base_and_vars(&items, &vars);
        crate::player_wear::request_whole();
    }
    let what = if wear_on_player { "asked to wear" } else { "applied" };
    crate::log(&format!("saved_looks: {what} {why} ({count} pieces, waited {waited_ms} ms for packs)"));
}

/// Queues a saved or startup look to apply as soon as `pack_hold` finishes streaming any NPC pack
/// pieces it references (or immediately if all packs are already loaded; capped at 3.5 s).
pub fn queue_apply_when_ready(
    lead: Gender,
    look: Option<Appearance>,
    items: Vec<u32>,
    vars: Vec<(u32, u32)>,
    own: Vec<u32>,
    wear_on_player: bool,
    why: &'static str,
    bump: bool,
) {
    if why != crate::restore_points::WHY_RESTORE {
        crate::restore_points::snapshot(lead);
    }
    crate::pack_hold::note_needed(items.iter().copied());
    if items.is_empty() || !crate::pack_hold::any_loading(&items) {
        // a newer look wins: an older one still waiting for its packs must not land on top of it later
        if let Ok(mut g) = pending_slot().lock() {
            *g = None;
        }
        dispatch_look(lead, look.as_ref(), items, vars, own, wear_on_player, why, 0, bump);
        return;
    }
    if let Ok(mut g) = pending_slot().lock() {
        *g = Some(PendingLook {
            lead,
            look,
            items,
            vars,
            own,
            wear_on_player,
            why,
            since_ms: now_ms(),
            bump,
        });
    }
}

/// Resets per-session startup outfit tracking on save load so `"Set startup"` applies again.
pub fn on_save_load() {
    let mut s = STARTUPS.lock().unwrap_or_else(|e| e.into_inner());
    *s = Startups { leads: [Startup::new(), Startup::new()], asked: None };
    drop(s);
    if let Ok(mut g) = pending_slot().lock() {
        *g = None;
    }
}

/// The player put a look on this lead: a startup outfit that did not go on yet no longer does.
pub fn own_look_worn(male: bool) {
    STARTUPS.lock().unwrap_or_else(|e| e.into_inner()).leads[usize::from(male)].over = true;
}

fn allow_startup_quick_outfit(cutscene: bool, playing_other: bool, player_model: u64) -> bool {
    !cutscene && !playing_other && crate::model_swap::takes_player_catalog(player_model)
}

/// Script-thread tick: applies the saved `"Set startup"` quick outfit once per session after spawn
/// settles (so Protagonist Swap finishes first) and flushes any pack-deferred saved look once ready.
pub fn tick() {
    use std::sync::atomic::Ordering::Relaxed;
    let now = now_ms();

    // 1. Flush any look waiting for NPC packs to stream in.
    let ready = {
        let Ok(mut g) = pending_slot().lock() else { return };
        if let Some(p) = g.as_ref() {
            if !crate::pack_hold::any_loading(&p.items) || now.saturating_sub(p.since_ms) >= PACK_WAIT_MAX_MS {
                g.take()
            } else {
                None
            }
        } else {
            None
        }
    };
    if let Some(p) = ready {
        let waited = now.saturating_sub(p.since_ms);
        let late: Vec<String> = p.items.iter().filter(|&&i| crate::pack_hold::any_loading(&[i])).map(|i| format!("{i:08x}")).collect();
        if !late.is_empty() {
            crate::log(&format!(
                "saved_looks: {} put on after {waited} ms with packs still loading for {}; those pieces may not show",
                p.why,
                late.join(",")
            ));
        }
        dispatch_look(p.lead, p.look.as_ref(), p.items, p.vars, p.own, p.wear_on_player, p.why, waited, p.bump);
    }

    // 2. Auto-apply "Set startup" quick outfit once per session per lead (never onto a swapped-in NPC model).
    if pending_slot().lock().map_or(true, |g| g.is_some()) {
        return; // a look still waits for its packs
    }
    let mut s = STARTUPS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = s.asked {
        let as_ = crate::player_wear::whole();
        if as_ == Whole::Asked {
            return;
        }
        s.asked = None;
        s.leads[i].settled(as_);
        crate::log(&format!("saved_looks: startup outfit {as_:?}, asked for {} time(s)", s.leads[i].asks));
    }
    if crate::data_files::external_swap() || !allow_startup_quick_outfit(
        crate::vise_link::cutscene_playing(),
        crate::model_swap::playing_other(),
        crate::coll_dress::PLAYER_MODEL.load(Relaxed),
    ) {
        return;
    }
    let Some(lead) = crate::add_items::player_body() else { return };
    let idx = lead_idx(lead);
    if !s.leads[idx].due(now, crate::player_wear::ready) {
        return;
    }
    let outfit = load_quick_outfit(lead).map(|look| {
        let own = own_for(crate::coll_dress::PLAYER_MODEL.load(Relaxed), &look);
        (split_look_pieces(&look, &own), own, look)
    });
    let Some(((items, vars), own, look)) = outfit.filter(|((items, _), ..)| !items.is_empty()) else {
        s.leads[idx].over = true;
        return;
    };
    s.asked = Some(idx);
    drop(s);
    queue_apply_when_ready(lead, Some(look), items, vars, own, true, "startup_quick_outfit", false);
}

#[cfg(test)]
mod tests {
    use super::*;
    use cac_core::colourway::Colourway;

    #[test]
    fn full_reset_copies_the_state_files_it_changes_and_nothing_else() {
        let dir = temp_dir("reset");
        for f in ["villain-wear-body-00000000000000aa.txt", "villain-wear-skin-00000000000000aa.txt", "villain-wear-haircol-lucia.txt", "villain-wear-saved-outfit-lucia.txt", "villain-wear-appearance.txt", "villain-wear-mat-colours.txt", "villain-wear-looks-lucia.txt", "villain-wear-render.txt"] {
            std::fs::write(dir.join(f), f).unwrap();
        }
        let to = dir.join("villain-wear-before-reset").join("1");
        assert_eq!(back_up_state_in(&dir, &to), 6);
        assert_eq!(std::fs::read_to_string(to.join("villain-wear-skin-00000000000000aa.txt")).unwrap(), "villain-wear-skin-00000000000000aa.txt");
        assert!(!to.join("villain-wear-looks-lucia.txt").exists(), "the saved looks stay out of it");
        assert!(!to.join("villain-wear-render.txt").exists());
        assert!(dir.join("villain-wear-body-00000000000000aa.txt").exists(), "copied, not moved");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("vw-saved-looks-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_look(item: u32, pack: u32) -> Appearance {
        let mut a = Appearance::new();
        a.outfit = Outfit::from_pieces([Piece { item, pack }]);
        a.set_body_size(1.06);
        a.set_slider(0x2a, 0.75);
        a.face_sliders.push(("eye_s".into(), 0.08));
        a.eye_rgb = Some([0x2e, 0x6c, 0xc8]);
        a.hair_col.push("0 1 200 80 60 0 45 70 85 0".into());
        a.colourways.push((0x6df7_e091, Colourway { palette: 0x1a5e_6fbf, rows: [0x39, 0x06, 0x00] }));
        a.mat_overrides.push((0xc698_79c5, 0, [0xbc, 0x4a, 0x00]));
        a
    }

    #[test]
    fn put_on_without_the_menu_leaves_what_the_look_was_saved_without() {
        let bare = sample_look(0x1111, 0);
        assert_eq!(leave_alone(&bare, false), Leave::default(), "the menu applies a look whole");
        assert_eq!(leave_alone(&bare, true), Leave::default(), "a full look sets every part");
        let mut outfit_only = Appearance::new();
        outfit_only.outfit = Outfit::from_pieces([Piece { item: 0x1111, pack: 0 }]);
        assert_eq!(leave_alone(&outfit_only, true), Leave { body: true, face: true, eye: true, colourways: true, mats: true });
    }

    #[test]
    fn every_distinct_corrupt_book_keeps_a_backup() {
        let dir = temp_dir("bad2");
        let path = dir.join(looks_file(Gender::Female));
        std::fs::write(&path, "first corruption").unwrap();
        save_lead_in(&dir, Gender::Female, &[("A".into(), sample_look(0x1111, 0))]).unwrap();
        std::fs::write(&path, "second corruption").unwrap();
        // read (backs up) then saved over (no second copy of the same bytes)
        assert!(load_all_in(&dir).0.is_empty());
        save_lead_in(&dir, Gender::Female, &[("B".into(), sample_look(0x2222, 0))]).unwrap();
        let name = looks_file(Gender::Female);
        assert_eq!(std::fs::read_to_string(dir.join(format!("{name}.bad"))).unwrap(), "first corruption");
        assert_eq!(std::fs::read_to_string(dir.join(format!("{name}.bad.1"))).unwrap(), "second corruption");
        assert!(!dir.join(format!("{name}.bad.2")).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_bad_line_keeps_the_other_looks_through_load_and_save() {
        let dir = temp_dir("salvage");
        save_lead_in(&dir, Gender::Female, &[("A".into(), sample_look(0x1111, 0)), ("B".into(), sample_look(0x2222, 0))]).unwrap();
        let path = dir.join(looks_file(Gender::Female));
        let text = std::fs::read_to_string(&path).unwrap();
        // a hand edit breaks one line of slot A
        let broken = text.replacen("00001111 00000000", "00001111 zz", 1);
        assert_ne!(broken, text);
        std::fs::write(&path, &broken).unwrap();
        let (lucia, _) = load_all_in(&dir);
        assert_eq!(lucia.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), vec!["B"], "B survives A's bad line");
        // the next save writes what loaded, and the file as it was is kept
        save_lead_in(&dir, Gender::Female, &lucia).unwrap();
        let name = looks_file(Gender::Female);
        assert_eq!(std::fs::read_to_string(dir.join(format!("{name}.bad"))).unwrap(), broken);
        assert_eq!(load_all_in(&dir).0.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_book_from_a_newer_build_is_never_saved_over() {
        let dir = temp_dir("newer");
        let path = dir.join(looks_file(Gender::Female));
        let newer = "cac-outfits 99\nslot\tfrom the future\n00001111 00000000\n";
        std::fs::write(&path, newer).unwrap();
        assert!(load_all_in(&dir).0.is_empty(), "this build cannot read it");
        let r = save_lead_in(&dir, Gender::Female, &[("new".into(), sample_look(0x3333, 0))]);
        assert!(r.is_err(), "the save is refused");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), newer, "the newer book is untouched");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_book_with_a_byte_order_mark_loads_and_is_not_replaced() {
        let dir = temp_dir("bom");
        save_lead_in(&dir, Gender::Female, &[("A".into(), sample_look(0x1111, 0))]).unwrap();
        let path = dir.join(looks_file(Gender::Female));
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("\u{feff}{text}")).unwrap();
        assert_eq!(load_all_in(&dir).0.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn per_lead_round_trip_and_legacy_migration() {
        let dir = temp_dir("roundtrip");
        // Legacy cac-outfits.txt migrates once into Lucia's file when Lucia's file doesn't exist.
        let mut legacy = SlotBook::new();
        let l1 = sample_look(0x1111_0001, DEFAULT_PACK);
        assert!(legacy.set("Legacy Beach", l1.clone()));
        std::fs::write(dir.join(LEGACY_FILE), legacy.serialize()).unwrap();

        let (lucia, jason) = load_all_in(&dir);
        assert_eq!(lucia, vec![("Legacy Beach".to_string(), l1.clone())]);
        assert!(jason.is_empty());
        assert!(dir.join(LOOKS_LUCIA).exists());

        // Save distinct looks for Lucia and Jason and verify per-lead isolation.
        let l2 = sample_look(0x2222_0002, 0x9999_0001);
        let j1 = sample_look(0x3333_0003, 0x8888_0002);
        save_lead_in(&dir, Gender::Female, &[("Club".into(), l2.clone())]).unwrap();
        save_lead_in(&dir, Gender::Male, &[("Street".into(), j1.clone())]).unwrap();

        let (lucia2, jason2) = load_all_in(&dir);
        assert_eq!(lucia2, vec![("Club".to_string(), l2)]);
        assert_eq!(jason2, vec![("Street".to_string(), j1)]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_file_backs_up_to_bad_once_before_overwrite() {
        let dir = temp_dir("corrupt");
        let path = dir.join(LOOKS_LUCIA);
        let bad = dir.join(format!("{LOOKS_LUCIA}.bad"));
        std::fs::write(&path, "not a valid outfit file\n").unwrap();

        // Load fails safely and creates .bad backup once.
        let (lucia, _) = load_all_in(&dir);
        assert!(lucia.is_empty());
        assert_eq!(std::fs::read_to_string(&bad).unwrap(), "not a valid outfit file\n");

        // Corrupting the primary again and saving must NOT overwrite the original .bad backup.
        std::fs::write(&path, "second corruption\n").unwrap();
        let good = sample_look(0x4444_0004, DEFAULT_PACK);
        save_lead_in(&dir, Gender::Female, &[("Fresh".into(), good.clone())]).unwrap();
        assert_eq!(std::fs::read_to_string(&bad).unwrap(), "not a valid outfit file\n");
        let (reloaded, _) = load_all_in(&dir);
        assert_eq!(reloaded, vec![("Fresh".to_string(), good)]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quick_outfit_save_load_and_clear_per_lead() {
        let dir = temp_dir("quick");
        assert!(load_quick_in(&dir, Gender::Female).is_none());
        assert!(load_quick_in(&dir, Gender::Male).is_none());

        // Empty look is refused.
        assert!(save_quick_in(&dir, Gender::Female, &Appearance::new()).is_err());

        let lf = sample_look(0x5555_0005, 0x1234_5678);
        let lm = sample_look(0x6666_0006, DEFAULT_PACK);
        assert_eq!(save_quick_in(&dir, Gender::Female, &lf).unwrap(), 1);
        assert_eq!(save_quick_in(&dir, Gender::Male, &lm).unwrap(), 1);
        assert_eq!(load_quick_in(&dir, Gender::Female), Some(lf));
        assert_eq!(load_quick_in(&dir, Gender::Male), Some(lm.clone()));

        clear_quick_in(&dir, Gender::Female);
        assert!(load_quick_in(&dir, Gender::Female).is_none());
        assert_eq!(load_quick_in(&dir, Gender::Male), Some(lm));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn haircol_lead_index_matches_cac_body_pure_and_preserves_per_lead_colour() {
        assert_eq!(haircol_lead_index(Gender::Male), cac_body_pure::haircol::JASON);
        assert_eq!(haircol_lead_index(Gender::Female), cac_body_pure::haircol::LUCIA);
        assert_eq!(haircol_lead_index(Gender::Any), cac_body_pure::haircol::LUCIA);
        assert_eq!(haircol_lead_index(Gender::Male), 0);
        assert_eq!(haircol_lead_index(Gender::Female), 1);

        let jason_col = cac_body_pure::haircol::HairCol {
            on: true,
            h: 210,
            s: 70,
            v: 50,
            ..cac_body_pure::haircol::HairCol::default()
        };
        let lucia_col = cac_body_pure::haircol::HairCol {
            on: true,
            h: 35,
            s: 80,
            v: 65,
            ..cac_body_pure::haircol::HairCol::default()
        };
        let mut jason_spec = cac_body_pure::haircol::empty_spec();
        jason_spec[0] = jason_col;
        let mut lucia_spec = cac_body_pure::haircol::empty_spec();
        lucia_spec[0] = lucia_col;

        let saved_state = {
            let mut hc = cac_body_pure::haircol::lock();
            let prev = (hc.enabled, hc.edit_lead, hc.leads, hc.trial);
            hc.enabled = true;
            hc.edit_lead = None;
            hc.trial = None;
            hc.leads[cac_body_pure::haircol::JASON].kept = jason_spec;
            hc.leads[cac_body_pure::haircol::LUCIA].kept = lucia_spec;
            prev
        };

        let cw = ColourwayBook::new();
        let mat = MatOverrideBook::default();
        let cap_jason = capture_live_appearance(Gender::Male, &[], &cw, &mat);
        let cap_lucia = capture_live_appearance(Gender::Female, &[], &cw, &mat);
        assert!(cap_jason.hair_col.iter().any(|l| l.starts_with("0 1 210 70 50")), "{:?}", cap_jason.hair_col);
        assert!(cap_lucia.hair_col.iter().any(|l| l.starts_with("0 1 35 80 65")), "{:?}", cap_lucia.hair_col);

        // Clear both leads, then apply each captured look and verify it lands in its own haircol lead slot.
        {
            let mut hc = cac_body_pure::haircol::lock();
            hc.leads[cac_body_pure::haircol::JASON].kept = cac_body_pure::haircol::empty_spec();
            hc.leads[cac_body_pure::haircol::LUCIA].kept = cac_body_pure::haircol::empty_spec();
        }
        apply_live_extras_headless(Gender::Male, &cap_jason);
        apply_live_extras_headless(Gender::Female, &cap_lucia);
        {
            let mut hc = cac_body_pure::haircol::lock();
            assert_eq!(hc.leads[cac_body_pure::haircol::JASON].kept[0].h, 210);
            assert_eq!(hc.leads[cac_body_pure::haircol::LUCIA].kept[0].h, 35);
            (hc.enabled, hc.edit_lead, hc.leads, hc.trial) = saved_state;
        }
    }

    /// A tester's log of 2026-12-24: the outfit was asked for 2.5 s after each load whether or not it could be put on, and
    /// its make-up never was.
    #[test]
    fn a_startup_outfit_waits_for_the_load_and_is_asked_for_until_it_is_on() {
        let mut s = Startup::new();
        assert!(!s.due(100, || true), "the player was just built");
        assert!(!s.due(100 + STARTUP_SETTLE_MS, || false), "a loading screen, a fade or another dress");
        assert!(!s.due(60_000, || false));
        assert!(s.due(60_016, || true));
        s.settled(Whole::Dropped);
        assert!(!s.due(60_032, || false));
        assert!(s.due(60_048, || true), "a guard came up midway: asked for again");
        s.settled(Whole::On);
        assert!(!s.due(90_000, || true), "once per load");
    }

    #[test]
    fn a_startup_outfit_is_not_asked_for_without_end() {
        let mut s = Startup::new();
        s.due(1, || true);
        let asks = (0..10).filter(|_| s.due(10_000, || true).then(|| s.settled(Whole::Dropped)).is_some()).count();
        assert_eq!(asks as u32, STARTUP_ASKS_MAX);
        let mut s = Startup::new();
        s.due(1, || true);
        assert!(s.due(10_000, || true));
        s.settled(Whole::Over);
        assert!(!s.due(10_016, || true), "the title refuses a piece");
    }

    #[test]
    fn startup_quick_outfit_never_applies_to_swapped_npcs() {
        assert!(allow_startup_quick_outfit(false, false, cac_core::LUCIA_KEY));
        assert!(allow_startup_quick_outfit(false, false, cac_core::JASON_KEY));
        assert!(!allow_startup_quick_outfit(true, false, cac_core::LUCIA_KEY));
        assert!(!allow_startup_quick_outfit(false, true, cac_core::LUCIA_KEY));
        // Young Sugarbaby Casual (F) NPC model must never receive Jason/Lucia's startup outfit.
        assert!(!allow_startup_quick_outfit(false, false, 0x1048_f469_dbfd_c103));
        assert!(!allow_startup_quick_outfit(false, true, 0x1048_f469_dbfd_c103));
    }
}
