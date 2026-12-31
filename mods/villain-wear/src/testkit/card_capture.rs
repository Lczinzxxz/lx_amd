//! Game-native card captures, the game side (findings/CI-card-capture.md). Pure logic: `card_capture_logic` (driver,
//! queue, checks); storage and the browser's lookup: `cac_ui::capture_cache`; the frame copy: `testkit::card_grab`.
//!
//! Off unless `card_capture = on` in villain-wear-render.txt, and it also needs `probe_scene`, `probe_takeover`,
//! `preview_copy` and `section_cam` on (the copy, its dresser and the camera). With it off, existing captures are
//! still shown (the folder is read once, nothing is written) and every hook below returns after one atomic load.
//!
//! Threads and what each does here:
//! - game frame thread (`probe_live::takeover_frame`, every scene tick, 500 ms): `takeover_seen`, `takeover_event`
//!   publish what the takeover shows on the preview copy (a few atomic stores).
//! - UI thread (overlay loop, ~120 Hz): `owner_input`, `ui_tick`, `view_override`: the driver. It writes takeover picks
//!   exactly as a hover does, so the owner's next hover simply wins; it pauses on any input.
//! - Present thread: `render::card_grab::begin/record/submitted` (Windows; one box copy per asked frame).
//! - capture worker (one thread, started only when on): maps finished copies, converts and shrinks them, and stores
//!   pictures (BC1 + deflate, pack file and index). No file I/O and no image work on the game, Present or UI threads.
//! The player is never dressed: the driver only names items for the takeover, which dresses its stand-in and stops
//! itself if that is the player, and the driver works only while the stand-in is the preview copy.

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering::*};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use cac_core::{Catalog, Gender};
use cac_ui::capture_cache as cc;

use crate::card_capture_logic as l;
use crate::testkit::card_grab as grab;
use crate::view_code::{code_override_word, tattoo_code};
use crate::owner_input_logic as oi;
use crate::probe_logic::{TPhase, TAKEOVER_PICK};

/// The driver may run (config on and its prerequisites on).
static ON: AtomicBool = AtomicBool::new(false);
static CFG: OnceLock<l::Config> = OnceLock::new();
/// `card_capture_skip` (categories or words left out of the queue).
static SKIP: OnceLock<Vec<String>> = OnceLock::new();
/// `card_capture_retake = Hairstyles, Dresses & Jumpsuits` (owner 12-13: "a lot of the cards aren't very well done"):
/// categories (same word rule as `card_capture_skip`) whose existing pictures are taken again; the new index line wins.
static RETAKE: OnceLock<Vec<String>> = OnceLock::new();
/// `card_capture_retake_since = <unix seconds>`: a retake picture taken at or after this time counts as done, so a
/// stopped retake carries on where it left off instead of starting over (0 = every picture in the categories again).
static RETAKE_SINCE: AtomicU64 = AtomicU64::new(0);
fn remember_unwearable(item: u32, body: u64) {
    if !crate::unwearable::remember(item, body) {
        return;
    }
    let Some(path) = crate::beside(crate::unwearable::FILE) else { return };
    use std::io::Write;
    let fresh = !path.exists();
    match std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        Ok(mut f) => {
            // a hand-edited file without a final newline must not swallow this line
            if !fresh && std::fs::read(&path).is_ok_and(|b| b.last().is_some_and(|c| *c != b'\n')) {
                let _ = writeln!(f);
            }
            if fresh {
                let _ = writeln!(f, "# items the game drops from the capture copy (card capture skips them; delete a line to retry)");
            }
            let _ = writeln!(f, "{item:08x}\t{body:016x}");
            crate::log(&format!("card_capture: {item:08x} unwearable for body {body:016x}: skipped from now on"));
        }
        Err(e) => crate::log(&format!("card_capture: {} not written ({e})", crate::unwearable::FILE)),
    }
}
/// Diagnostic (12-13 cross-body tattoo test): `card_capture_only = <hex ids>` captures only these items; empty = all.
static ONLY: OnceLock<Vec<u32>> = OnceLock::new();
/// Sentinel `card_capture_only = outfits`: exclude regular catalog items from the queue so only `add_outfits` jobs run.
static ONLY_OUTFITS: AtomicBool = AtomicBool::new(false);
/// `card_capture_all_variations = on` (default off): bypass `lead_jobs` so every variation in every browser card is queued.
static ALL_VARIATIONS: AtomicBool = AtomicBool::new(false);
/// Diagnostic: `card_capture_target = partner` asks for the other lead's copy once the menu is open (capture on Jason).
static TARGET_PARTNER: AtomicBool = AtomicBool::new(false);
/// The partner diagnostic is configured (stays set; `TARGET_PARTNER` is the one-shot ask).
static PARTNER_DIAG: AtomicBool = AtomicBool::new(false);

/// The body key `takeover_seen` gets (`l::capture_body`): the copy's own model under the partner diagnostic.
pub fn capture_body(player: Option<u64>, copy_model: u64, copy_is_ours: bool, parlor: bool) -> Option<u64> {
    l::capture_body(player, copy_model, copy_is_ours, parlor, PARTNER_DIAG.load(Relaxed))
}
/// The section view the driver wants (255 = none: the owner's section).
static VIEW: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(u16::MAX);

// what the takeover shows, published atomically as one snapshot by the game thread (no torn multi-atomic reads)
#[derive(Clone, Copy)]
struct TkSnapshot {
    beat: u64,
    copy: u64,
    parlor_copy: u64,
    body: u64,
    state: u64,
    since: u64,
    shown: u64,
    worn: u8,
}
static TK_SNAP: Mutex<TkSnapshot> = Mutex::new(TkSnapshot { beat: 0, copy: 0, parlor_copy: 0, body: 0, state: 0, since: 0, shown: 0, worn: 0 });
static TK_SIG: AtomicU64 = AtomicU64::new(0);
static TK_SINCE: AtomicU64 = AtomicU64::new(0);
/// Like `TK_SINCE`, the worn list left out (state, item, copy): `card_capture_fast` settles from it.
static TK_SHOWN: AtomicU64 = AtomicU64::new(0);
static TK_SHOWN_SIG: AtomicU64 = AtomicU64::new(0);
static TK_FAILED: Mutex<Vec<u32>> = Mutex::new(Vec::new());
/// The takeover's last word is this old at most, else it is not running.
const TK_FRESH_MS: u64 = 1_500;

/// Finished frame copies, shrunk by the worker, for the driver.
static RESULTS: Mutex<Vec<l::Grab>> = Mutex::new(Vec::new());
static WORK: Mutex<VecDeque<l::Capture>> = Mutex::new(VecDeque::new());
static WORK_CV: Condvar = Condvar::new();
static UI: Mutex<Option<UiSide>> = Mutex::new(None);

fn wake_worker() {
    if let Ok(_g) = WORK.lock() {
        WORK_CV.notify_one();
    }
}
/// The menu's catalog, kept whatever the order of start-up: the overlay can hand it over before `configure` switched
/// capturing on (run 10, 12-10: it did, the queue was never made and capturing silently never ran).
static CATALOG: OnceLock<Arc<Catalog>> = OnceLock::new();
static OWNER_TRACK: Mutex<oi::Tracker> = Mutex::new(oi::Tracker::new_const());

struct UiSide {
    driver: l::Driver,
    /// The takeover pick as last seen or written here; any other value means the owner picked.
    last_seen: u64,
    /// When the owner last moved, clicked or typed (`owner_input`).
    input_at: u64,
    /// The last pick the driver wrote.
    ours: u64,
    refused: HashSet<u32>,
    fit_version: u32,
    /// The parlor plan last applied to the queue's tattoo jobs: (version, failed), None = none yet.
    parlor_plan: Option<(u32, bool)>,
    /// Nail cards on the player in the salon (`card_capture_target = player`).
    player: crate::card_player::PlayerSide,
}

fn now_ms() -> u64 {
    static T0: OnceLock<Instant> = OnceLock::new();
    T0.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn flag(text: &str, key: &str) -> bool {
    crate::probe_logic::config_value(text, key).is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "on" | "1" | "yes" | "true"))
}

/// Worker thread start (lib.rs, after `probe_live::configure`). Reads the capture folder beside the DLL and installs
/// it for the browser; with `card_capture = on` and its prerequisites, opens it for writing and starts the worker.
pub fn configure(cfg_text: &str) {
    let (cfg, warnings) = l::Config::parse(cfg_text);
    if let Some(d) = crate::probe_logic::config_value(cfg_text, "card_capture_facing_turn_deg").and_then(|v| v.parse::<f32>().ok()).filter(|d| d.is_finite()) {
        FACING_TURN.store(d.to_radians().to_bits(), Relaxed);
        crate::log(&format!("card_capture: diagnostic facing turn {d} degrees (card_capture_facing_turn_deg)"));
    }
    for w in warnings {
        crate::log(&format!("card_capture: {w}"));
    }
    // `card_capture_dir = <folder beside the DLL>` (owner 12-13): a staging folder for a retake, so the cards in use
    // are never written; promoted by hand after the checks. A plain folder name only (no path).
    let asked = crate::probe_logic::config_value(cfg_text, "card_capture_dir");
    let name = l::staging_dir(asked);
    if asked.is_some() && name.is_none() {
        // never fall back to the cards in use when a staging folder was asked for (a retake would overwrite them)
        crate::log(&format!("card_capture: card_capture_dir = {asked:?} is no plain folder name; capture stays OFF"));
        return;
    }
    let Some(dir) = crate::beside(name.as_deref().unwrap_or(cc::DIR)) else { return };
    if let Some(n) = &name {
        crate::log(&format!("card_capture: folder {n} (card_capture_dir), not {}", cc::DIR));
    }
    let salon = flag(cfg_text, "card_capture_salon");
    crate::probe_logic::SALON_CAPTURE.store(salon, Relaxed);
    if salon {
        crate::log("card_capture: salon chair mode ON (uses shop twin ped + live salon camera)");
    }
    let req: &[&str] = if salon || crate::card_player::target_on() {
        &["probe_scene", "probe_takeover"]
    } else {
        &["probe_scene", "probe_takeover", "preview_copy", "section_cam"]
    };
    let missing: Vec<&str> = req.iter().copied().filter(|k| !flag(cfg_text, k)).collect();
    let run = cfg.on && missing.is_empty();
    if cfg.on && !run {
        crate::log(&format!("card_capture: on in the config but needs {} on too; captures are only shown, none taken", missing.join(", ")));
    }
    if !run {
        // read only: show what earlier runs captured (or bundled cutout cards in data dir / external ASSETS pack)
        let mut try_dirs = vec![dir.clone()];
        if name.is_none() {
            if let Some(assets_root) = crate::assets_dir() {
                let ext = assets_root.join(cc::DIR);
                if ext != dir {
                    try_dirs.push(ext);
                }
            }
        }
        for d in &try_dirs {
            match cc::CaptureCache::load_dir(d) {
                Ok((c, ld)) if !c.is_empty() => {
                    crate::log(&format!(
                        "card_capture: {} captures + {} cutouts shown from {} ({} bad lines skipped); capturing off",
                        c.len(),
                        c.cutout_len(),
                        d.display(),
                        ld.bad
                    ));
                    cc::install(Some(Arc::new(c)));
                    return;
                }
                Ok(_) => {}
                Err(e) => crate::log(&format!("card_capture: captures not read from {}: {e}", d.display())),
            }
        }
        return;
    }
    let (store, rows, ld) = match cc::Store::open(&dir) {
        Ok(s) => s,
        Err(e) => {
            crate::log(&format!("card_capture: folder not usable, capturing off: {e}"));
            return;
        }
    };
    let cache = Arc::new(cc::CaptureCache::new(&dir, rows));
    cc::install(Some(cache.clone()));
    // full-size pictures kept beside the cards until the card pack is approved (owner 12-16)
    let _ = FULL_DIR.set(dir.join("full"));
    grab::set_notify(Some(wake_worker_ffi));
    let started = std::thread::Builder::new().name("vw-card-capture".into()).spawn(move || worker(store, cache)).is_ok();
    if !started {
        crate::log("card_capture: worker thread not started, capturing off");
        return;
    }
    let _ = CFG.set(cfg);
    let skip = l::parse_skip(cfg_text);
    if !skip.is_empty() {
        crate::log(&format!("card_capture: skipping categories matching {skip:?}"));
    }
    let _ = SKIP.set(skip);
    let raw_only = crate::probe_logic::config_value(cfg_text, "card_capture_only").map(str::trim);
    let only_outfits = raw_only.is_some_and(|v| v.eq_ignore_ascii_case("outfits"));
    ONLY_OUTFITS.store(only_outfits, Relaxed);
    let only: Vec<u32> = if only_outfits {
        crate::log("card_capture: outfits-only mode (card_capture_only = outfits); catalog items excluded");
        Vec::new()
    } else {
        let v: Vec<u32> = raw_only
            .map_or_else(Vec::new, |v| v.split(',').filter_map(|w| u32::from_str_radix(w.trim().trim_start_matches("0x"), 16).ok()).collect());
        if !v.is_empty() {
            crate::log(&format!("card_capture: diagnostic, only {} items (card_capture_only)", v.len()));
        }
        v
    };
    let _ = ONLY.set(only);
    if flag(cfg_text, "card_capture_all_variations") {
        ALL_VARIATIONS.store(true, Relaxed);
        crate::log("card_capture: capturing all variations per card (card_capture_all_variations = on)");
    }
    let retake: Vec<String> = crate::probe_logic::config_value(cfg_text, "card_capture_retake")
        .map_or_else(Vec::new, |v| v.split(',').map(|w| w.trim().to_ascii_lowercase()).filter(|w| !w.is_empty()).collect());
    if !retake.is_empty() {
        crate::log(&format!("card_capture: retaking {retake:?} (card_capture_retake)"));
    }
    let _ = RETAKE.set(retake);
    if let Some(t) = crate::probe_logic::config_value(cfg_text, "card_capture_retake_since").and_then(|v| v.trim().parse::<u64>().ok()) {
        crate::log(&format!("card_capture: retake keeps pictures taken since {t} (card_capture_retake_since)"));
        RETAKE_SINCE.store(t, Relaxed);
    }
    // `card_capture_target = player` (owner 12-17): nail cards retaken on the player in the salon (card_player.rs)
    if crate::probe_logic::config_value(cfg_text, "card_capture_target").is_some_and(|v| v.eq_ignore_ascii_case("player")) {
        crate::card_player::set_target(true);
        crate::log("card_capture: nail cards on the player under the game's salon camera (card_capture_target = player)");
    }
    if crate::probe_logic::config_value(cfg_text, "card_capture_target").is_some_and(|v| v.eq_ignore_ascii_case("partner")) {
        TARGET_PARTNER.store(true, Relaxed);
        PARTNER_DIAG.store(true, Relaxed);
        crate::log("card_capture: diagnostic, capturing on the other lead's copy (card_capture_target = partner)");
    }
    ON.store(true, Release);
    make_queue(); // the catalog may already be here
    crate::log(&format!(
        "card_capture: ON, order {:?}; {} captures in {} ({} bad lines skipped); pictures {}x{} BC1+deflate; runs while the menu is open and untouched for {} s",
        cfg.order,
        cc::installed().map_or(0, |c| c.len()),
        dir.display(),
        ld.bad,
        cc::CARD_W,
        cc::CARD_H,
        cfg.idle_ms / 1000
    ));
}

/// UI thread, once at start: the queue from the catalog (catalog order; the view from the item's category).
pub fn set_catalog(catalog: &Arc<Catalog>) {
    let _ = CATALOG.set(catalog.clone());
    crate::parlor::set_catalog(catalog);
    make_queue();
}

/// Builds the driver and its queue once both the catalog and the configuration are there (either order).
fn make_queue() {
    let Some(cfg) = CFG.get().copied().filter(|_| ON.load(Acquire)) else { return };
    let Some(catalog) = CATALOG.get() else { return };
    if UI.lock().is_ok_and(|u| u.is_some()) {
        return;
    }
    // the browser's own visibility rule (cac_ui::models::build): an item no card or card strip shows (a colour-named
    // copy of a hairstyle that one_per_style folds away, and the like) gets no picture either
    let models = cac_ui::models::build(catalog);
    let shown: HashSet<u32> = models.iter().flat_map(|m| m.items.iter().copied()).collect();
    let only_outfits = ONLY_OUTFITS.load(Relaxed);
    let fur_set: HashSet<u32> = crate::characters::fur_list().into_iter().collect();
    let jobs: Vec<l::Job> = if only_outfits {
        Vec::new()
    } else {
        catalog
            .iter_ids()
            .filter_map(|id| catalog.get(id))
            .filter(|it| shown.contains(&it.id))
            .filter(|it| !l::skipped(&it.category, SKIP.get().map_or(&[][..], |v| v.as_slice())))
            .filter(|it| ONLY.get().is_none_or(|o| o.is_empty() || o.contains(&it.id)))
            // on the player in the salon only the nail cards are taken (card_capture_target = player)
            .filter(|it| !crate::card_player::target_on() || crate::card_player_logic::is_nail_category(&it.category))
            // 12-11 owner: colour-only categories get no picture; the browser shows them as colour swatches
            // (ui/src/models.rs is_colour category), so a card per hair or brow colour was wasted capture time.
            .filter(|it| !matches!(it.category.as_str(), "Hair Color" | "Facial Hair & Brow Color"))
            .map(|it| l::Job {
                item: it.id,
                pack: 0,
                // tattoos: the place's own view and side, parlor mode, one block (owner 12-11); else the category's view
                view: if matches!(it.category.as_str(), "Nails" | "Fingernails") {
                    l::nails_code()
                } else if matches!(it.category.as_str(), "Toenails" | "Pedicure") {
                    l::toenails_code()
                } else if crate::probe_logic::is_tattoo_category(&it.category) {
                    tattoo_code(catalog, it.id, &it.category)
                } else {
                    // Underwear by its finer slot: a bra at the chest, briefs at the hips, a one-piece whole (owner 12-11);
                    // Bracelets/Watches by their actual wrist side; full-torso Body Chains as Upper.
                    let cat = match it.category.as_str() {
                        "Underwear" => crate::probe_logic::underwear_part(&it.name).unwrap_or("Underwear"),
                        "Piercings & Earrings" => crate::probe_logic::piercing_part(&it.name).unwrap_or("Piercings & Earrings"),
                        "Bracelets" | "Watches" => crate::probe_logic::wrist_part(it.id),
                        "Necklaces & Chains" => crate::probe_logic::necklace_part(&it.name).unwrap_or("Necklaces & Chains"),
                        c => c,
                    };
                    // seen from the same side as in the menu (section_cam::facing_of: bags from the back, a watch from its arm)
                    l::aim_code(crate::section_cam::view_index(crate::section_cam::view_of(cat)), l::facing_quadrant(crate::section_cam::facing_of(cat)))
                },
                category: it.category.clone(),
                variation: it.variant.as_deref().and_then(cc::clean_variation),
                // Fur items are unisex on both bodies (cac_core::fur), so keep them capturable on female leads too.
                gender: if fur_set.contains(&it.id) {
                    0
                } else {
                    match it.gender {
                        Gender::Male => 1,
                        Gender::Female => 2,
                        Gender::Any => 0,
                    }
                },
                body_override: None,
            })
            .collect()
    };
    // one picture per card: its lead variation only (owner 12-11), unless card_capture_all_variations = on
    let cards: Vec<(&[u32], &[String])> = models.iter().map(|m| (m.items.as_slice(), m.variants.as_slice())).collect();
    let retake = RETAKE.get().map_or(&[][..], |v| v.as_slice());
    let all_vars = ALL_VARIATIONS.load(Relaxed);
    let mut jobs = if all_vars { jobs } else { l::lead_jobs(jobs, &cards) };
    if !only_outfits && !crate::card_player::target_on() && !l::skipped("Animal Suits", SKIP.get().map_or(&[][..], |v| v.as_slice())) {
        let whole = l::Code::from(crate::section_cam::view_index(crate::section_cam::View::Whole));
        let only = ONLY.get().map_or(&[][..], |v| v.as_slice());
        for p in cac_core::mat_override::SUIT_PRESETS {
            if only.is_empty() || only.contains(&p.id) {
                jobs.push(l::Job {
                    item: p.id,
                    pack: 0,
                    view: whole,
                    category: "Animal Suits".to_string(),
                    variation: None,
                    gender: 0,
                    body_override: None,
                });
            }
        }
    }
    // the player's nail cards are always retaken (card_capture_retake_since still keeps the newer ones)
    let again: HashSet<u32> = if crate::card_player::target_on() {
        jobs.iter().map(|j| j.item).collect()
    } else if retake.is_empty() {
        HashSet::new()
    } else {
        // `fur` retakes the Fur tab's pieces (and the suit presets) whatever their category: the female fur copies
        // (fur_copies) changed how they look on Lucia (owner 12-18)
        let fur = retake.iter().any(|w| w == "fur");
        jobs.iter().filter(|j| l::skipped(&j.category, retake) || (fur && (fur_set.contains(&j.item) || j.category == "Animal Suits"))).map(|j| j.item).collect()
    };
    let mut queue = l::Queue::new(jobs);
    if let Some(c) = cc::installed() {
        let since = RETAKE_SINCE.load(Relaxed);
        for k in c.keys() {
            if !again.contains(&k.0) || (since > 0 && c.row(k).is_some_and(|r| r.captured >= since)) {
                queue.mark_done(k);
            }
        }
    }
    if !again.is_empty() {
        crate::log(&format!("card_capture: {} items to retake", again.len()));
    }
    let pick = TAKEOVER_PICK.load(Relaxed);
    if let Ok(mut u) = UI.lock() {
        if u.is_none() {
            crate::log(&format!(
                "card_capture: queue of {} cards ready ({}; {} items on cards)",
                queue.len(),
                if only_outfits { "outfits only" } else if all_vars { "all variations" } else { "one per browser card" },
                shown.len()
            ));
            *u = Some(UiSide { driver: l::Driver::new(cfg, queue), last_seen: pick, input_at: 0, ours: 0, refused: HashSet::new(), fit_version: u32::MAX, parlor_plan: None, player: Default::default() });
        }
    }
}

/// UI thread: the Outfits cards of the edited model (owner 12-13: "if you can make the outfits work take captures for
/// them"). They are no catalog items, so they join the queue when the game's list is read; whole view, `Outfits`
/// category (so `card_capture_skip = Outfits` still leaves them out). Keyed under `body_key` so swapped characters
/// never collide with the lead's own outfit slots.
pub fn add_outfits(ids: &[u32], body_key: u64) {
    if !ON.load(Relaxed) || crate::card_player::target_on() || l::skipped(cac_core::outfits::CATEGORY, SKIP.get().map_or(&[][..], |v| v.as_slice())) {
        return;
    }
    let only = ONLY.get().map_or(&[][..], |v| v.as_slice());
    let only_outfits = ONLY_OUTFITS.load(Relaxed);
    let Ok(mut u) = UI.lock() else { return };
    let Some(side) = u.as_mut() else { return };
    let whole = l::Code::from(crate::section_cam::view_index(crate::section_cam::View::Whole));
    let body_override = (body_key != 0).then_some(body_key);
    let jobs: Vec<l::Job> = ids
        .iter()
        .copied()
        .filter(|id| !cac_core::outfits::is_placeholder(*id) && (only_outfits || only.is_empty() || only.contains(id)))
        .map(|id| l::Job {
            item: id,
            pack: 0,
            view: whole,
            category: cac_core::outfits::CATEGORY.to_string(),
            variation: None,
            gender: 0,
            body_override,
        })
        .collect();
    let added = side.driver.queue.replace_outfits(jobs);
    if let Some(c) = cc::installed() {
        let retake = RETAKE.get().map_or(&[][..], |v| v.as_slice());
        let retake_outfits = !retake.is_empty() && l::skipped(cac_core::outfits::CATEGORY, retake);
        let since = RETAKE_SINCE.load(Relaxed);
        for k in c.keys().into_iter().filter(|k| ids.contains(&k.0) && (body_key == 0 || k.2 == body_key)) {
            if !retake_outfits || (since > 0 && c.row(k).is_some_and(|r| r.captured >= since)) {
                side.driver.queue.mark_done(k);
            }
        }
    }
    if added > 0 {
        crate::log(&format!("card_capture: {added} outfit cards joined the queue (body {body_key:016x})"));
    }
}

/// UI thread: whether this tick's input is the owner using the menu (keys, pad, buttons, wheel, typing, pointer moved).
pub fn owner_input(raw: &cac_ui::presenter::RawFrame) -> bool {
    if !ON.load(Relaxed) {
        return false;
    }
    let p = &raw.pointer;
    let f = oi::Frame {
        pos: p.pos,
        keys: raw.keys.len(),
        pad: raw.pad,
        compare_held: raw.compare_held,
        click: p.click || p.right_click || p.middle_click,
        button_down: p.left_down || p.right_down || p.middle_down,
        wheel: p.wheel != 0.0,
        typed: !p.typed.is_empty(),
    };
    let Ok(mut t) = OWNER_TRACK.lock() else { return false };
    let why = t.fired(&f);
    // 12-12 unattended runs ended photo sessions with owner_input and nobody there: name the field that fired
    if t.log_due(why.is_some(), now_ms()) {
        crate::log(&format!("card_capture: owner_input fired by {} pos={:?} keys={} pad={} compare={} click={} down={} wheel={} typed={}", why.unwrap_or("?"), f.pos, f.keys, f.pad, f.compare_held, f.click, f.button_down, f.wheel, f.typed));
    }
    why.is_some()
}

/// UI thread: the driver's section view instead of the owner's, while it captures.
/// The section view the driver wants (its view code's view index), None = the owner's.
pub fn view_override() -> Option<u8> {
    let v = VIEW.load(Relaxed);
    (v != u16::MAX).then_some(l::code_view(v))
}

/// The side the driver wants the section seen from (`l::code_facing`), None = the owner's.
pub fn facing_override() -> Option<f32> {
    let v = VIEW.load(Relaxed);
    (v != u16::MAX).then(|| l::code_facing(v) + f32::from_bits(FACING_TURN.load(Relaxed)))
}

/// Diagnostic turn added to every capture side, radians (`card_capture_facing_turn_deg`, default 0; 12-13: are the
/// blank arm tattoo cards shot from the wrong side?). Never set for real captures.
static FACING_TURN: AtomicU32 = AtomicU32::new(0);

static LAST_OWNER_VIEW: AtomicU8 = AtomicU8::new(255);

/// UI thread: whether the menu should hear of a section change. With capturing off this is exactly "the wanted view
/// changed" (`changed`); with it on, only the owner's own section changes count, never the capture's camera moves.
pub fn section_changed_for_menu(owner_view: u8, changed: bool) -> bool {
    let owner_changed = LAST_OWNER_VIEW.swap(owner_view, Relaxed) != owner_view;
    if ON.load(Relaxed) {
        owner_changed
    } else {
        changed
    }
}

/// UI thread, once per tick after the menu handled its input: one driver step.
/// How soon after the owner's own input a new hover counts as theirs (ms).
const HOVER_INPUT_MS: u64 = 1_000;

static OWNER_INPUT_AT: AtomicU64 = AtomicU64::new(0);

pub fn ui_tick(menu_open: bool, owner_input: bool) {
    // on the player in the salon the game's nail camera stands in for the open menu (no studio view is opened)
    let menu_open = menu_open || crate::card_player::camera_on();
    // menu closed: the pointer place goes stale (the menu/game warps the cursor to the window centre on open)
    if !menu_open {
        if let Ok(mut t) = OWNER_TRACK.lock() {
            t.menu_closed();
        }
    }
    if !ON.load(Relaxed) {
        crate::probe_logic::CAPTURE_UPDO.store(false, Relaxed);
        crate::probe_logic::CAPTURE_SHIRTLESS.store(false, Relaxed);
        // Live browsing with card_capture = off still needs bone-aimed tattoo cameras from MENU_AIM / MENU_AIM_OVERRIDE.
        let menu_aim = if menu_open { crate::section_cam::MENU_AIM.load(Relaxed) } else { 0 };
        let menu_ovr = if menu_open { crate::section_cam::MENU_AIM_OVERRIDE.load(Relaxed) } else { 0 };
        crate::section_cam::AIM.store(menu_aim, Relaxed);
        crate::section_cam::AIM_OVERRIDE.store(menu_ovr, Relaxed);
        return;
    }
    if menu_open && TARGET_PARTNER.swap(false, Relaxed) {
        crate::target::ask(crate::target::Kind::Partner);
    }
    // latched before the lock: a tick that loses the try_lock must not drop the owner's one-shot input
    if owner_input {
        OWNER_INPUT_AT.store(now_ms(), Relaxed);
    }
    let Ok(mut g) = UI.try_lock() else { return };
    let Some(u) = g.as_mut() else { return };
    let now = now_ms();
    let latched = OWNER_INPUT_AT.load(Relaxed);
    if latched > u.input_at {
        u.input_at = latched;
    }
    let mut owner = owner_input;
    let cur = TAKEOVER_PICK.load(Relaxed);
    if cur != u.last_seen {
        // a hover or keep went to the takeover: the owner's, and it goes ahead of the background fill. Only when the
        // owner just touched something: a card moving under a resting pointer is no hover (12-17 unattended run:
        // each one ended the photo session).
        owner = now.saturating_sub(u.input_at) <= HOVER_INPUT_MS;
        u.last_seen = cur;
        if let Some((_, item)) = crate::probe_logic::unpack_pick(cur) {
            cc::note_hovered(item);
        }
    }
    if let Some(ft) = crate::probe_logic::FIT_TABLE.get() {
        if ft.version() != u.fit_version {
            u.fit_version = ft.version();
            let fur = crate::characters::fur_list();
            let cat = CATALOG.get();
            u.refused = ft
                .refused()
                .into_iter()
                .filter(|id| {
                    let is_makeup = cat.and_then(|c| c.get(*id)).is_some_and(|it| {
                        matches!(
                            it.category.as_str(),
                            "Lipstick" | "Eyeshadow" | "Eyeliner" | "Blush" | "Brows" | "Lashes" | "Makeup" | "Fingernails" | "Toenails" | "Nails"
                        )
                    });
                    !is_makeup && fur.binary_search(id).is_err() && cac_core::mat_override::preset_of(*id).is_none()
                })
                .collect();
        }
    }
    // Pre-warm pack-2571/3850 fur items once while capturing so pack-only fur pieces & presets are resident before Pick.
    static FUR_CAP_WARMED: AtomicBool = AtomicBool::new(false);
    if menu_open && !FUR_CAP_WARMED.swap(true, Relaxed) {
        let mut items = crate::characters::fur_list();
        for p in cac_core::mat_override::SUIT_PRESETS {
            items.push(p.mask);
            items.extend_from_slice(p.zone_items);
        }
        if !items.is_empty() {
            crate::pack_hold::note_warm(items);
        }
    }
    let snap = match TK_SNAP.try_lock() {
        Ok(g) => *g,
        Err(_) => return,
    };
    let fresh = now.saturating_sub(snap.beat) <= TK_FRESH_MS;
    let st = snap.state;
    let (kind, item) = ((st >> 32) as u32, st as u32);
    let copy_id = snap.copy;
    let on_mandy = copy_id != 0 && snap.parlor_copy == copy_id;
    // the parlor plan (Mandy's refused tattoos, or the whole block, on the clean Lucia copy): their own group
    let (pv, plan) = crate::parlor::plan_snapshot();
    let pkey = (pv, crate::parlor::FAILED.load(Relaxed));
    if let (Some(plan), true) = (plan, u.parlor_plan != Some(pkey)) {
        u.parlor_plan = Some(pkey);
        let n = match &plan {
            crate::parlor_logic::Plan::AllLucia { .. } => u.driver.queue.retag(&|j| l::parlor_code(j.view, true)),
            crate::parlor_logic::Plan::Mandy { refused } => u.driver.queue.retag(&|j| l::parlor_code(j.view, refused.contains(&j.item))),
        };
        crate::log(&format!("card_capture: parlor plan applied to the tattoo cards ({n} moved): {plan:?}"));
    }
    let on_player = crate::card_player::target_on();
    let salon = crate::probe_logic::SALON_CAPTURE.load(Relaxed) || on_player;
    let mut copy_ok = fresh && kind != 3 && copy_id != 0 && (salon || crate::preview_copy::COPY_PED.load(Acquire) != 0) && !crate::model_swap::BUSY.load(Relaxed);
    let body = if on_player && snap.body == 0 { crate::coll_dress::PLAYER_MODEL.load(Relaxed) } else { snap.body };
    let mut copy_id = copy_id;
    let mut tk = l::Tk {
        state: match kind {
            1 => l::TkState::Requesting(item),
            2 => l::TkState::Showing(item),
            _ => l::TkState::Idle,
        },
        since: snap.since,
        shown: snap.shown,
        worn: match snap.worn {
            1 => Some(false),
            2 => Some(true),
            _ => None,
        },
    };
    let mut failed: Vec<u32> = TK_FAILED.try_lock().map(|mut f| std::mem::take(&mut *f)).unwrap_or_default();
    if on_player {
        // the player is the stand-in: its worn nails replace the takeover's state (card_player.rs)
        let (v, gave_up) = u.player.step(now);
        copy_id = 1;
        copy_ok = crate::card_player::camera_on() && !crate::model_swap::BUSY.load(Relaxed);
        failed.extend(gave_up);
        tk = l::Tk {
            state: match v.kind {
                1 => l::TkState::Requesting(v.item),
                2 => l::TkState::Showing(v.item),
                _ => l::TkState::Idle,
            },
            since: v.since,
            shown: v.since,
            worn: (v.kind == 2).then_some(true),
        };
    }
    let grab = RESULTS.try_lock().ok().and_then(|mut r| if r.is_empty() { None } else { Some(r.remove(0)) });
    let demand = cc::demand_snapshot();
    let refused = &u.refused;
    // the tattoo block waits while the Mandy parlor copy is wanted and not decided (coming, or its fit check runs)
    let parlor_wait = crate::parlor::pending_capture();
    // Lock UNWEARABLE once per tick instead of per item (queue scans thousands of items at 120 Hz).
    let actions = {
        let mut unw_guard = crate::unwearable::UNWEARABLE.try_lock().ok();
        let unw_set = unw_guard.as_mut().map(|g| {
            g.get_or_insert_with(|| {
                let s = match crate::read_beside(crate::unwearable::FILE, 1024 * 1024) {
                    Some(Ok(t)) => crate::unwearable::parse(&t),
                    _ => HashSet::new(),
                };
                if !s.is_empty() {
                    crate::log(&format!("card_capture: {} items skipped as unwearable ({})", crate::unwearable::FILE, s.len()));
                }
                s
            })
        });
        let is_unw = |i: u32| unw_set.as_deref().is_some_and(|s| s.contains(&(i, body)));
        // the parlor copy is made only while tattoo cards are left to take (never for live browsing alone)
        let never = |i: u32| refused.contains(&i) || is_unw(i);
        crate::parlor::CAPTURE_WANTS.store(body != 0 && u.driver.queue.tattoos_left(body, l::capture_gender(crate::probe_logic::body_of_model(body)), &never), Relaxed);
        let skip = |i: u32| refused.contains(&i) || is_unw(i) || (parlor_wait && crate::parlor::is_tattoo(i));
        let inputs = l::Inputs {
            now,
            menu_open,
            owner_active: owner,
            copy: copy_ok.then_some(copy_id),
            body: (body != 0).then_some(body),
            gender: l::capture_gender(crate::probe_logic::body_of_model(body)),
            section_active: if on_player { crate::card_player::camera_on() } else { salon || crate::section_cam::active() },
            cam_still_since: if salon { Some(10_000) } else { crate::section_cam::still_ms().map(|ms| now.saturating_sub(ms)) },
            tk,
            failed: &failed,
            grab,
            visible: &demand.visible,
            strip: &demand.strip,
            skip: &skip,
            // the nail or standing stillness pose holds (or neither was asked for): anim_play's machine says playing, or play
            // was called unconfirmed / failed (never stalls capture if a dict is unavailable)
            pose_ready: salon
                || (!crate::anim_play::NAILS_CAPTURE.load(Relaxed) && !crate::anim_play::CAPTURE_STILL.load(Relaxed))
                || matches!(cac_core::anims::lock().status, cac_core::anims::Status::Playing | cac_core::anims::Status::Unconfirmed | cac_core::anims::Status::Failed(_)),
        };
        // the photo session (photo_spot.rs) and mesh_patch index readiness: wait until both are ready
        let hold = crate::photo_spot::hold().or_else(|| (!crate::mesh_patch::ready()).then_some("mesh_patch_loading"));
        u.driver.set_hold(hold);
        u.driver.step(&inputs)
    };
    crate::photo_spot::ui_side(u.driver.waits_for_hold() || u.driver.capturing(), owner);
    // the world freeze holds time and weather while this is true (world_freeze.rs, script thread)
    crate::world_freeze::CAPTURING.store(u.driver.capturing(), Relaxed);
    crate::section_cam::CAPTURE_CENTRED.store(u.driver.capturing() || u.driver.waits_for_hold(), Relaxed);
    // the tattoo block: the copy in parlor mode while the driver's view code says so (base and every tattoo card)
    crate::probe_logic::PARLOR_CAPTURE.store(u.driver.view_override().is_some_and(|v| v & l::PARLOR_BIT != 0), Relaxed);
    crate::probe_logic::CAPTURE_UPDO.store(u.driver.view_override().is_some_and(l::code_needs_updo), Relaxed);
    crate::probe_logic::CAPTURE_SHIRTLESS.store(u.driver.view_override().is_some_and(l::code_needs_shirtless), Relaxed);
    // a group of tattoos Mandy cannot show: on the clean Lucia copy
    crate::parlor::CAPTURE_ON_LUCIA.store(u.driver.view_override().is_some_and(|v| v & l::LUCIA_BIT != 0), Relaxed);
    // a tattoo's aim bone & parlor azimuth/dist override for the section camera, 0 = the view's own framing
    let (aim, ovr) = match u.driver.view_override() {
        Some(v) => {
            let turn = f32::from_bits(FACING_TURN.load(Relaxed));
            (l::code_aim_word(v), code_override_word(v, turn))
        }
        None => (crate::section_cam::MENU_AIM.load(Relaxed), crate::section_cam::MENU_AIM_OVERRIDE.load(Relaxed)),
    };
    crate::section_cam::AIM.store(aim, Relaxed);
    crate::section_cam::AIM_OVERRIDE.store(ovr, Relaxed);
    // the Nails block: the copy holds the nail pose (anim_play) while the driver's view code says so;
    // all other capture views hold the still standing pose (Mirror Tall) so the model never sways between cards
    let nails_capture = !salon && u.driver.view_override().is_some_and(|v| v & l::NAILS_BIT != 0);
    crate::anim_play::NAILS_CAPTURE.store(nails_capture, Relaxed);
    crate::anim_play::CAPTURE_STILL.store(!salon && u.driver.capturing() && !nails_capture, Relaxed);
    for a in actions {
        match a {
            l::Action::Prefetch(_) if on_player => {}
            l::Action::Pick(item) if on_player => u.player.pick(item),
            l::Action::Clear { .. } if on_player => u.player.restore(),
            l::Action::Prefetch(item) => {
                crate::probe_logic::TAKEOVER_PREFETCH.store(item, Relaxed);
            }
            l::Action::Pick(item) => {
                crate::probe_logic::set_takeover_pick(item);
                u.last_seen = TAKEOVER_PICK.load(Relaxed);
                u.ours = u.last_seen;
            }
            l::Action::Clear { only_ours } => {
                // the takeover clears only if this is still its latest pick (seq 0 = no pick yet: it also ends the
                // takeover's own default cycle), so an owner pick that raced this is never undone
                let cur = TAKEOVER_PICK.load(Relaxed);
                let seq = crate::probe_logic::unpack_pick(cur).map_or(0, |(s, _)| s);
                if !only_ours || (u.ours != 0 && cur == u.ours) {
                    crate::probe_logic::push_takeover_cmd(crate::probe_logic::TakeoverCmd::ClearPick(seq));
                }
            }
            l::Action::View(v) => {
                VIEW.store(v.unwrap_or(u16::MAX), Relaxed);
                // Write WANT_VIEW, WANT_FACING, AIM, and AIM_OVERRIDE directly before hold(true) so the script
                // thread cannot race and lock onto the previous view's facing/aim.
                if let Some(code) = v {
                    let turn = f32::from_bits(FACING_TURN.load(Relaxed));
                    let facing = l::code_facing(code) + turn;
                    crate::section_cam::WANT_VIEW.store(l::code_view(code), Relaxed);
                    crate::section_cam::WANT_FACING.store(facing.to_bits(), Relaxed);
                    crate::section_cam::AIM.store(l::code_aim_word(code), Relaxed);
                    crate::section_cam::AIM_OVERRIDE.store(code_override_word(code, turn), Relaxed);
                } else {
                    crate::section_cam::AIM.store(crate::section_cam::MENU_AIM.load(Relaxed), Relaxed);
                    crate::section_cam::AIM_OVERRIDE.store(crate::section_cam::MENU_AIM_OVERRIDE.load(Relaxed), Relaxed);
                }
                // while the driver captures, the framing stays where it is (the copy's idle sway moved the whole
                // picture in run 12); given back with the view
                crate::section_cam::hold(v.is_some());
            }
            l::Action::ResetOrbit => crate::section_cam::orbit_reset_refacing(),
            l::Action::Reaim => crate::section_cam::hold(true),
            l::Action::Grab(seq) => {
                let (side, fov) = if salon { (0.0, 14.0) } else { crate::section_cam::lens() };
                grab::request(seq, side, fov, salon);
            }
            l::Action::Save(mut c) => {
                // taken on Mandy: kept in Lucia's catalog (the player's body key), marked in the variation column
                if on_mandy {
                    c.job.variation = l::shown_on(c.job.variation.take(), "Mandy");
                }
                if let Ok(mut w) = WORK.lock() {
                    w.push_back(c);
                    WORK_CV.notify_one();
                }
            }
            l::Action::TimeScale(x) => crate::world_freeze::set_slow(x),
            l::Action::Log(s) => crate::log(&s),
            l::Action::Unwearable { item, body } => remember_unwearable(item, body),
        }
    }
}

pub fn is_on() -> bool {
    ON.load(Relaxed)
}

/// The catalog category of an item (None before the catalog is there or for an unknown id).
pub fn category_of(id: u32) -> Option<String> {
    CATALOG.get().and_then(|c| c.get(id)).map(|it| it.category.clone())
}

/// Game frame thread (takeover tick): what the takeover shows and on whom. `stand_in` = (ped, entity id, worn list).
pub fn takeover_seen(phase: &TPhase, stand_in: Option<(usize, u32, Option<&[u32]>)>, copy: usize, body: Option<u64>, parlor: bool) {
    if let Some(b) = body {
        if ON.load(Relaxed) || cc::body() == 0 {
            cc::set_body(b); // the browser shows the capture body while capturing; otherwise overlay tracks the edited target
        }
    }
    if !ON.load(Relaxed) {
        return;
    }
    let now = now_ms();
    let body_v = body.unwrap_or(0);
    let copy_id = match stand_in {
        Some((ped, ent, _)) if copy != 0 && ped == copy => ((ped as u64).rotate_left(20) ^ u64::from(ent)).max(1),
        _ => 0,
    };
    let parlor_copy = if parlor { copy_id } else { 0 };
    let (kind, item) = match phase {
        TPhase::Idle => (0u64, 0u32),
        TPhase::Requesting { item, .. } => (1, *item),
        TPhase::Showing { item, .. } => (2, *item),
        TPhase::Stopped(_) => (3, 0),
    };
    // anything that changes the picture restarts the settle time: state, item, the copy, what it wears
    let mut sig: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |v: u64| sig = (sig ^ v).wrapping_mul(0x0100_0000_01b3);
    mix(kind);
    mix(u64::from(item));
    mix(copy_id);
    let shown_sig = (kind << 56) ^ u64::from(item).rotate_left(24) ^ copy_id;
    let shown = if TK_SHOWN_SIG.swap(shown_sig, Relaxed) != shown_sig {
        TK_SHOWN.store(now, Relaxed);
        now
    } else {
        TK_SHOWN.load(Relaxed)
    };
    if let Some(w) = stand_in.and_then(|s| s.2) {
        for i in w {
            mix(u64::from(*i));
        }
    }
    let since = if TK_SIG.swap(sig, Relaxed) != sig {
        TK_SINCE.store(now, Relaxed);
        now
    } else {
        TK_SINCE.load(Relaxed)
    };
    // the capture guard: does the copy wear the shown item (the same readback as takeover_coll_worn)? A whole look
    // (outfit or extension preset) is no worn item and counts as worn.
    let worn = match (kind, stand_in.and_then(|s| s.2)) {
        (2, _) if crate::probe_logic::is_whole_look(item) => 2,
        (2, Some(w)) => {
            if w.contains(&item) || crate::add_items_logic::worn_has_skin_child(w, item) || crate::add_items_logic::worn_has_added_child(w, item) {
                2
            } else {
                1
            }
        }
        _ => 0,
    };
    if let Ok(mut g) = TK_SNAP.try_lock() {
        *g = TkSnapshot {
            beat: now,
            copy: copy_id,
            parlor_copy,
            body: body_v,
            state: (kind << 32) | u64::from(item),
            since,
            shown,
            worn,
        };
    }
}

/// Game frame thread: a takeover log event; a skipped or misfit item is reported to the driver at once.
pub fn takeover_event(ev: &str, kv: &[(&str, String)]) {
    if !ON.load(Relaxed) || !(ev == "takeover_skip" || ev == "takeover_misfit") {
        return;
    }
    let Some(item) = kv.iter().find(|(k, _)| *k == "item").and_then(|(_, v)| u32::from_str_radix(v, 16).ok()) else { return };
    if let Ok(mut f) = TK_FAILED.try_lock() {
        if f.len() < 32 {
            f.push(item);
        }
    }
}

const RGBA8: u32 = 28;

fn shrink_fmt(seq: u32, fmt: u32, crop: [u32; 4], px: Option<Vec<u8>>) -> l::Grab {
    let (w, h) = (crop[2], crop[3]);
    // RGBA8 needs no conversion (skips a 4.7 MB copy); the alpha is made opaque on the kept full picture
    let full = px.and_then(|px| if fmt == RGBA8 { Some(px) } else { l::to_rgba(fmt, w, h, &px) }).map(|mut px| {
        for p in px.chunks_exact_mut(4) {
            p[3] = 255;
        }
        px
    });
    let small = |dw: u32, dh: u32| full.as_ref().and_then(|px| l::downscale(px, w, h, dw, dh)).map(|px| l::Small { w: dw, h: dh, px });
    let (img, hd) = (small(l::CARD_W, l::CARD_H), small(l::HD_W, l::HD_H));
    let full = full.filter(|_| w > 0 && h > 0).map(|px| Arc::new(l::Small { w, h, px }));
    l::Grab { seq, img, crop, fmt, hd, full }
}

/// Folder the full-size pictures go to (`full` inside the capture folder); set once capture is on.
static FULL_DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// An opaque RGB PNG of `rgba` (alpha dropped), fast deflate: the worker writes one per saved card.
fn png_rgb(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    fn crc(data: &[u8]) -> u32 {
        let mut c = !0u32;
        for &b in data {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let c = crc(&out[start..]);
        out.extend_from_slice(&c.to_be_bytes());
    }
    let mut raw = Vec::with_capacity((w as usize * 3 + 1) * h as usize);
    for row in rgba.chunks_exact(w as usize * 4) {
        raw.push(0);
        for p in row.chunks_exact(4) {
            raw.extend_from_slice(&p[..3]);
        }
    }
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &miniz_oxide::deflate::compress_to_vec_zlib(&raw, 3));
    chunk(&mut out, b"IEND", &[]);
    out
}

fn save_full(item: u32, body: u64, full: &l::Small) {
    let Some(dir) = FULL_DIR.get() else { return };
    let path = dir.join(format!("{item:08x}-{body:016x}.png"));
    if let Err(e) = std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&path, png_rgb(full.w, full.h, &full.px))) {
        crate::log(&format!("card_capture: {item:08x} full picture not written ({e})"));
    }
}

fn save(store: &mut cc::Store, cache: &cc::CaptureCache, c: l::Capture) {
    let captured = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let n = cc::NewCapture {
        item: c.job.item,
        pack: c.job.pack,
        body: c.body,
        view: l::view_token(c.job.view).to_string(),
        variation: c.job.variation.clone(),
        crop: c.crop,
        fmt: c.fmt,
        qc: c.qc.map_or(cc::Qc::Ok, |q| cc::Qc::Suspect(q.to_string())),
        captured,
        w: c.img.w,
        h: c.img.h,
        rgba: c.img.px,
    };
    if let Some(f) = &c.full {
        save_full(c.job.item, c.body, f);
    }
    match store.put(n) {
        Ok((row, _fresh)) => cache.insert(row),
        Err(e) => crate::log(&format!("card_capture: {:08x} not stored: {e}", c.job.item)),
    }
}

unsafe extern "C" fn wake_worker_ffi(_user: usize) {
    let _ = std::panic::catch_unwind(wake_worker);
}

pub fn shutdown() {
    grab::set_notify(None);
    WORK_CV.notify_all();
}

fn worker(mut store: cc::Store, cache: Arc<cc::CaptureCache>) {
    while !crate::stopping() {
        while let Some(g) = grab::take_ready() {
            let seq = g.seq;
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| shrink_fmt(g.seq, g.fmt, g.crop, g.px)))
                .unwrap_or(l::Grab { seq, img: None, crop: [0, 0, 1, 1], fmt: 0, hd: None, full: None });
            if let Ok(mut q) = RESULTS.lock() {
                if q.len() >= 4 {
                    q.remove(0);
                }
                q.push(r);
            }
        }
        if crate::stopping() {
            break;
        }
        let pending = {
            let Ok(mut q) = WORK.lock() else { return };
            if q.is_empty() && !grab::has_ready() {
                let Ok((g, _)) = WORK_CV.wait_timeout(q, Duration::from_millis(grab::POLL_MS)) else { return };
                q = g;
            }
            q.pop_front()
        };
        if let Some(c) = pending {
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| save(&mut store, &cache, c))).is_err() {
                crate::log("card_capture: storing a picture panicked; that picture is lost");
            }
        }
    }
}
