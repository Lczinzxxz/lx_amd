//! Menu calm, live part (owner run 38, 12-11: "clicking seemed to cause a fight, why aren't npcs frozen?"). Rules,
//! exclusions and tests: menu_calm_logic.rs (dll/probe-pure). Config `menu_calm = on|off` (villain-wear-render.txt,
//! default on).
//!
//! On the game's script thread (VISE tick, after fur_hostility), every 500 ms while the menu is open
//! (preview_copy::WANT): the ambient human peds near the player get SET_BLOCKING_OF_NON_TEMPORARY_EVENTS TRUE, once
//! each, and keep what they were doing (12-20: clearing their tasks and freezing them left them replaying one
//! animation); every handle is recorded. On close, a fault, config off or DLL stop: SET_BLOCKING_OF_NON_TEMPORARY_EVENTS
//! FALSE on exactly the recorded handles that still exist and are still street peds (a mission's ped keeps its own). Probe events `menu_calm_on` / `menu_calm_off` carry the counts.
//!
//! Exclusions reuse fur_hostility's facts and natives (its `nat` and `story`): the player, IS_PED_A_PLAYER, the
//! secondary player ped (other protagonist), preview_copy::own_peds (copy and parlor ped; a scan is skipped when that
//! list cannot be read), peds fur_hostility has tasked, non-humans (furry_aggro's predators), dead peds, story
//! characters, population types outside 1..=5, peds in a vehicle.
//!
//! Natives (all inside guard::guarded). Shared with fur_hostility.rs (cited there): PLAYER_PED_ID,
//! GET_IS_LOADING_SCREEN_ACTIVE, GET_PED_NEARBY_PEDS, DOES_ENTITY_EXIST, IS_ENTITY_A_PED, IS_PED_A_PLAYER,
//! IS_ENTITY_DEAD, IS_PED_HUMAN, GET_ENTITY_COORDS, GET_ENTITY_POPULATION_TYPE, IS_PED_IN_ANY_VEHICLE,
//! VI_GET_SECONDARY_PLAYER_PED, CLEAR_PED_TASKS. New here (VISE MIT, ~/third-party/upstream-review-20261210/vise/docs):
//! - FREEZE_ENTITY_POSITION 0x294E68AB82610485, h,b: natives-verified-1.0.2.1.md:98 (CORRECTION row; also used by
//!   preview_copy.rs, anim_play.rs, photo_spot.rs);
//! - SET_BLOCKING_OF_NON_TEMPORARY_EVENTS 0x9268240B607556B2, h,b: re-shards/sweep-ped-entity-player-1.0.2.1.md:391
//!   (corroborated; also target.rs / preview_copy.rs calm on the copy).
//! Not used: SET_EVERYONE_IGNORE_PLAYER 0x76DA47ADCB9CF589 / SET_POLICE_IGNORE_PLAYER 0x3CDC5451252F7504
//! (natives-verified:150/154, h,b) have no verified getter, so a mission's own setting could not be given back
//! exactly; SET_PLAYER_INVINCIBLE is mislabeled in the VISE profile (natives-verified:18).
//!
//! UNVERIFIED in game: that frozen ambient peds hold still without sliding, that blocking events stops a fight from
//! starting, and that the ambient AI takes the peds back after the release.

use std::collections::HashMap;
use std::sync::atomic::Ordering::*;
use std::sync::{Mutex, OnceLock};

use crate::fur_hostility::nat;
use crate::menu_calm_logic::{self as cl, Act, Cand};
use crate::preview_copy::{base, H};
use crate::vise_link::invoke;

const FREEZE_ENTITY_POSITION: u64 = 0x294E_68AB_8261_0485;
const SET_ENTITY_INVINCIBLE: u64 = 0x3BD9_0347_5A3C_78C9;
const SET_BLOCKING_OF_NON_TEMPORARY_EVENTS: u64 = 0x9268_240B_6075_56B2;
const CLEAR_PED_TASKS_IMMEDIATELY: u64 = 0x834C_DF67_555C_B075;
const MAX_ARRAY: u64 = 512;
const MAX_EXAMINED: usize = 64;
const LOG_PER_EVENT: u32 = 40;

static CFG: OnceLock<cl::Config> = OnceLock::new();
static STATE: Mutex<Option<State>> = Mutex::new(None);

struct State {
    m: cl::Machine,
    next_scan: u64,
    stopped: bool,
    logged: HashMap<&'static str, u32>,
    /// Calm acts that failed (refused or faulted) since the menu opened, for the off line.
    failed: u32,
    /// Player ped protected while the menu is open (frozen, invincible, blocking events); restored on close.
    calmed_player: Option<(H, bool)>,
}

#[derive(Debug)]
#[allow(dead_code)] // read through Debug in the fault line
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

fn log_ev(st: &mut State, ev: &'static str, kv: Vec<(&'static str, String)>) {
    let n = st.logged.entry(ev).or_insert(0);
    *n += 1;
    if *n > LOG_PER_EVENT {
        return;
    }
    let line = kv.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ");
    crate::log(&format!("{ev}: {line}"));
    crate::probe_live::emit_ext(ev, &kv.iter().map(|(k, v)| (*k, v.clone())).collect::<Vec<_>>());
}

/// Main thread at load.
pub fn configure(cfg_text: &str) {
    let (cfg, warnings) = cl::Config::parse(cfg_text);
    for w in warnings {
        crate::log(&format!("menu_calm_config: {w}"));
    }
    crate::log(&format!(
        "menu_calm: {} (config menu_calm = on|off, default on): while the menu is open, ambient people within {} m ignore events and carry on; given back on close",
        if cfg.on { "on" } else { "OFF" },
        cl::RADIUS_M
    ));
    let _ = CFG.set(cfg);
}

/// Save-load began: drop stale player and ambient calm handles without calling entity natives.
pub fn on_save_load() {
    if let Ok(mut slot) = STATE.lock() {
        if let Some(st) = slot.as_mut() {
            st.calmed_player = None;
            st.next_scan = 0;
            st.failed = 0;
            let _ = st.m.release_all("save_load");
        }
    }
}

/// Script thread (VISE tick), every tick.
pub fn tick() {
    let now = crate::preview_copy::now_ms();
    let Some(cfg) = CFG.get() else { return };
    let Ok(mut slot) = STATE.try_lock() else { return };
    let st = slot.get_or_insert_with(|| State { m: cl::Machine::new(), next_scan: 0, stopped: false, logged: HashMap::new(), failed: 0, calmed_player: None });
    if st.m.disabled || st.stopped {
        return;
    }
    if crate::gate_feed::SHUTDOWN.load(Relaxed) {
        st.stopped = true;
        release_player(st);
        let acts = st.m.release_all("dll_stopping");
        run(st, &acts);
        return;
    }
    let open = crate::preview_copy::WANT.load(Relaxed);
    // closing is acted on at once (the next tick), not at the next scan; reopening also scans immediately
    if !open || !cfg.on {
        st.next_scan = 0;
        release_player(st);
        let acts = st.m.plan(cfg, open, &[]);
        run(st, &acts);
        return;
    }
    if now < st.next_scan {
        return;
    }
    st.next_scan = now + cl::SCAN_MS;
    match scan(st) {
        Ok(Some((me, cands))) => {
            calm_player(st, me);
            let acts = st.m.plan(cfg, true, &cands);
            run(st, &acts);
        }
        Ok(None) => {} // not now (loading, no player, our own peds unreadable): look again later
        Err(b) => {
            release_player(st);
            let acts = st.m.fault();
            run(st, &acts);
            log_ev(st, "menu_calm_fault", vec![("detail", format!("{b:?}; off for this session"))]);
        }
    }
}

/// Protects the hidden player ped while the Wear menu is open so nearby NPCs or accidental bumps never pull the
/// player into combat or deal damage. Skips freezing when `photo_spot` owns the player's freeze (`world_freeze::SESSION`).
fn calm_player(st: &mut State, me: H) {
    if st.calmed_player.is_some_and(|(h, _)| h == me) {
        return;
    }
    release_player(st);
    let freeze = !crate::world_freeze::SESSION.load(Relaxed);
    let _ = call("CLEAR_PED_TASKS", nat::CLEAR_PED_TASKS, &[me.0, me.1, 0]);
    let _ = call("SET_BLOCKING_OF_NON_TEMPORARY_EVENTS", SET_BLOCKING_OF_NON_TEMPORARY_EVENTS, &[me.0, me.1, 1]);
    let _ = call("SET_ENTITY_INVINCIBLE", SET_ENTITY_INVINCIBLE, &[me.0, me.1, 1]);
    if freeze {
        let _ = call("FREEZE_ENTITY_POSITION", FREEZE_ENTITY_POSITION, &[me.0, me.1, 1]);
    }
    st.calmed_player = Some((me, freeze));
}

fn release_player(st: &mut State) {
    let Some((h, froze)) = st.calmed_player.take() else { return };
    let alive = yes("DOES_ENTITY_EXIST", nat::DOES_ENTITY_EXIST, &[h.0, h.1]).unwrap_or(false);
    if alive {
        if froze && !crate::world_freeze::SESSION.load(Relaxed) {
            let _ = call("FREEZE_ENTITY_POSITION", FREEZE_ENTITY_POSITION, &[h.0, h.1, 0]);
        }
        let _ = call("SET_ENTITY_INVINCIBLE", SET_ENTITY_INVINCIBLE, &[h.0, h.1, 0]);
        let _ = call("SET_BLOCKING_OF_NON_TEMPORARY_EVENTS", SET_BLOCKING_OF_NON_TEMPORARY_EVENTS, &[h.0, h.1, 0]);
    }
}

fn run(st: &mut State, acts: &[Act]) {
    for a in acts {
        match *a {
            Act::On => {
                st.failed = 0;
                log_ev(st, "menu_calm_on", vec![("radius_m", format!("{}", cl::RADIUS_M))]);
            }
            Act::Calm(h) => {
                // a refusal or fault on one ped costs only that ped (it stays recorded: the release is harmless).
                // Events only (owner 12-20: cleared and frozen people stood replaying one animation): they keep what
                // they were doing and do not react to the menu's clicks; no task is cleared, no position frozen.
                let ok = call("SET_BLOCKING_OF_NON_TEMPORARY_EVENTS", SET_BLOCKING_OF_NON_TEMPORARY_EVENTS, &[h.0, h.1, 1]).is_ok();
                if !ok {
                    st.failed += 1;
                }
                let n = st.m.calmed().len();
                log_ev(st, "menu_calm_ped", vec![("ped", hx(h)), ("ok", ok.to_string()), ("calmed", n.to_string())]);
            }
            Act::Release(h) => {
                let alive = yes("DOES_ENTITY_EXIST", nat::DOES_ENTITY_EXIST, &[h.0, h.1]).unwrap_or(false);
                // a ped a mission, a scene or the story took over while the menu was open keeps its own setting
                if alive && crate::fur_hostility::still_street(h) {
                    let _ = call("SET_BLOCKING_OF_NON_TEMPORARY_EVENTS", SET_BLOCKING_OF_NON_TEMPORARY_EVENTS, &[h.0, h.1, 0]);
                }
            }
            Act::Off(why, n) => {
                let failed = st.failed;
                log_ev(st, "menu_calm_off", vec![("why", why.to_string()), ("released", n.to_string()), ("failed", failed.to_string())]);
            }
        }
    }
}

fn hx(h: H) -> String {
    format!("{:x}:{:x}", h.0, h.1)
}

fn coords(h: H) -> R<[f32; 3]> {
    let r = call("GET_ENTITY_COORDS", nat::GET_ENTITY_COORDS, &[h.0, h.1, 0])?;
    Ok(crate::furry_aggro_logic::coords_from_cells(r[0], r[1]))
}

/// The player handle and nearby peds' facts, or None when this scan should be skipped.
fn scan(st: &mut State) -> R<Option<(H, Vec<Cand>)>> {
    if base() == 0 || !crate::vise_link::attached() || crate::model_swap::BUSY.load(Relaxed) {
        return Ok(None);
    }
    if yes("GET_IS_LOADING_SCREEN_ACTIVE", nat::GET_IS_LOADING_SCREEN_ACTIVE, &[])? {
        return Ok(None);
    }
    let r = call("PLAYER_PED_ID", nat::PLAYER_PED_ID, &[])?;
    let me: H = (r[0], r[1]);
    if (me.0 | me.1) == 0 {
        return Ok(None);
    }
    // our own peds and fur_hostility's: a list that cannot be read now skips the scan (never calm the copy by accident)
    let Some(ours) = crate::preview_copy::own_peds_checked() else { return Ok(None) };
    let Some(fur) = crate::fur_hostility::tasked_peds() else { return Ok(None) };
    let pos = coords(me)?;
    #[repr(C, align(16))]
    struct Buf([u64; 8]);
    let mut buf = Buf([0u64; 8]);
    call("GET_PED_NEARBY_PEDS", nat::GET_PED_NEARBY_PEDS, &[me.0, me.1, buf.0.as_mut_ptr() as u64, 0xFFFF_FFFF])?;
    // SAFETY: our own buffer; the game wrote its first cell behind the compiler's back
    let arr = unsafe { std::ptr::read_volatile(buf.0.as_ptr()) } as usize;
    let count = if arr < 0x10000 { None } else { crate::mem::u64(arr + 0x10) };
    let Some(count) = count.filter(|c| *c <= MAX_ARRAY) else {
        log_ev(st, "menu_calm_nearby_unreadable", vec![("array", format!("0x{arr:x}"))]);
        return Ok(Some((me, Vec::new())));
    };
    let partner = match call("VI_GET_SECONDARY_PLAYER_PED", nat::GET_SECONDARY_PLAYER_PED, &[]) {
        Ok(r) => Some((r[0], r[1])).filter(|h| (h.0 | h.1) != 0),
        Err(Bad::Refused(_)) => None,
        Err(b) => return Err(b),
    };
    let mut out: Vec<Cand> = Vec::new();
    for i in 0..(count as usize).min(MAX_EXAMINED) {
        let (Some(a), Some(b)) = (crate::mem::u64(arr + 0x28 + i * 16), crate::mem::u64(arr + 0x30 + i * 16)) else { break };
        let h: H = (a, b);
        if (a | b) == 0 || h == me || out.iter().any(|c| c.h == h) {
            continue;
        }
        if !yes("DOES_ENTITY_EXIST", nat::DOES_ENTITY_EXIST, &[a, b])? || !yes("IS_ENTITY_A_PED", nat::IS_ENTITY_A_PED, &[a, b])? {
            continue;
        }
        let mut c = Cand::street(h, crate::furry_aggro_logic::dist2(pos, coords(h)?).sqrt());
        c.ours = ours.contains(&h);
        c.fur_tasked = fur.contains(&h);
        c.player_or_protagonist = Some(h) == partner || yes("IS_PED_A_PLAYER", nat::IS_PED_A_PLAYER, &[a, b])?;
        if c.dist_m > cl::RADIUS_M || c.ours || c.fur_tasked || c.player_or_protagonist {
            out.push(c);
            continue;
        }
        c.dead = yes("IS_ENTITY_DEAD", nat::IS_ENTITY_DEAD, &[a, b])?;
        if c.dead {
            out.push(c);
            continue;
        }
        c.human = yes("IS_PED_HUMAN", nat::IS_PED_HUMAN, &[a, b])?;
        c.in_combat = yes("IS_PED_IN_COMBAT", nat::IS_PED_IN_COMBAT, &[a, b, me.0, me.1]).unwrap_or(false);
        if !c.human && !c.in_combat {
            out.push(c);
            continue;
        }
        let pop = call("GET_ENTITY_POPULATION_TYPE", nat::GET_ENTITY_POPULATION_TYPE, &[a, b])?[0] as u32;
        c.street = (1..=5).contains(&pop);
        let candidate = (c.human && c.street) || c.in_combat;
        c.story = candidate && crate::fur_hostility::is_story_ped(h).unwrap_or(true);
        c.in_vehicle = candidate && !c.story && yes("IS_PED_IN_ANY_VEHICLE", nat::IS_PED_IN_ANY_VEHICLE, &[a, b, 0, 0, 0])?;
        out.push(c);
    }
    Ok(Some((me, out)))
}
