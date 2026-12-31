//! Furry aggro, live part (config file villain-wear-render.txt; owner rule 12-10; plan findings/CP-furry-predators.md; pure logic and tests:
//! furry_aggro_logic.rs, run in dll/probe-pure). Config `furry_aggro = on|off` (default on since owner 12-11; switched live
//! from the Settings page "Wildlife aggro" with its radius, cac_core::menu_settings). Owner 12-11: a predator reacts
//! only with line of sight to the player (HAS_ENTITY_CLEAR_LOS_TO_ENTITY); the radius is the most distance.
//!
//! While the PLAYER wears any item listed in `villain-wear-furry.tsv` (beside the DLL), predator animals within
//! `furry_aggro_radius_m` (default 15) attack the player. Nothing else changes. On the game's script thread (VISE
//! tick), every 500 ms:
//! 1. guards: feature on, not disabled by a fault, VISE attached, game found, no model change in flight, no loading
//!    screen, no cutscene (_IS_CUTSCENE_PLAYING: what we triggered is cleared), a player ped that is human (a player swapped into an animal turns the feature off until swapped back);
//! 2. worn items: the player's metaped worn list (probe_logic read_worn, read-only memory), checked against the list;
//! 3. nearby peds: GET_PED_NEARBY_PEDS writes a pointer to the game's managed array into the first cell (Kerosene
//!    game.cpp scanManaged: count at +0x10, 16-byte refs from qword 5); the array is read with ReadProcessMemory;
//! 4. per ped (only ambient ones: population type 1..=5, no story character; a mission's animal is never touched): exists, is a ped, not a player, not dead (IS_ENTITY_DEAD, never IS_PED_DEAD_OR_DYING: Kerosene saw it
//!    hang the game on every-tick scans), distance, then IS_PED_HUMAN, model, predator test, IS_PED_IN_COMBAT;
//! 5. the machine (furry_aggro_logic::Machine) says which peds to trigger once and which to clear.
//!
//! Attack start (owner change 12-10: once per predator, the game's AI runs it): `furry_aggro_task = charge` (default)
//! TASK_COMBAT_ANIMAL_CHARGE_PED(ped, player, 0, TRUE) as Kerosene animals.cpp calls it; `combat` TASK_COMBAT_PED(ped,
//! player, 0, 0, 0, 0) as Kerosene engine_vicehook.cpp `fight` calls it. Undo: CLEAR_PED_TASKS(ped, FALSE, FALSE)
//! only on peds we triggered, only if they still exist and are not dead.
//!
//! Every native call is inside `guard::guarded`; a fault, or VISE refusing a native the feature needs, turns the
//! feature off for the session after clearing what we triggered (logged once). Logs: `furry_aggro_*` lines in
//! villain-wear.log (and the probe log when it runs), at most `LOG_PER_EVENT` per event; one line per animal model.
//!
//! THIRD-PARTY: Kerosene (MIT, Copyright 2026 ACDevkit and the Kerosene contributors): the nearby-ped array layout,
//! the charge / combat / clear call shapes, the dead-check rule. VISE (MIT): native hashes (profile 1.0.2.1). See
//! NOTICE.md.
//!
//! UNVERIFIED in game (none of this has run): GET_PED_NEARBY_PEDS through VISE invoke (out cell gets the array
//! pointer); IS_PED_HUMAN on animals; GET_IS_PREDATOR semantics (logged per model, default source is the static list);
//! which model key form GET_ENTITY_MODEL returns (both catalog forms are listed); that the charge task makes a
//! predator attack and hurt the player, and how long it runs; that IS_PED_IN_COMBAT(ped, player) is true while the
//! charge runs (if not, an in-range predator is triggered again every 3 s); CLEAR_PED_TASKS taking two BOOLs in this
//! build (VISE audit reads one; the extra cell is ignored); that a VISE tick still runs after DLL_PROCESS_DETACH;
//! what the two BOOLs of HAS_ENTITY_CLEAR_LOS_TO_ENTITY select (passed 0, 0) and that it is true for a predator in
//! plain view (if it is never true, nothing triggers: furry_aggro_trigger lines stop appearing).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{Mutex, OnceLock};

use crate::furry_aggro_logic::{self as fl, Act, Cand, Why};
use crate::preview_copy::{base, H};
use crate::probe_logic as pl;
use crate::vise_link::invoke;

mod nat {
    // Kerosene sdk/vicehook/inc/natives.h and game.cpp; all present in VISE profile natives.1.0.2.1.json
    pub const PLAYER_PED_ID: u64 = 0x6471_F11F_F69D_8A77; // as preview_copy.rs
    pub const GET_IS_LOADING_SCREEN_ACTIVE: u64 = 0x6F9A_64F3_8E2B_40A7;
    pub const GET_PED_NEARBY_PEDS: u64 = 0x8173_B594_DC07_0A03; // (Ped, Any* out, int ignoreType)
    pub const DOES_ENTITY_EXIST: u64 = 0xD1F0_E988_2BD4_2914; // (Entity) -> BOOL
    pub const IS_ENTITY_A_PED: u64 = 0xD225_B15A_307E_896E; // (Entity) -> BOOL
    pub const IS_PED_A_PLAYER: u64 = 0x7393_4974_EDAC_B3CB; // (Ped) -> BOOL
    pub const IS_ENTITY_DEAD: u64 = 0x18AF_B445_82A4_E077; // (Entity) -> BOOL
    pub const IS_PED_HUMAN: u64 = 0x566D_8862_467F_F9E2; // (Ped) -> BOOL
    pub const IS_PED_IN_COMBAT: u64 = 0x9959_D871_B7A6_0E03; // (Ped, Ped target) -> BOOL
    pub const GET_ENTITY_MODEL: u64 = 0x6DEF_2C9A_2589_560C; // (Entity) -> model key
    pub const GET_ENTITY_COORDS: u64 = 0x6C66_0BB2_5792_A0F9; // (Entity, BOOL alive) -> Vector3 cells
    pub const GET_IS_PREDATOR: u64 = 0x9F5C_8751_A026_B099; // (Entity) -> BOOL; name inferred (VISE pass3, MEDIUM)
    pub const TASK_COMBAT_ANIMAL_CHARGE_PED: u64 = 0x3066_0C97_11C5_5BEB; // (Ped, Ped target, Any, BOOL)
    pub const TASK_COMBAT_PED: u64 = 0xF845_3B7B_0E99_1B7B; // (Ped, Ped target, Hash, int, int, int)
    pub const CLEAR_PED_TASKS: u64 = 0xE950_0D32_1E10_C3ED; // (Ped, BOOL, BOOL)
    // owner 12-11: line of sight. VISE natives.1.0.2.1.json (hash, RVA 0x03C0D2C0); layout h,h,b,b->b in VISE
    // docs/re-shards/sweep-ped-entity-player-1.0.2.1.md:1053 (corroborated); Kerosene natives.h:1056 (Entity, Entity,
    // BOOL, BOOL). The two BOOLs' meaning is UNVERIFIED (passed 0, 0). Shared with fur_hostility.rs.
    pub const HAS_ENTITY_CLEAR_LOS_TO_ENTITY: u64 = 0xD2DC_5E53_0320_0848;
}

/// Config `furry_aggro = on` (default off); set by `configure`.
pub static ENABLED: AtomicBool = AtomicBool::new(false);
static CFG: OnceLock<fl::Config> = OnceLock::new();
/// The furry item set (sorted), from villain-wear-furry.tsv.
static FURRY: OnceLock<Vec<u32>> = OnceLock::new();
static STATE: Mutex<Option<State>> = Mutex::new(None);

pub const LIST_FILE: &str = "villain-wear-furry.tsv";
const LOG_PER_EVENT: u32 = 30;
const MAX_MODELS_LOGGED: usize = 96;
/// Most array entries looked at per scan (Kerosene refuses counts over 512).
const MAX_ARRAY: u64 = 512;
const MAX_EXAMINED: usize = 64;

struct State {
    m: fl::Machine,
    next_scan: u64,
    last_me: Option<H>,
    furry_was: Option<bool>,
    logged: HashMap<&'static str, u32>,
    models: Vec<u64>,
    stopped_why: Option<&'static str>,
}

/// A native failed: `Fault` = the guard caught a hardware fault (or panic); `Refused` = VISE refused the call.
#[derive(Debug)]
#[allow(dead_code)] // fields are read through Debug in the fault log line
enum Bad {
    Fault(&'static str, crate::guard::Fault),
    Refused(&'static str),
}

type R<T> = Result<T, Bad>;

fn call(name: &'static str, hash: u64, args: &[u64]) -> R<[u64; 4]> {
    match crate::guard::guarded(|| invoke(hash, args)) {
        Ok(Some(r)) => Ok(r),
        Ok(None) => Err(Bad::Refused(name)),
        Err(f) => Err(Bad::Fault(name, f)),
    }
}

fn yes(name: &'static str, hash: u64, args: &[u64]) -> R<bool> {
    call(name, hash, args).map(|r| r[0] as u32 != 0)
}

fn log_ev(st: &mut State, ev: &'static str, detail: String) {
    let n = st.logged.entry(ev).or_insert(0);
    *n += 1;
    if *n > LOG_PER_EVENT {
        return;
    }
    let tail = if *n == LOG_PER_EVENT { " (last line of this event this session)" } else { "" };
    crate::log(&format!("{ev}: {detail}{tail}"));
    crate::probe_live::emit_ext(ev, &[("detail", detail)]);
}

fn hx(h: H) -> String {
    format!("{:x}:{:x}", h.0, h.1)
}

/// Main thread at load: config and the furry list. With `furry_aggro` off this only logs one line.
pub fn configure(cfg_text: &str) {
    let (cfg, warnings) = fl::Config::parse(cfg_text);
    for w in warnings {
        crate::log(&format!("furry_aggro_config: {w}"));
    }
    // owner 12-11: the Settings page switches it live (cac_core::menu_settings "Wildlife aggro"), so the list is read
    // whatever the config says; `furry_aggro = off` only makes off the starting value.
    let text = crate::read_data_or_builtin(LIST_FILE, 1024 * 1024);
    let (set, warn) = text.as_deref().map(fl::parse_furry_list).unwrap_or_default();
    for w in warn.iter().take(10) {
        crate::log(&format!("furry_aggro_list: {LIST_FILE} {w}"));
    }
    crate::log(&format!(
        "furry_aggro: {} at load (Settings page switches it live), radius {} m, line of sight needed, predator source {:?}, attack {:?}, {} furry items from {LIST_FILE}{}",
        if cfg.on { "ON" } else { "off" },
        cfg.radius_m,
        cfg.source,
        cfg.task,
        set.len(),
        if text.is_none() { " (file missing: nothing triggers)" } else { "" }
    ));
    let on = !set.is_empty();
    let _ = FURRY.set(set);
    let _ = CFG.set(cfg);
    ENABLED.store(on, Release);
}

/// The config with the Settings page's "Wildlife aggro" and its radius (cac_core::menu_settings), once installed.
fn live_cfg(cfg: &fl::Config) -> fl::Config {
    use cac_core::menu_settings as ms;
    let s = ms::lock();
    if !s.installed {
        return cfg.clone();
    }
    fl::Config { on: s.vals.on(ms::WILDLIFE), radius_m: s.vals.get(ms::WILDLIFE_RADIUS), ..cfg.clone() }
}

/// Save-load teardown: forgets tracked predators and timers without clearing stale handles.
pub fn on_save_load() {
    if let Ok(mut slot) = STATE.lock() {
        if let Some(st) = slot.as_mut() {
            let disabled = st.m.disabled;
            st.m = fl::Machine::default();
            st.m.disabled = disabled;
            st.next_scan = 0;
            st.last_me = None;
            st.furry_was = None;
            st.stopped_why = None;
        }
    }
}

/// Script thread (VISE tick), every tick.
pub fn tick() {
    let Some(cfg) = CFG.get() else { return };
    let Ok(mut slot) = STATE.try_lock() else { return };
    let st = slot.get_or_insert_with(|| State { m: fl::Machine::default(), next_scan: 0, last_me: None, furry_was: None, logged: HashMap::new(), models: Vec::new(), stopped_why: None });
    if st.m.disabled {
        return;
    }
    let now = crate::preview_copy::now_ms();
    // the Settings page's live values (owner 12-11) over the render config, once the host installed them
    let cfg = &live_cfg(cfg);
    // feature, menu open, or DLL stopping: clear what we triggered, once
    let stop = if crate::gate_feed::SHUTDOWN.load(Relaxed) {
        Some("dll_stopping")
    } else if !ENABLED.load(Acquire) || !cfg.on {
        Some("feature_off")
    } else if crate::preview_copy::WANT.load(Relaxed) {
        Some("menu_open")
    } else if crate::script_host::cutscene_playing() {
        Some("cutscene")
    } else {
        None
    };
    if let Some(why) = stop {
        if st.stopped_why.is_none() {
            st.stopped_why = Some(why);
            let acts = st.m.clear_all(Why::Stopped);
            run_clears(st, &acts);
            log_ev(st, "furry_aggro_stopped", format!("why={why} cleared={}", acts.len()));
        }
        return;
    }
    // running (again): a later stop clears again
    st.stopped_why = None;
    if now < st.next_scan {
        return;
    }
    st.next_scan = now + fl::SCAN_MS;
    if let Err(b) = scan(st, cfg, now) {
        let acts = st.m.fault();
        run_clears(st, &acts);
        log_ev(st, "furry_aggro_fault", format!("{b:?}; feature off for this session, cleared {} peds we triggered", acts.len()));
    }
}

fn scan(st: &mut State, cfg: &fl::Config, now: u64) -> R<()> {
    if base() == 0 || !crate::vise_link::attached() {
        return Ok(());
    }
    if crate::model_swap::BUSY.load(Relaxed) || yes("GET_IS_LOADING_SCREEN_ACTIVE", nat::GET_IS_LOADING_SCREEN_ACTIVE, &[])? {
        return Ok(()); // keep state, look again later
    }
    let r = call("PLAYER_PED_ID", nat::PLAYER_PED_ID, &[])?;
    let me: H = (r[0], r[1]);
    if (me.0 | me.1) == 0 {
        return Ok(());
    }
    let respawn = st.last_me.is_some_and(|l| l != me);
    st.last_me = Some(me);
    let dead = yes("IS_ENTITY_DEAD", nat::IS_ENTITY_DEAD, &[me.0, me.1])?;
    if respawn || dead {
        let acts = st.m.clear_all(Why::Stopped);
        run_clears(st, &acts);
        if respawn {
            st.furry_was = None;
        }
        return Ok(());
    }
    // the player as an animal (Menyoo / Kerosene swap): off until human again
    let player_human = yes("IS_PED_HUMAN", nat::IS_PED_HUMAN, &[me.0, me.1])?;
    let furry = player_human && wearing_furry();
    if st.furry_was != Some(furry) {
        st.furry_was = Some(furry);
        log_ev(st, "furry_aggro_worn", format!("furry={furry} player_human={player_human}"));
    }
    let cands = if furry { nearby(st, cfg, me)? } else { Vec::new() };
    let acts = st.m.plan(furry, &cands, cfg.radius_m, now);
    // clears first: a trigger that fails below takes the fault path, which clears only peds still tracked
    run_clears(st, &acts);
    for a in &acts {
        match *a {
            Act::Trigger(h, why) => {
                let res = match cfg.task {
                    fl::TaskKind::Charge => call("TASK_COMBAT_ANIMAL_CHARGE_PED", nat::TASK_COMBAT_ANIMAL_CHARGE_PED, &[h.0, h.1, me.0, me.1, 0, 1]),
                    fl::TaskKind::Combat => call("TASK_COMBAT_PED", nat::TASK_COMBAT_PED, &[h.0, h.1, me.0, me.1, 0, 0, 0, 0]),
                };
                if let Err(b) = res {
                    // still tracked by the machine, so the fault path clears it too
                    return Err(b);
                }
                let d = cands.iter().find(|c| c.h == h).map_or(-1.0, |c| c.dist2.sqrt());
                log_ev(st, "furry_aggro_trigger", format!("ped={} why={} dist_m={d:.1} task={:?}", hx(h), why.as_str(), cfg.task));
            }
            Act::Clear(..) => {}
        }
    }
    Ok(())
}

/// CLEAR_PED_TASKS on each cleared ped that still exists and is alive. Errors here are logged, not escalated (this is
/// also the fault path).
fn run_clears(st: &mut State, acts: &[Act]) {
    for a in acts {
        let Act::Clear(h, why) = *a else { continue };
        let alive = yes("DOES_ENTITY_EXIST", nat::DOES_ENTITY_EXIST, &[h.0, h.1]).unwrap_or(false)
            && !yes("IS_ENTITY_DEAD", nat::IS_ENTITY_DEAD, &[h.0, h.1]).unwrap_or(true);
        // an animal a mission, a scene or the story took over keeps its tasks
        let ours = alive && why != Why::TakenOver && crate::fur_hostility::still_street(h);
        let res = if ours { Some(call("CLEAR_PED_TASKS", nat::CLEAR_PED_TASKS, &[h.0, h.1, 0, 0]).is_ok()) } else { None };
        let left = if !alive { "gone_or_dead" } else { "no (taken over by a mission, a scene or the story)" };
        log_ev(st, "furry_aggro_clear", format!("ped={} why={} cleared={}", hx(h), why.as_str(), match res { Some(true) => "yes", Some(false) => "failed", None => left }));
    }
}

/// The REAL player's worn list (read from the player's metaped) holds a fur item. Also used by fur_hostility.rs.
pub(crate) fn wearing_furry() -> bool {
    let Some(set) = FURRY.get() else { return false };
    let r = pl::read_player(&crate::live::ProcMem, base());
    // unreadable worn list counts as not worn (conservative: clears)
    let worn: Vec<u32> = r
        .meta
        .and_then(|m| pl::read_worn(&crate::live::ProcMem, m).ok())
        .map(|(w, _)| pl::items_of(&w).into_iter().map(crate::add_items_logic::base_card_of).collect())
        .unwrap_or_default();
    fl::wearing_furry(&worn, set)
}

fn coords(h: H) -> R<[f32; 3]> {
    let r = call("GET_ENTITY_COORDS", nat::GET_ENTITY_COORDS, &[h.0, h.1, 0])?;
    Ok(fl::coords_from_cells(r[0], r[1]))
}

/// The nearby peds as candidates (tracked ones included whatever their distance; others only within radius + 2 m).
fn nearby(st: &mut State, cfg: &fl::Config, me: H) -> R<Vec<Cand>> {
    let pos = coords(me)?;
    #[repr(C, align(16))]
    struct NearbyBuf([u64; 8]);
    let mut buf = NearbyBuf([0u64; 8]);
    call("GET_PED_NEARBY_PEDS", nat::GET_PED_NEARBY_PEDS, &[me.0, me.1, buf.0.as_mut_ptr() as u64, 0xFFFF_FFFF])?;
    // SAFETY: our own 16-byte aligned buffer; the title wrote its first cell behind the compiler's back
    let arr = unsafe { std::ptr::read_volatile(buf.0.as_ptr()) } as usize;
    let count = if arr < 0x10000 { None } else { crate::mem::u64(arr + 0x10) };
    let Some(count) = count.filter(|c| *c <= MAX_ARRAY) else {
        log_ev(st, "furry_aggro_nearby_unreadable", format!("array=0x{arr:x}"));
        return Ok(Vec::new());
    };
    let n = count as usize;
    if n == 0 {
        return Ok(Vec::new());
    }
    let mut raw = vec![0u8; n * 16];
    if !crate::mem::bytes(arr + 0x28, &mut raw) {
        log_ev(st, "furry_aggro_nearby_unreadable", format!("array=0x{arr:x} count={count}"));
        return Ok(Vec::new());
    }
    let Some(ours) = crate::preview_copy::own_peds_checked() else { return Ok(Vec::new()) };
    let base_addr = base();
    let any_copy_ptr = (crate::preview_copy::COPY_PED.load(Acquire)
        | crate::preview_copy::PARLOR_PED.load(Acquire)
        | crate::preview_copy::PARKED_COPY_PED.load(Acquire)
        | crate::preview_copy::PARKED_PARLOR_PED.load(Acquire))
        != 0;
    let keep = cfg.radius_m + fl::HYSTERESIS_M;
    let mut out = Vec::new();
    for i in 0..n {
        let slot = &raw[i * 16..(i + 1) * 16];
        let a = u64::from_le_bytes(slot[0..8].try_into().unwrap());
        let b = u64::from_le_bytes(slot[8..16].try_into().unwrap());
        let h: H = (a, b);
        if (a | b) == 0 || h == me || out.iter().any(|c: &Cand| c.h == h) {
            continue;
        }
        let tracked = st.m.is_tracked(h);
        if i >= MAX_EXAMINED && !tracked {
            continue;
        }
        if !yes("DOES_ENTITY_EXIST", nat::DOES_ENTITY_EXIST, &[a, b])?
            || !yes("IS_ENTITY_A_PED", nat::IS_ENTITY_A_PED, &[a, b])?
            || ours.contains(&h)
            || (any_copy_ptr && crate::preview_copy::is_our_ped(crate::preview_copy::ped_ptr(base_addr, h, 0)))
            || yes("IS_PED_A_PLAYER", nat::IS_PED_A_PLAYER, &[a, b])?
            || yes("IS_ENTITY_DEAD", nat::IS_ENTITY_DEAD, &[a, b])?
        {
            continue;
        }
        let d2 = fl::dist2(pos, coords(h)?);
        let tracked = st.m.is_tracked(h);
        if !tracked && d2 > keep * keep {
            continue;
        }
        let human = yes("IS_PED_HUMAN", nat::IS_PED_HUMAN, &[a, b])?;
        let predator = if human { false } else { predator(st, cfg, h)? };
        let in_combat = yes("IS_PED_IN_COMBAT", nat::IS_PED_IN_COMBAT, &[a, b, me.0, me.1])?;
        // line of sight (owner 12-11) only where it can matter: a predator
        let los = predator && yes("HAS_ENTITY_CLEAR_LOS_TO_ENTITY", nat::HAS_ENTITY_CLEAR_LOS_TO_ENTITY, &[a, b, me.0, me.1, 0, 0])?;
        // a mission's or a scene's animal is theirs (fur_hostility's street rule; unreadable = theirs)
        let street = (predator || tracked) && crate::fur_hostility::still_street(h);
        out.push(Cand { h, human, predator, dist2: d2, in_combat, los, street });
    }
    Ok(out)
}

/// Predator test for an animal: GET_IS_PREDATOR (refused = unavailable, not a fault) and/or the static list, as
/// `furry_aggro_source` says. One log line per model: model key, list name, native answer, decision.
fn predator(st: &mut State, cfg: &fl::Config, h: H) -> R<bool> {
    let model = call("GET_ENTITY_MODEL", nat::GET_ENTITY_MODEL, &[h.0, h.1])?[0];
    let native = match call("GET_IS_PREDATOR", nat::GET_IS_PREDATOR, &[h.0, h.1]) {
        Ok(r) => Some(r[0] as u32 != 0),
        Err(Bad::Refused(_)) => None,
        Err(b) => return Err(b),
    };
    let list = fl::in_static_list(model);
    let (yes_, by) = fl::decide(cfg.source, native, list);
    if !st.models.contains(&model) && st.models.len() < MAX_MODELS_LOGGED {
        st.models.push(model);
        let line = format!(
            "model=0x{model:016x} name={} native={} list={list} predator={yes_} decided_by={by}",
            fl::static_name(model).unwrap_or("-"),
            native.map_or("unavailable".into(), |n| n.to_string())
        );
        crate::log(&format!("furry_aggro_model: {line}"));
        crate::probe_live::emit_ext("furry_aggro_model", &[("detail", line)]);
    }
    Ok(yes_)
}
