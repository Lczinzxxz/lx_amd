//! Garment-capture self-test probes, the game side (findings/BR-probe-build.md). Pure logic, formats and the hat machine
//! are in `probe_logic` (host-tested by dll/probe-pure). Everything here is OFF unless `probe_e0 = on` or `probe_hat = on`
//! is in villain-wear-render.txt: with both off `configure` returns before writing any file or starting any thread, and
//! the frame hook's only extra work is one atomic load (`active`).
//!
//! Runs on the frame hook thread (call site 0xB0BEE3, the thread that runs the game's frame body; findings/H, BL s1),
//! inside `guard::guarded`; each game call is guarded again by `live::LiveGame` / `lookup_call`. Memory is read only with
//! `mem::bytes` (ReadProcessMemory: an unreadable address is a failed read, never a fault).
//!
//! Files beside the DLL: `villain-wear-probe.log` (append, one `VWPROBE/1` line per event, written by a writer thread so the
//! frame thread never does file I/O for log lines), `villain-wear-probe-journal.txt` (E1 only, written atomically by a
//! temporary file and rename before the first game write and at every state change), the optional item list
//! (`probe_e0_items`, default `villain-wear-probe-items.txt`; the built-in list is used without it).

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[cfg(feature = "testkit")]
use cac_core::gate_signals::GateSignals;

use crate::live::{LiveGame, ProcMem, Wire};
use crate::wears::probe_calls;
use crate::probe_logic::*;
use crate::{guard, mem};

const LOG_FILE: &str = "villain-wear-probe.log";
/// Log lines per session; one notice when reached (the probes keep running, a restore is never skipped for it).
// 12-11: fast capture (~1.5 s/card) logs ~10 lines per card; 20k ran out within a batch. 200k lines is ~40 MB.
const MAX_LINES: usize = 200_000;
const VERSION: &str = "BR-probe-1";

pub(crate) static ON: AtomicBool = AtomicBool::new(false);
static STATE: Mutex<Option<Probe>> = Mutex::new(None);
static TX: OnceLock<Sender<String>> = OnceLock::new();
static SEQ: AtomicU64 = AtomicU64::new(0);
static LINES: AtomicUsize = AtomicUsize::new(0);
static FRAME: AtomicU64 = AtomicU64::new(0);
static START: OnceLock<Instant> = OnceLock::new();

/// Whether the frame hook should call `tick` (false unless a probe switch is on and its checks passed).
pub fn active() -> bool {
    ON.load(Relaxed)
}

pub(crate) fn now_ms() -> u64 {
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn timestamp() -> String {
    crate::local_timestamp()
}

/// Whether the probe log writer runs (else `emit` drops lines; recolor_test then writes to villain-wear.log).
pub(crate) fn log_running() -> bool {
    TX.get().is_some()
}

/// For other modules (preview_copy): the same as `emit`.
pub(crate) fn emit_ext(ev: &str, kv: &[(&str, String)]) {
    emit(ev, kv);
}

/// Whether `emit` would still send a line (the writer runs and the line budget is not spent). Callers whose detail
/// text costs a format ask this first (`emit_lazy`).
fn line_wanted(lines_so_far: usize, writer_running: bool) -> bool {
    writer_running && lines_so_far <= MAX_LINES
}

/// `emit_ext(&format!("{prefix}{what}"), [("detail", detail())])`, where neither string is built when the line would
/// be dropped (no writer, or the budget is spent).
pub(crate) fn emit_lazy(prefix: &str, what: &str, detail: impl FnOnce() -> String) {
    if !line_wanted(LINES.load(Relaxed), TX.get().is_some()) && !crate::capture::test_on() {
        return;
    }
    emit(&format!("{prefix}{what}"), &[("detail", detail())]);
}

/// Probe events that are a loading or dressing problem: also written to the main log, which is the file testers send
/// (owner 12-19: the log must show every loading issue with items, packs, fur strands and remeshed hairs).
const MAIN_LOG_EVENTS: &[&str] = &[
    "add_items_colourway_refused", "add_items_eye_refused", "add_items_fault", "add_items_refused",
    "add_items_skin_refused", "coll_own_refused", "coll_parlor_own_refused", "coll_timeout", "coll_var_no_default",
    "collection_apply_failed", "copy_not_wearing_item", "face_disabled", "face_hook_early", "fur_capture_write_failed", "hair_missing", "item_key_not_the_titles",
    "item_not_in_table", "item_not_worn", "mesh_patch_refused", "player_wear_aborted", "player_wear_blocked", "player_wear_busy",
    "player_wear_cancelled", "player_wear_failed", "player_wear_live_skipped",
    "player_wear_hairstyle_cleared_ingame", "player_wear_live_failed",
    "player_wear_refused", "takeover_addon_unshown", "takeover_apply_look_empty", "takeover_coll_failed",
    "takeover_cover_missing", "takeover_fault", "takeover_fault_detail", "takeover_fur_unshown", "takeover_hair_missing",
    "takeover_lost", "takeover_not_drawn_reverted", "takeover_off_failed", "takeover_preview_missing",
    "takeover_preview_refused_restore", "takeover_refused", "takeover_restore_failed", "takeover_shed_failed",
    "takeover_single_failed", "takeover_single_off_failed", "takeover_single_refused",
];
/// Distinct problem lines the main log takes per session.
const MAIN_LOG_MAX: usize = 300;
static MAIN_SAID: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());

/// The problem line `ev` gives the main log, if it is one: a listed event, or a worn-list readback with pieces missing.
fn main_log_line(ev: &str, kv: &[(&str, String)]) -> Option<String> {
    let missing = ev == "takeover_coll_worn" && kv.iter().any(|(k, v)| *k == "missing" && v != "0");
    if !missing && !MAIN_LOG_EVENTS.contains(&ev) {
        return None;
    }
    let mut line = format!("problem: {ev}");
    for (k, v) in kv {
        line.push_str(&format!(" {k}={v}"));
    }
    if line.len() > 400 {
        let mut cut = 400;
        while !line.is_char_boundary(cut) {
            cut -= 1;
        }
        line.truncate(cut);
        line.push_str("...");
    }
    Some(line)
}

/// Writes `ev` to the main log when it is a problem, each distinct line once a session.
fn mirror_problem(ev: &str, kv: &[(&str, String)]) {
    let Some(line) = main_log_line(ev, kv) else { return };
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    line.hash(&mut h);
    let key = h.finish();
    let Ok(mut said) = MAIN_SAID.lock() else { return };
    if said.contains(&key) || said.len() > MAIN_LOG_MAX {
        return;
    }
    said.push(key);
    let full = said.len() > MAIN_LOG_MAX;
    drop(said);
    crate::log(&line);
    if full {
        crate::log("problem: later problem lines not logged this session");
    }
}

/// One `VWPROBE/1` line to the writer thread (never blocks; dropped once the budget is spent). A problem event also
/// goes to the main log (`mirror_problem`).
pub(crate) fn emit(ev: &str, kv: &[(&str, String)]) {
    crate::capture::test_event(ev, kv);
    mirror_problem(ev, kv);
    let Some(tx) = TX.get() else { return };
    let n = LINES.fetch_add(1, Relaxed);
    if n > MAX_LINES {
        return;
    }
    let line = if n == MAX_LINES {
        format_line(SEQ.fetch_add(1, Relaxed), &timestamp(), now_ms(), FRAME.load(Relaxed), "log_limit", &[("lines", MAX_LINES.to_string())])
    } else {
        format_line(SEQ.fetch_add(1, Relaxed), &timestamp(), now_ms(), FRAME.load(Relaxed), ev, kv)
    };
    let _ = tx.send(line);
}

fn start_writer() -> bool {
    let (tx, rx) = channel::<String>();
    let spawned = std::thread::Builder::new().name("villain-wear-probe-log".into()).spawn(move || {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            while let Ok(first) = rx.recv() {
                let mut batch = vec![first];
                while let Ok(more) = rx.try_recv() {
                    batch.push(more);
                }
                crate::append_beside(LOG_FILE, &batch);
                std::thread::sleep(Duration::from_millis(100));
            }
        }));
    });
    spawned.is_ok() && TX.set(tx).is_ok()
}

pub(crate) fn yn(b: bool) -> String {
    if b { "yes" } else { "no" }.into()
}

#[cfg(feature = "testkit")]
pub(crate) fn fit_text(v: Option<bool>) -> String {
    match v {
        Some(true) => "yes".into(),
        Some(false) => "no".into(),
        None => "unknown".into(),
    }
}

/// The game's own lookup 0x65FB0(type, item), guarded. `Err` = it faulted (then it is not called again).
pub(crate) fn lookup_call(base: usize, mtype: u8, item: u32) -> Result<u64, guard::Fault> {
    // the prologue at this RVA was checked in `configure`; the routine only reads the per-type table
    guard::guarded(|| probe_calls::lookup(base, mtype, item))
}

pub(crate) struct Probe {
    pub(crate) base: usize,
    pub(crate) cfg: ProbeConfig,
    pub(crate) frame: u64,
    pub(crate) lookup_ok: bool,
    #[cfg(feature = "testkit")]
    pub(crate) signals: GateSignals,
    pub(crate) game: LiveGame,
    /// The read-only scene watcher (probe_scene), never finishes.
    scene: Option<Scene>,
    /// The wardrobe takeover (probe_takeover): dresses the stand-in the scene watcher finds, never the player.
    takeover: Option<Takeover>,
    /// The testkit's experiments (E0 rounds, hat machine, forced autosave, frame pictures).
    #[cfg(feature = "testkit")]
    pub(crate) exp: crate::testkit::probe_exp::Exp,
}

/// One same-model, non-player ped as last logged.
#[derive(Clone, PartialEq)]
struct Twin {
    ped: usize,
    pos: Option<[i32; 3]>,
    draw: bool,
    worn: Option<Vec<u32>>,
    /// Metres to the player when both positions were readable.
    dist_m: Option<f32>,
    /// Height above the player (m).
    dz_m: Option<f32>,
    /// When first seen it wore exactly the player's worn list (kept for the ped's life).
    born_copy: bool,
}

#[derive(Default)]
struct Scene {
    player_ped: usize,
    /// The takeover's last verdict, logged on change.
    verdict: Option<Result<usize, &'static str>>,
    next_ms: u64,
    beat_ms: u64,
    header_logged: bool,
    pool_refused: Option<&'static str>,
    player_worn: Option<Vec<u32>>,
    player_pos: Option<[i32; 3]>,
    twins: Vec<Twin>,
    flags_buf: Vec<u8>,
    cam: Vec<u8>,
    cam_ms: u64,
    studio_count: Option<u32>,
    studio_out: Option<u32>,
    studio_recs: Vec<[u32; 4]>,
    cap_ms: u64,
    ticks: u64,
}

/// Reads the config and, if a probe switch is on, checks everything that can be checked before the first frame.
/// Called once by the worker thread, before the frame hook is placed.
pub fn configure(base: usize, cfg_text: &str, frame_hook_on: bool) {
    let (cfg, warnings) = ProbeConfig::parse(cfg_text);
    // `add_items = off|dump|on` (default off): one card, a twin per body (findings/DP-add-items-build.md)
    let tools_log = crate::capture::configure_tools(base, cfg_text);
    crate::add_items::configure(cfg_text);
    // `pack_hold = on|off` (default on): pack-only items while their owner model is held (findings/DW-pack-hold-build.md)
    crate::pack_hold::configure(cfg_text);
    crate::portrait_refresh::configure(cfg_text);
    crate::grillz::configure(cfg_text);
    // `mesh_patch = on|off` (default on): in-memory mesh patch for cross-body retargeted geometry (findings/DZ-mesh-patch.md)
    crate::mesh_patch::configure(cfg_text);
    crate::preview_copy::ENABLED.store(cfg.preview_copy, std::sync::atomic::Ordering::Relaxed);
    crate::coll_dress::ENABLED.store(cfg.dress_collection, std::sync::atomic::Ordering::Relaxed);
    crate::probe_logic::SINGLE_DRESS.store(cfg.dress_single, std::sync::atomic::Ordering::Relaxed);
    crate::model_swap::ENABLED.store(cfg.model_swap, std::sync::atomic::Ordering::Relaxed);
    crate::noon::ENABLED.store(cfg.noon, std::sync::atomic::Ordering::Relaxed);
    crate::noon::configure(cfg_text);
    crate::section_cam::ENABLED.store(cfg.section_cam && cfg.preview_copy, std::sync::atomic::Ordering::Relaxed);
    // `body_shape = on|off` (default off): body sliders, findings/CJ-body-shape.integration.patch (needs VISE like preview_copy)
    crate::body_shape::ENABLED.store(cac_body_pure::parse_config(cfg_text), std::sync::atomic::Ordering::Relaxed);
    // `hair_hit = on|off` (default on): hair collides with the written body size (Modmee 0.41.1 hairhit.inc)
    crate::hair_hit::configure(cfg_text);
    // `face_sculpt = on|off` (default on): Face tab, bone sliders on a pose hook (findings/CZ-modmee-port.md; Modmee, KLVS and Z-ROX)
    let face_on = cac_body_pure::face::parse_config(cfg_text);
    crate::face_sculpt::ENABLED.store(face_on, std::sync::atomic::Ordering::Relaxed);
    if !face_on {
        cac_body_pure::face::lock().reason = "Turned off in villain-wear-render.txt (set face_sculpt = on).".to_string();
        crate::log("face_sculpt: off (face_sculpt = off in villain-wear-render.txt)");
    }
    // `hair_colour = on|off` (default on): Hair tab any colour, Modmee's colour sets (findings/DY-hair-colour.md; KLVS and Z-ROX)
    crate::hair_colour::configure(cfg_text);
    // `skin_tone = on|off` (default on): Body tab skin tone, Modmee's skin presets (KLVS and Z-ROX)
    crate::skin_tone::ENABLED.store(cac_body_pure::skin::parse_config(cfg_text), std::sync::atomic::Ordering::Relaxed);
    // `walk_style` and `body_presets` = on|off (default on): Body tab walking style and named body presets (Modmee 0.41.1)
    crate::walk_style::ENABLED.store(cac_body_pure::walk::parse_config(cfg_text), std::sync::atomic::Ordering::Relaxed);
    crate::body_presets::ENABLED.store(cac_body_pure::presets::parse_config(cfg_text), std::sync::atomic::Ordering::Relaxed);
    // `minimap_zoom = off|on|<meters>` (default 250): keeps the minimap zoomed out via HUD::SET_RADAR_ZOOM_TO_DISTANCE
    crate::minimap_zoom::configure(cfg_text);
    // `jiggle = on|off` (default on): breast / butt bounce on the same pose hook (Modmee jiggle.inc, KLVS and Z-ROX)
    crate::face_sculpt::JIGGLE_ON.store(cac_body_pure::jiggle::parse_config(cfg_text), std::sync::atomic::Ordering::Relaxed);
    // `anims_file`, `anim_unfreeze`: configured in `finish_startup_after_addons` once add-ons settle
    // so `unlock_extra_anims` reflects any external extension mod.
    #[cfg(feature = "testkit")]
    let exp_cfg = cfg.e0 || cfg.hat;
    #[cfg(not(feature = "testkit"))]
    let exp_cfg = false;
    if !exp_cfg && !cfg.scene && !tools_log {
        return; // nothing: no file, no thread, `active` stays false
    }
    let _ = START.get_or_init(Instant::now);
    let want_probe_log = cfg!(feature = "testkit")
        || exp_cfg
        || cfg.capture
        || cfg.force_save
        || tools_log
        || crate::wears_logic::parse_flag(cfg_text, "probe_log");
    let started = want_probe_log && crate::beside(LOG_FILE).is_some() && start_writer();
    if want_probe_log {
        crate::log(&format!(
            "probes: probe_e0 {}, probe_hat {}; lines in {LOG_FILE} ({})",
            if cfg.e0 { "ON (read-only)" } else { "off" },
            if cfg.hat { "ON (one hat on the player, restored)" } else { "off" },
            if started { "writer running" } else { "WRITER NOT STARTED, nothing will be logged" }
        ));
    }
    emit(
        "config",
        &[
            ("version", VERSION.into()),
            ("probe_e0", if cfg.e0 { "on" } else { "off" }.into()),
            ("probe_hat", if cfg.hat { "on" } else { "off" }.into()),
            ("frame_hook", if frame_hook_on { "on" } else { "off" }.into()),
            ("e0_every", cfg.e0_every.to_string()),
            ("e0_rounds", cfg.e0_rounds.to_string()),
            ("items_file", cfg.items_file.clone()),
            ("hat_item", cfg.hat_item.map_or("-".into(), hex32)),
            ("hat_pack", hex32(cfg.hat_pack)),
            ("hat_model", hex64(cfg.hat_model)),
            ("hat_alt_item", cfg.hat_alt_item.map_or("-".into(), hex32)),
            ("hat_alt_model", cfg.hat_alt_model.map_or("-".into(), hex64)),
            ("capture", if cfg.capture { "on" } else { "off" }.into()),
            ("scene", if cfg.scene { "on" } else { "off" }.into()),
            ("takeover", if cfg.takeover { "on" } else { "off" }.into()),
            ("settle_s", cfg.settle_s.to_string()),
            ("wait_s", cfg.wait_s.to_string()),
            ("resident_s", cfg.resident_s.to_string()),
            ("verify_s", cfg.verify_s.to_string()),
            ("hold", cfg.hold_s.map_or("forever".into(), |s| s.to_string())),
            ("grace_s", cfg.grace_s.to_string()),
            ("restore_wait_s", cfg.restore_wait_s.to_string()),
            ("request_flag", format!("0x{:x}", cfg.request_flag)),
            ("lod", format!("0x{:02x}", cfg.lod)),
            ("base", hex64(base as u64)),
        ],
    );
    for w in &warnings {
        emit("config_warning", &[("text", w.clone())]);
    }
    if !frame_hook_on {
        emit("refuse", &[("what", "all".into()), ("reason", "frame_hook_off".into())]);
        return;
    }

    let mut read = |rva: usize, out: &mut [u8]| mem::bytes(base + rva, out);
    let bad = prologue_mismatches(&mut read, true, false);
    let bad_force = prologue_mismatches(&mut read, true, true);
    let lookup_ok = !bad.contains(&"metaped_lookup_item");
    emit("prologues", &[("ok", yn(bad_force.is_empty())), ("mismatch", if bad_force.is_empty() { "-".into() } else { bad_force.join(",") })]);

    #[cfg(feature = "testkit")]
    let exp = crate::testkit::probe_exp::arm(&cfg, &bad, &bad_force);
    #[cfg(feature = "testkit")]
    let (hat_armed, exp_idle) = (exp.hat_armed(), exp.idle(&cfg));
    #[cfg(not(feature = "testkit"))]
    let (hat_armed, exp_idle) = (false, true);
    if exp_idle && !cfg.scene {
        emit("idle", &[("reason", "nothing_left_to_run".into())]);
        return;
    }
    let scene_on = cfg.scene;
    let mut takeover = None;
    if cfg.takeover {
        let refuse = if !cfg.scene {
            Some("probe_scene_off")
        } else if hat_armed {
            Some("probe_hat_on")
        } else if !bad.is_empty() {
            Some("prologue_mismatch")
        } else {
            None
        };
        match refuse {
            None => {
                emit("takeover_armed", &[("items", cfg.takeover_items.iter().map(|i| format!("{i:08x}")).collect::<Vec<_>>().join(",")), ("cycle_s", cfg.takeover_cycle_s.to_string()), ("radius_m", TAKEOVER_RADIUS_M.to_string())]);
                let mut t = Takeover::new(cfg.takeover_items.clone(), cfg.takeover_cycle_s, cfg.resident_s);
                t.set_catalog(Box::new(crate::catalog_category));
                t.set_hat_hair(Box::new(crate::has_hat_hair)); // villain-wear-styles.tsv (findings/CS-wear-styles.md)
                t.set_headwear_hair(Box::new(crate::headwear_hair_var));
                t.set_place(Box::new(crate::parlor::place_word)); // the Mandy parlor copy's bikini piece over a tattoo
                takeover = Some(t);
            }
            Some(r) => emit("refuse", &[("what", "takeover".into()), ("reason", r.into())]),
        }
    }
    let writes = hat_armed || takeover.is_some();
    let game = LiveGame::wired(Wire { base, ped: 0, ent: 0, mtype: 0, request_flag: cfg.request_flag, lod: cfg.lod, writes });
    let probe = Probe {
        base,
        cfg,
        frame: 0,
        lookup_ok,
        #[cfg(feature = "testkit")]
        signals: GateSignals::new(),
        game,
        scene: scene_on.then(Scene::default),
        takeover,
        #[cfg(feature = "testkit")]
        exp,
    };
    match STATE.lock() {
        Ok(mut s) => {
            *s = Some(probe);
            ON.store(true, Relaxed);
            emit("armed", &[("e0", yn(s.as_ref().is_some_and(Probe::e0_on))), ("hat", yn(s.as_ref().is_some_and(Probe::hat_on))), ("scene", yn(s.as_ref().is_some_and(|p| p.scene.is_some()))), ("takeover", yn(s.as_ref().is_some_and(|p| p.takeover.is_some())))]);
        }
        Err(_) => emit("refuse", &[("what", "all".into()), ("reason", "state_lock_poisoned".into())]),
    }
}

impl Probe {
    #[cfg(feature = "testkit")]
    pub(crate) fn scene_on(&self) -> bool {
        self.scene.is_some()
    }
    /// The E0 rounds or the hat machine run (testkit only).
    fn e0_on(&self) -> bool {
        #[cfg(feature = "testkit")]
        return self.exp.e0.is_some();
        #[cfg(not(feature = "testkit"))]
        false
    }
    fn hat_on(&self) -> bool {
        #[cfg(feature = "testkit")]
        return self.exp.hat.is_some();
        #[cfg(not(feature = "testkit"))]
        false
    }
}

/// The frame hook found `tick` faulting or panicking outside the per-call guards: the probes stop for the session.
pub fn faulted(fault: guard::Fault) {
    ON.store(false, Relaxed);
    emit("fault", &[("where", "tick".into()), ("code", hex32(fault.code)), ("at", hex64(fault.address as u64)), ("data", hex64(fault.data as u64)), ("probes", "stopped".into())]);
    crate::log(&format!("probes: FAULT {:#010x} at {:#x} in the probe tick; probes stopped for this session (see {LOG_FILE})", fault.code, fault.address));
}

/// Frames longer than this are logged as `hitch` (owner 12-13: seconds of lag after the menu closes).
const HITCH_MS: u128 = 70;

/// Frame hook thread: logs a frame that took longer than `HITCH_MS` since the one before.
fn hitch_frame() {
    if !log_running() && !crate::capture::test_on() {
        return;
    }
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    let now = std::time::Instant::now();
    let Ok(mut last) = LAST.try_lock() else { return };
    if let Some(prev) = last.replace(now) {
        let ms = now.duration_since(prev).as_millis();
        if ms > HITCH_MS {
            emit("hitch", &[("frame_ms", ms.to_string()), ("menu", crate::input::hooks::studio_open().to_string())]);
        }
    }
}

/// One frame (frame hook thread). Never waits for a lock: a busy state skips the frame.
pub fn tick() {
    hitch_frame();
    let Ok(mut guard) = STATE.try_lock() else {
        return;
    };
    let Some(p) = guard.as_mut() else { return };
    p.frame += 1;
    FRAME.store(p.frame, Relaxed);
    #[cfg(feature = "testkit")]
    crate::testkit::probe_exp::frame(p);
    let scene_tick = p.scene.is_some() && scene_frame(p);
    if p.takeover.is_some() && p.scene.is_some() && !crate::vise_link::save_loading(p.base) {
        let now = now_ms();
        let fast = !scene_tick
            && takeover_fast_due(
                crate::preview_copy::WANT.load(Relaxed),
                p.takeover.as_ref().is_some_and(|t| t.collection()),
                now,
                TAKEOVER_LAST_MS.load(Relaxed),
            );
        if scene_tick || fast {
            TAKEOVER_LAST_MS.store(now, Relaxed);
            takeover_frame(p, scene_tick);
        }
    }
    #[cfg(feature = "testkit")]
    let exp_over = crate::testkit::probe_exp::over(p);
    #[cfg(not(feature = "testkit"))]
    let exp_over = true;
    if exp_over && p.scene.is_none() {
        emit("finished", &[("frames", p.frame.to_string())]);
        ON.store(false, Relaxed);
    }
}

/// The DLL's frame hook attempt, also in the probe log (the DLL log has the same text): `ev=frame_hook result=placed|not_placed|gave_up|site_never_ready`.
pub fn hook_result(result: &str, detail: &str) {
    // `emit` writes only when the probe writer is running (a probe switch is on), else nothing
    emit("frame_hook", &[("result", result.to_string()), ("detail", detail.to_string())]);
}

// ------------------------------------------------------------------------------------------------ scene watcher (BW, BV-E0)

/// Every this many ms: player, same-model peds, studio records. The camera block at most once per `CAM_EVERY_MS`.
const SCENE_EVERY_MS: u64 = 500;
const CAM_EVERY_MS: u64 = 1_000;
const SCENE_BEAT_MS: u64 = 10_000;
/// Same-model peds farther than this from the player are not logged (shop stand-ins are about 1.3 m away).
const TWIN_RADIUS_M: f32 = 30.0;
/// Frame pictures on scene changes (probe_capture): at most one per this many ms.
const SCENE_CAP_MS: u64 = 2_000;

fn pos_of(ped: usize) -> Option<[f32; 3]> {
    let mut raw = [0u8; 16];
    mem::bytes(ped + ENT_POS, &mut raw).then(|| unpack_sector_pos(&raw)).filter(|v| v.iter().all(|x| x.is_finite()))
}

fn dm(v: [f32; 3]) -> [i32; 3] {
    // decimetres: small enough to see a 1.3 m offset, coarse enough that idle sway does not spam
    [(v[0] * 10.0) as i32, (v[1] * 10.0) as i32, (v[2] * 10.0) as i32]
}

fn pos_text(v: Option<[i32; 3]>) -> String {
    v.map_or("-".into(), |p| format!("{:.1},{:.1},{:.1}", p[0] as f32 / 10.0, p[1] as f32 / 10.0, p[2] as f32 / 10.0))
}

fn worn_text(w: &Option<Vec<u32>>) -> String {
    w.as_ref().map_or("unreadable".into(), |v| v.iter().map(|i| format!("{i:08x}")).collect::<Vec<_>>().join(","))
}

/// Read-only: ReadProcessMemory reads only, no game call, no write.
fn scene_frame(p: &mut Probe) -> bool {
    let ms = now_ms();
    let base = p.base;
    let cap_on = p.cfg.capture;
    let diag_on = log_running() || cap_on || crate::capture::test_on();
    let Some(sc) = p.scene.as_mut() else { return false };
    if ms < sc.next_ms {
        return false;
    }
    sc.next_ms = ms + SCENE_EVERY_MS;
    sc.ticks += 1;
    let mut want_cap: Option<&'static str> = None;

    // the player
    let pr = read_player(&ProcMem, base);
    sc.player_ped = pr.ped;
    // any played model, not only the two leads: consult known catalog body before mtype fallback so female NPCs
    // without a lead marker piece (e.g. sugarbaby casual) are not misclassified as Male.
    if let Some(b) = pr
        .model_key
        .map(body_of_model)
        .filter(|b| *b != 0)
        .or_else(|| {
            pr.model_key.and_then(crate::overlay::body_of_key).map(|g| match g {
                cac_core::Gender::Male => 1,
                cac_core::Gender::Female => 2,
                cac_core::Gender::Any => 0,
            })
        })
        .filter(|b| *b != 0)
        .or_else(|| pr.mtype.map(body_of_mtype))
    {
        PLAYER_BODY.store(b, Relaxed);
    }
    let ppos = (pr.ped != 0).then(|| pos_of(pr.ped)).flatten();
    let pworn = pr.meta.and_then(|m| read_worn(&ProcMem, m).ok()).map(|(w, _)| items_of(&w));
    let ppos_dm = ppos.map(dm);
    if pworn != sc.player_worn {
        if diag_on {
            emit("scene_player_worn", &[("ped", hex64(pr.ped as u64)), ("model", opt_hex(pr.model_key)), ("worn", worn_text(&pworn)), ("before", worn_text(&sc.player_worn))]);
        }
        sc.player_worn = pworn;
        want_cap = Some("player_worn");
    }
    let moved = match (ppos_dm, sc.player_pos) {
        (Some(a), Some(b)) => (0..3).any(|i| (a[i] - b[i]).abs() >= 5),
        (a, b) => a != b,
    };
    if moved {
        sc.player_pos = ppos_dm;
    }

    // same-model peds in the pool
    let mut twins = Vec::new();
    if sc.pool_refused.is_none() {
        let mut raw = [0u8; 0x38];
        let header = mem::u64(base + PED_POOL_PTR).and_then(plausible).filter(|pool| mem::bytes(*pool, &mut raw));
        if !sc.header_logged {
            sc.header_logged = true;
            if diag_on {
                emit("scene_pool_header", &[("pool", opt_hex(header.map(|x| x as u64))), ("raw", hex_bytes(&raw))]);
            }
        }
        match (header, pool_header(&raw)) {
            (None, _) => sc.pool_refused = Some("pool_ptr_unreadable"),
            (_, None) => sc.pool_refused = Some("header_implausible"),
            (Some(_), Some(h)) => {
                let need = h.count as usize * 4;
                if sc.flags_buf.len() != need {
                    sc.flags_buf.resize(need, 0);
                }
                if mem::bytes(h.flags, &mut sc.flags_buf) {
                    for i in 0..h.count as usize {
                        let fl = u32::from_le_bytes(sc.flags_buf[i * 4..i * 4 + 4].try_into().unwrap());
                        if !slot_live(fl, h.mask) {
                            continue;
                        }
                        let ped = h.storage + i * h.elem as usize;
                        if ped == pr.ped {
                            continue;
                        }
                        let key = mem::u64(ped + PED_RECORD).and_then(plausible).and_then(|r| mem::u64(r + REC_MODEL_KEY));
                        if key.is_none() || key != pr.model_key {
                            continue;
                        }
                        let pos = pos_of(ped);
                        if let (Some(a), Some(b)) = (pos, ppos) {
                            if distance(a, b) > TWIN_RADIUS_M {
                                continue;
                            }
                        }
                        let tr = read_ped(&ProcMem, base, ped);
                        let worn = tr.meta.and_then(|m| read_worn(&ProcMem, m).ok()).map(|(w, _)| items_of(&w));
                        let dist_m = pos.zip(ppos).map(|(a, b)| distance(a, b));
                        let dz_m = pos.zip(ppos).map(|(a, b)| a[2] - b[2]);
                        // our own preview copy (the CPed* preview_copy published) is the stand-in whatever it wears:
                        // owner 12-12, played as Jason from a save, the copy was born in Jason's base 37 pieces while
                        // the player wore 97, so the worn-list match refused it (fur, hats, clothing all dead)
                        let ours = ped == crate::preview_copy::COPY_PED.load(std::sync::atomic::Ordering::Acquire);
                        let born_copy = ours
                            || match sc.twins.iter().find(|o| o.ped == ped) {
                                Some(o) => o.born_copy,
                                None => same_worn(&worn, &sc.player_worn),
                            };
                        twins.push(Twin { ped, pos: pos.map(dm), draw: tr.draw.is_some_and(|d| d != 0), worn, dist_m, dz_m, born_copy });
                    }
                } else {
                    sc.pool_refused = Some("flags_unreadable");
                }
            }
        }
        if let Some(r) = sc.pool_refused {
            emit("scene_pool_refused", &[("reason", r.into())]);
        }
    }
    let changed_set = twins.len() != sc.twins.len() || twins.iter().zip(&sc.twins).any(|(a, b)| a.ped != b.ped);
    if diag_on {
        for t in &twins {
            let old = sc.twins.iter().find(|o| o.ped == t.ped);
            let worn_changed = old.is_none_or(|o| o.worn != t.worn);
            let moved = old.is_none_or(|o| match (o.pos, t.pos) {
                (Some(a), Some(b)) => (0..3).any(|i| (a[i] - b[i]).abs() >= 5),
                (a, b) => a != b,
            });
            if worn_changed || moved || old.is_none_or(|o| o.draw != t.draw) {
                let dist = match (t.pos, ppos_dm) {
                    (Some(a), Some(b)) => format!("{:.2}", distance(a.map(|x| x as f32 / 10.0), b.map(|x| x as f32 / 10.0))),
                    _ => "-".into(),
                };
                emit(
                    "scene_twin",
                    &[("ped", hex64(t.ped as u64)), ("new", yn(old.is_none())), ("born_copy", yn(t.born_copy)), ("dz_m", t.dz_m.map_or("-".into(), |z| format!("{z:.2}"))), ("pos", pos_text(t.pos)), ("player_pos", pos_text(ppos_dm)), ("dist_m", dist), ("draw", yn(t.draw)), ("worn_changed", yn(worn_changed && old.is_some())), ("worn", worn_text(&t.worn))],
                );
                if worn_changed && old.is_some() {
                    want_cap = want_cap.or(Some("twin_worn"));
                }
            }
        }
        for o in sc.twins.iter().filter(|o| !twins.iter().any(|t| t.ped == o.ped)) {
            emit("scene_twin_gone", &[("ped", hex64(o.ped as u64))]);
        }
        if changed_set {
            emit("scene_twins", &[("count", twins.len().to_string()), ("player", hex64(pr.ped as u64)), ("player_pos", pos_text(ppos_dm))]);
            want_cap = want_cap.or(Some("twin_set"));
        }
    }
    sc.twins = twins;

    // the final camera block, raw (diagnostic probe log / capture only)
    if diag_on && ms >= sc.cam_ms {
        let mut cam = vec![0u8; CAM_BYTES];
        if mem::bytes(base + CAM_FINAL, &mut cam) && cam != sc.cam {
            sc.cam_ms = ms + CAM_EVERY_MS;
            emit("scene_cam", &[("f32", floats_text(&cam))]);
            sc.cam = cam;
        }
    }

    // studio-shot globals and the first page of records (diagnostic probe log / capture only)
    if diag_on {
        let count = mem::u32(base + STUDIO_COUNT);
        let out = mem::u32(base + STUDIO_OUTPUT_COUNTER);
        let mut recs = Vec::new();
        if let Some(page) = mem::u64(base + STUDIO_PAGES).and_then(plausible) {
            let mut buf = vec![0u8; STUDIO_RECORD * STUDIO_PER_PAGE];
            if mem::bytes(page, &mut buf) {
                recs = buf.chunks_exact(STUDIO_RECORD).map(studio_fields).collect();
            }
        }
        if count != sc.studio_count || out != sc.studio_out || recs != sc.studio_recs {
            let rtext = recs.iter().enumerate().filter(|(_, r)| **r != [0; 4]).map(|(i, r)| format!("{i}:{:08x}/{:x}/{:08x}/{:08x}", r[0], r[1], r[2], r[3])).collect::<Vec<_>>().join(";");
            emit("scene_studio", &[("count", count.map_or("-".into(), |c| c.to_string())), ("output_counter", out.map_or("-".into(), |c| c.to_string())), ("records", if rtext.is_empty() { "none".into() } else { rtext })]);
            if out != sc.studio_out && sc.studio_out.is_some() {
                want_cap = Some("studio_output");
            }
            sc.studio_count = count;
            sc.studio_out = out;
            sc.studio_recs = recs;
        }

        if ms >= sc.beat_ms {
            sc.beat_ms = ms + SCENE_BEAT_MS;
            emit("scene_beat", &[("ticks", sc.ticks.to_string()), ("twins", sc.twins.len().to_string()), ("player_pos", pos_text(sc.player_pos)), ("pool", sc.pool_refused.unwrap_or("ok").into())]);
        }
    }
    let cap = want_cap.filter(|_| cap_on && ms >= sc.cap_ms);
    if cap.is_some() {
        sc.cap_ms = ms + SCENE_CAP_MS;
    }
    #[cfg(feature = "testkit")]
    if let Some(tag) = cap {
        crate::testkit::probe_exp::capture_now(p, tag);
    }
    #[cfg(not(feature = "testkit"))]
    let _ = cap;
    true
}

/// The takeover's way to the preview copy's script (`coll_dress`): whole-outfit dressing, only for the preview copy.
struct CollLink<'a> {
    copy: usize,
    base: usize,
    cats: &'a [(u32, u32)],
}

impl DressLink for CollLink<'_> {
    fn ready(&mut self, ped: usize) -> Result<(), String> {
        if self.copy == 0 || ped != self.copy {
            return Err("not the preview copy".into());
        }
        crate::coll_dress::ready()
    }
    fn post(&mut self, seq: u32, ped: usize, look: &[u32]) {
        crate::coll_dress::post(seq, ped, look);
    }
    fn post_vars(&mut self, seq: u32, ped: usize, look: &[u32], vars: &[(u32, u32)]) {
        crate::coll_dress::post_vars(seq, ped, look, vars);
    }
    fn poll(&mut self, seq: u32) -> DressAnswer {
        crate::coll_dress::poll(seq)
    }
    /// The copy's script ran within the last second (preview_copy.rs).
    fn alive(&mut self) -> bool {
        crate::preview_copy::now_ms().saturating_sub(crate::preview_copy::OWNER_SEEN_MS.load(std::sync::atomic::Ordering::Relaxed)) < 1_000
    }
    fn prefetch(&mut self, ped: usize, look: &[u32], vars: &[(u32, u32)]) {
        if self.copy != 0 && ped == self.copy {
            crate::coll_dress::prefetch(ped, look, vars);
        }
    }
    fn load_pieces(&mut self, ped: usize, pairs: &[(u32, u32)]) -> u32 {
        if self.copy != 0 && ped == self.copy { crate::coll_dress::load_pieces(ped, pairs) } else { 0 }
    }
    fn pieces_loaded(&mut self, token: u32) -> Option<bool> {
        crate::coll_dress::pieces_loaded(token)
    }
    fn release_pieces(&mut self, token: u32) {
        crate::coll_dress::release_pieces(token);
    }
    fn dress_pairs(&mut self, look: &[u32], vars: &[(u32, u32)]) -> Option<Vec<(u32, u32)>> {
        crate::coll_dress::dress_pairs(look, vars)
    }
    /// A worn item's category from the worn lists (def+0x54); else the item record's (+0x54 of the 0x58-byte record the
    /// type table lookup finds, its +0x50 checked to be the item; INFERRED to be the same def layout, findings/B #15).
    fn category(&mut self, mtype: u8, item: u32) -> Option<u32> {
        if let Some((_, c)) = self.cats.iter().find(|(i, _)| *i == item) {
            return Some(*c);
        }
        match metaped_lookup(&ProcMem, self.base, mtype, item) {
            Ok(Lookup::Found(rec)) if ProcMem.u32(rec + DEF_ITEM) == Some(item) => ProcMem.u32(rec + DEF_CAT).filter(|c| *c != 0),
            _ => None,
        }
    }
}

/// When the takeover last stepped (scene tick or `TAKEOVER_FAST_MS` step).
static TAKEOVER_LAST_MS: AtomicU64 = AtomicU64::new(0);

/// The menu was open at the last takeover tick (the look book is dropped when it opens again).
static MENU_WAS_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The wardrobe takeover, once per scene tick: picks the one stand-in near the player from the watcher's list, reads it
/// again (same entity, same model as the player, not the player), points the adapter at it and steps the machine.
/// `scene_tick`: a full scene tick (false: a fast step between them, which leaves the "Fits my body" table alone).
fn takeover_frame(p: &mut Probe, scene_tick: bool) {
    let base = p.base;
    let ms = now_ms();
    if p.takeover.as_ref().is_none_or(|t| t.stopped()) {
        return;
    }
    let Some(sc) = p.scene.as_ref() else { return };
    let player_ped = sc.player_ped;
    let cands: Vec<Cand> = sc.twins.iter().map(|w| Cand { ped: w.ped, dist_m: w.dist_m, dz_m: w.dz_m, draw: w.draw, born_copy: w.born_copy }).collect();
    let verdict = stand_in_verdict(&cands);
    let pr = read_player(&ProcMem, base);
    // People's Pieces by the slots the people around wear them in (the playable METAPED_TABLES hold none of them, 12-13)
    if let Some(kv) = crate::people_slots::learn_tick(base) {
        emit("people_slots_learned", &kv);
    }
    if sc.verdict != Some(verdict) {
        emit("takeover_verdict", &[("target", match verdict { Ok(ped) => hex64(ped as u64), Err(_) => "-".into() }), ("refused", verdict.err().unwrap_or("-").into()), ("copies", cands.len().to_string())]);
        if let Some(sc) = p.scene.as_mut() {
            sc.verdict = Some(verdict);
        }
    }
    let Some(t) = p.takeover.as_mut() else { return };
    // the preview copy (menu open, anywhere) comes before any wardrobe copy; its base is the player's outfit
    let lucia_copy = crate::preview_copy::COPY_PED.load(std::sync::atomic::Ordering::Acquire);
    let player_slots = pr.meta.and_then(|m| read_worn(&ProcMem, m).ok()).map(|(w, _)| w);
    // the menu's target (owner 12-11, preview_copy / target.rs): the copy's base is the player's outfit, the other
    // lead's (read from their real ped) or, for a person, what it wears when first taken (None)
    use std::sync::atomic::Ordering::Acquire;
    let target_model = crate::preview_copy::TARGET_MODEL.load(Acquire);
    let base_slots = match crate::preview_copy::BASE_SRC.load(Acquire) {
        crate::preview_copy::BASE_OWN => None,
        crate::preview_copy::BASE_PED_PTR => {
            let bp = crate::preview_copy::BASE_PED.load(Acquire);
            (bp != 0).then(|| read_ped(&ProcMem, base, bp)).and_then(|r| r.meta).and_then(|m| read_worn(&ProcMem, m).ok()).map(|(w, _)| w)
        }
        _ => player_slots.clone(),
    };
    let base_worn = base_slots.as_ref().map(|w| {
        let mut items = items_of(w);
        if crate::preview_copy::BASE_SRC.load(Acquire) != crate::preview_copy::BASE_PED_PTR {
            crate::probe_logic::drop_taken_off(&mut items);
        }
        items
    });
    // the parlor copy (owner 12-11, option A: Mandy shows Lucia's tattoos while parlor mode is on): it stands in for the
    // preview copy this tick when `parlor::frame` chooses it; Keep, Undo and Wear stay on Lucia's look book
    let parlor_ped = crate::preview_copy::PARLOR_PED.load(Acquire);
    let lucia_rec = (lucia_copy != 0).then(|| read_ped(&ProcMem, base, lucia_copy));
    let lucia_mtype = lucia_rec.as_ref().and_then(|r| r.mtype);
    let parlor_pick = {
        let lookup_ok = &mut p.lookup_ok;
        let mut fit = |mtype: u8, item: u32| -> FitAnswer {
            if !*lookup_ok {
                return Ok(None);
            }
            let lookup_id = cac_core::addon::fit_anchor(item);
        match lookup_call(base, mtype, lookup_id) {
                Ok(v) => Ok(Some(v > 0x1_0000)),
                Err(f) => {
                    *lookup_ok = false;
                    emit("parlor_fault", &[("call", "metaped_lookup_item".into()), ("code", hex32(f.code)), ("at", hex64(f.address as u64))]);
                    Err(())
                }
            }
        };
        if lucia_copy != 0 {
            crate::parlor::frame(base, parlor_ped, lucia_mtype, t, scene_tick, &mut fit)
        } else {
            crate::parlor::IN_USE.store(false, std::sync::atomic::Ordering::Release);
            None
        }
    };
    let copy = parlor_pick.unwrap_or(lucia_copy);
    let is_parlor = parlor_pick.is_some();
    // each worn item's category (its slot), for a preview taking the place of the base item in its slot
    let mut cats: Vec<(u32, u32)> = player_slots.iter().flatten().chain(base_slots.iter().flatten()).map(|w| (w.item, w.cat)).collect();
    let verdict = if copy != 0 && copy != pr.ped { Ok(copy) } else { verdict };
    let base_of = |ped: usize| if ped == copy && !is_parlor { base_worn.clone() } else { None };
    let mut copy_slots: Option<Vec<(u32, u32)>> = None;
    let stand_in = verdict
        .ok()
        .filter(|ped| *ped != pr.ped && pr.ped == player_ped)
        // owner 12-12: a cap, then shades, flashed on at the game's mirror: with the preview copy on, only our own copy
        // (or the parlor stand-in) is ever dressed, never another ped of the player's model (the mirror's)
        .filter(|ped| !crate::preview_copy::ENABLED.load(std::sync::atomic::Ordering::Relaxed) || (copy != 0 && *ped == copy))
        .and_then(|ped| {
            let tmp;
            let r = if ped == lucia_copy {
                if let Some(lr) = lucia_rec.as_ref() {
                    lr
                } else {
                    tmp = read_ped(&ProcMem, base, ped);
                    &tmp
                }
            } else {
                tmp = read_ped(&ProcMem, base, ped);
                &tmp
            };
            // the preview copy may be another model than the player (the other lead, a person): the one it was made of
            let same_model = r.model_key.is_some()
                && (r.model_key == pr.model_key
                    || (ped == copy && !is_parlor && target_model != 0 && r.model_key == Some(target_model))
                    || (ped == copy && is_parlor && r.model_key == Some(crate::parlor_logic::MANDY_MODEL)));
            match (same_model, r.ent, r.mtype) {
                (true, Some(ent), Some(mtype)) => {
                    let slots = r.meta.and_then(|m| read_worn(&ProcMem, m).ok()).map(|(w, _)| w);
                    cats.extend(slots.iter().flatten().map(|w| (w.item, w.cat)));
                    if !is_parlor && ped == crate::preview_copy::COPY_PED.load(Acquire) {
                        copy_slots = Some(slots.iter().flatten().map(|w| (w.item, w.cat)).collect());
                    }
                    let worn = slots.as_ref().map(|w| items_of(w));
                    Some(StandIn { ped, ent, mtype, worn, base: base_of(ped) })
                }
                _ => None,
            }
        });
    // no stand-in: the adapter points at nothing, never at a ped that may be gone
    match stand_in.as_ref() {
        Some(s) => p.game.retarget(s.ped, s.ent, s.mtype),
        None => p.game.retarget(0, 0, 0),
    }
    let lookup_ok = &mut p.lookup_ok;
    let mut fit = |mtype: u8, item: u32| -> FitAnswer {
        if !*lookup_ok {
            return Ok(None);
        }
        let lookup_id = cac_core::addon::fit_anchor(item);
        match lookup_call(base, mtype, lookup_id) {
            Ok(v) => Ok(Some(v > 0x1_0000)),
            Err(f) => {
                *lookup_ok = false;
                emit("takeover_fault", &[("call", "metaped_lookup_item".into()), ("code", hex32(f.code)), ("at", hex64(f.address as u64))]);
                Err(())
            }
        }
    };
    // the menu's "Fits my body": the game's answer for the loaded body, a slice of the catalog per tick
    if let (true, Some(ft), Some(mt)) = (scene_tick, FIT_TABLE.get(), pr.mtype) {
        if !ft.step(mt, &mut fit) {
            emit("fit_table_stopped", &[("mtype", mt.to_string())]);
        }
    }
    let mut shown = false;
    let mut log = |ev: &str, kv: &[(&str, String)]| {
        shown |= ev == "takeover_shown";
        crate::capture::takeover_event(ev, kv);
        emit(ev, kv);
    };
    // the default cycle uses only the loaded body's items
    if p.cfg.takeover_items == DEFAULT_TAKEOVER_ITEMS {
        match pr.model_key.map(body_of_model) {
            Some(1) => t.use_items(DEFAULT_TAKEOVER_ITEMS_JASON),
            Some(2) => t.use_items(DEFAULT_TAKEOVER_ITEMS_LUCIA),
            _ => {}
        }
    }
    // the per-character look book (Jason / Lucia edit swap): its key for this stand-in; the pages are dropped when the
    // menu opens again
    let open = crate::preview_copy::WANT.load(Relaxed);
    if open && !MENU_WAS_OPEN.swap(true, Relaxed) {
        t.clear_book();
    } else if !open {
        MENU_WAS_OPEN.store(false, Relaxed);
    }
    t.set_look_key(crate::preview_copy::LOOK_KEY.load(Acquire));
    t.bind_session(stand_in.as_ref());
    crate::probe_logic::set_copy_slots(copy_slots.unwrap_or_else(crate::player_wear::copy_worn_slots));
    // Load wear style BEFORE pick (matching `set_takeover_pick_styled` writing style then pick).
    let style = TAKEOVER_STYLE.load(std::sync::atomic::Ordering::SeqCst);
    let pick = unpack_pick(TAKEOVER_PICK.load(std::sync::atomic::Ordering::SeqCst));
    t.adopt_styled(pick, style);
    let cmds: Vec<TakeoverCmd> = TAKEOVER_CMDS.try_lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
    for c in cmds {
        t.command(c, stand_in.as_ref().and_then(|s| s.worn.as_deref()), &mut log);
    }
    let player_model = pr.model_key.unwrap_or(0);
    crate::coll_dress::set_player_model(player_model);
    crate::eye_colour::sync_live_player(player_model);
    crate::addon_host::panels_sync_live_player(player_model);
    // the body on screen: the preview copy while the menu shows one, else the player
    let on_screen = if lucia_copy != 0 {
        if let Some(worn) = stand_in.as_ref().filter(|s| s.ped == lucia_copy).and_then(|s| s.worn.as_ref()) {
            Some((lucia_rec.as_ref().and_then(|r| r.model_key).unwrap_or(player_model), worn.clone()))
        } else {
            lucia_rec
                .as_ref()
                .and_then(|r| r.meta.and_then(|m| read_worn(&ProcMem, m).ok()).map(|(w, _)| (r.model_key.unwrap_or(player_model), items_of(&w))))
        }
    } else {
        player_slots.as_ref().map(|w| (player_model, items_of(w)))
    };
    let mut m9_worn = false;
    crate::mat_override::set_worn_items(
        player_slots
            .iter()
            .flatten()
            .map(|w| w.item)
            .chain(on_screen.iter().flat_map(|(_, items)| items.iter().copied()))
            .inspect(|&raw| {
                if raw == 0xe97f_e5f6
                    || crate::add_items_logic::fur_card_of(raw) == 0xe97f_e5f6
                    || crate::add_items_logic::parent_of_added_child(raw) == Some(0xe97f_e5f6)
                {
                    m9_worn = true;
                }
            }),
    );
    crate::mask_texture::set_m9_worn(m9_worn);
    if let Some((model, items)) = on_screen {
        crate::addon_host::sync_worn(model, &items);
    }
    let copy = if copy == 0 && crate::probe_logic::SALON_CAPTURE.load(Relaxed) {
        stand_in.as_ref().map_or(0, |s| s.ped)
    } else {
        copy
    };
    let mut dress = CollLink { copy, base, cats: &cats };
    t.step(ms, pr.ped, stand_in.as_ref(), &mut fit, &mut p.game, &mut dress, &mut log);
    // Wear (player_wear) puts on exactly the base look the menu built: the player's outfit plus every keep
    if !t.baseline().is_empty() {
        crate::player_wear::set_look_key(crate::preview_copy::LOOK_KEY.load(Acquire), stand_in.as_ref().map_or(0, |s| s.ped));
        crate::player_wear::publish_base(&t.wear_look()); // covered bare layers left out (hide_covered)
        crate::player_wear::publish_vars(&t.wear_vars()); // kept styles, a kept outfit's own variants, hat hair
    }
    for (item, body) in t.take_unshown() {
        crate::dropped::note_unshown(item, body);
    }
    let cap_body = crate::capture::capture_body(pr.model_key, target_model, stand_in.as_ref().is_some_and(|s| copy != 0 && s.ped == copy), is_parlor);
    crate::capture::takeover_seen(&t.phase, stand_in.as_ref().map(|s| (s.ped, s.ent, s.worn.as_deref())), copy, cap_body, is_parlor);
    if t.stopped() {
        let (code, at, data) = crate::live::last_fault();
        if code != 0 {
            emit("takeover_fault_detail", &[("code", hex32(code)), ("at", hex64(at as u64)), ("data", hex64(data as u64))]);
        }
    }
    // the picture one tick (500 ms) after the item went on, so it has streamed in
    #[cfg(feature = "testkit")]
    {
        let due = p.exp.cap_takeover_due;
        p.exp.cap_takeover_due = shown;
        if due && p.cfg.capture {
            crate::testkit::probe_exp::capture_now(p, "takeover_shown");
        }
    }
}

#[cfg(test)]
mod lazy_note_tests {
    use super::*;

    #[test]
    fn a_line_is_wanted_only_while_the_writer_runs_and_the_budget_lasts() {
        assert!(line_wanted(0, true));
        assert!(line_wanted(MAX_LINES, true), "the log_limit line itself is still sent");
        assert!(!line_wanted(MAX_LINES + 1, true));
        assert!(!line_wanted(0, false));
    }

    #[test]
    fn a_dropped_line_never_builds_its_detail() {
        // no writer runs in unit tests: the line would be dropped
        assert!(TX.get().is_none());
        let built = std::cell::Cell::new(0);
        for _ in 0..1000 {
            emit_lazy("hair_colour_", "set", || {
                built.set(built.get() + 1);
                format!("target {} hair {:08x}", 1, 2)
            });
        }
        assert_eq!(built.get(), 0);
    }
}

#[cfg(test)]
mod problem_line_tests {
    use super::main_log_line;

    #[test]
    fn only_problems_reach_the_main_log() {
        let kv = [("item", "d33c31b3".to_string())];
        assert_eq!(main_log_line("takeover_fur_unshown", &kv).as_deref(), Some("problem: takeover_fur_unshown item=d33c31b3"));
        assert_eq!(main_log_line("takeover_shown", &kv), None);
        let ok = [("missing", "0".to_string())];
        let bad = [("missing", "2".to_string()), ("missing_ids", "0x8c896b7a".to_string())];
        assert_eq!(main_log_line("takeover_coll_worn", &ok), None);
        assert!(main_log_line("takeover_coll_worn", &bad).is_some_and(|l| l.contains("0x8c896b7a")));
        let long = [("ids", "x".repeat(1000))];
        assert!(main_log_line("item_not_worn", &long).is_some_and(|l| l.len() <= 403));
    }
}
