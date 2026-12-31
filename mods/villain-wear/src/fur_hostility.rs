//! Fur hostility, live part (owner 12-11; design, natives and the live checklist: findings/DL-fur-hostility.md; pure
//! rules and tests: fur_hostility_logic.rs, run in dll/probe-pure). Config (villain-wear-render.txt):
//! `furry_hostility = on|off` (master, default on), `furry_hostility_armed`, `furry_hostility_star` (default on),
//! `furry_hostility_unverified` (default off). The NPC / police switches and radii are the Settings page's live values
//! (cac_core::menu_settings: `furry_hostility_npc`, `_npc_radius_m`, `_police`, `_police_radius_m`), which this module
//! also installs at load (render config, then villain-wear-settings.txt) and writes back when the menu changes them.
//!
//! On the game's script thread (VISE tick), every 500 ms: guards (VISE attached, no loading screen, no model change in
//! flight), the player ped (a new handle = respawn: restore), paused while the menu is open, the player is dead or a cutscene plays, the
//! REAL player's worn list against villain-wear-furry.tsv (furry_aggro::wearing_furry: the player's metaped, never the
//! preview copy or the parlor ped), then per nearby ped the facts of `Cand`, the machine's plan, and its acts.
//!
//! Every native call is inside `guard::guarded`. A fault, or VISE refusing a native this needs, turns the feature off
//! for the session after clearing what we tasked. Optional facts (cop test, armed test, vehicle stopped) refused by
//! VISE count as "no" (the conservative answer: not a cop, not armed, moving).
//!
//! THIRD-PARTY: Kerosene (MIT, Copyright 2026 ACDevkit and the Kerosene contributors): the call shapes of TASK_COMBAT_PED
//! / TASK_FLEE_PED / TASK_COWER (src/npc.cpp), the population-type rule (src/game.cpp, src/world.cpp), the COP
//! relationship group (research/bodyguards/POLICE.md), the nearby-ped array (src/game.cpp scanManaged). VISE (MIT):
//! native hashes (profile natives.1.0.2.1.json) and argument layouts (docs cited per native). See NOTICE.md.
//!
//! UNVERIFIED in game (nothing here has run): see findings/DL-fur-hostility.md section 3 (LOS BOOLs, _IS_PED_A_COP,
//! IS_PED_ARMED flags, TURN_PED_TO_FACE_ENTITY cells, whether combat / flee / cower tasks on ambient peds hold, the star).

use std::collections::HashMap;
use std::sync::atomic::Ordering::*;
use std::sync::{Mutex, OnceLock};

use cac_core::menu_settings as ms;

use crate::fur_hostility_logic::{self as hl, Act, Cand, Pause, Reaction, Why};
use crate::preview_copy::{base, H};
use crate::vise_link::invoke;

pub(crate) mod nat {
    // Already used by furry_aggro.rs / target.rs / preview_copy.rs (same hashes):
    pub const PLAYER_PED_ID: u64 = 0x6471_F11F_F69D_8A77;
    pub const GET_IS_LOADING_SCREEN_ACTIVE: u64 = 0x6F9A_64F3_8E2B_40A7;
    pub const GET_PED_NEARBY_PEDS: u64 = 0x8173_B594_DC07_0A03; // (Ped, Any* out, int ignoreType)
    pub const DOES_ENTITY_EXIST: u64 = 0xD1F0_E988_2BD4_2914; // (Entity) -> BOOL
    pub const IS_ENTITY_A_PED: u64 = 0xD225_B15A_307E_896E; // (Entity) -> BOOL
    pub const IS_PED_A_PLAYER: u64 = 0x7393_4974_EDAC_B3CB; // (Ped) -> BOOL
    pub const IS_ENTITY_DEAD: u64 = 0x18AF_B445_82A4_E077; // (Entity) -> BOOL (never IS_PED_DEAD_OR_DYING: Kerosene)
    pub const IS_PED_HUMAN: u64 = 0x566D_8862_467F_F9E2; // (Ped) -> BOOL
    pub const IS_PED_IN_COMBAT: u64 = 0x9959_D871_B7A6_0E03; // (Ped, Ped target) -> BOOL
    pub const GET_ENTITY_MODEL: u64 = 0x6DEF_2C9A_2589_560C; // (Entity) -> model key
    pub const GET_ENTITY_COORDS: u64 = 0x6C66_0BB2_5792_A0F9; // (Entity, BOOL alive) -> Vector3 cells
    pub const CLEAR_PED_TASKS: u64 = 0xE950_0D32_1E10_C3ED; // VISE law-peds-world 2.2: Ped(16B) + BOOL = 3 cells
    // target.rs (Kerosene game.cpp npcRefused / storyPed):
    pub const GET_SECONDARY_PLAYER_PED: u64 = 0xDA47_D31E_9BE2_9968; // VI_GET_SECONDARY_PLAYER_PED () -> Ped
    pub const GET_PERSCHAR_INDEX_FROM_PED_INDEX: u64 = 0xC2AF_EF69_CD5E_1C47; // (Ped) -> perschar
    pub const PERSCHAR_CHARACTER_HASH: u64 = 0xE14D_40F7_F7B2_B95D; // (perschar) -> Hash
    pub const GET_ENTITY_POPULATION_TYPE: u64 = 0x4928_47A4_521D_779D; // (Entity) -> type; Kerosene game.cpp:395
    // New here. Hash: VISE profiles/natives.1.0.2.1.json; layout: the VISE doc named.
    /// h,h,b,b->b, docs/re-shards/sweep-ped-entity-player-1.0.2.1.md:1053 (corroborated); Kerosene natives.h:1056.
    pub const HAS_ENTITY_CLEAR_LOS_TO_ENTITY: u64 = 0xD2DC_5E53_0320_0848;
    /// h,b,b,b->b, docs/natives-verified-1.0.2.1.md:279; Kerosene engine_vicehook.cpp:157 passes FALSE x3.
    pub const IS_PED_IN_ANY_VEHICLE: u64 = 0xE2DA_35F4_6685_4298;
    /// h,b->h, docs/natives-verified-1.0.2.1.md:217.
    pub const GET_VEHICLE_PED_IS_IN: u64 = 0xE5D1_5782_9F6B_52FE;
    /// h->b, docs/re-shards/sweep-veh-obj-systems-1.0.2.1.md:317 (corroborated).
    pub const IS_VEHICLE_STOPPED: u64 = 0x8CEC_ADBE_873C_CEE5;
    /// h,i32->b, docs/natives-verified-1.0.2.1.md:312. Flag meaning (usually: 1 melee, 2 explosive, 4 gun) UNVERIFIED.
    pub const IS_PED_ARMED: u64 = 0xF5C1_568E_3496_F097;
    /// h->b, docs/re-shards/sweep-ped-entity-player-1.0.2.1.md:701 (rage.tools exe-ghidra-consensus); meaning UNVERIFIED.
    pub const IS_PED_A_COP: u64 = 0xCC53_2654_BF7A_E433;
    /// h->u32, docs/re-shards/ped-camera-world-1.0.2.1.md:198 (corroborated); COP group: Kerosene POLICE.md (in game).
    pub const GET_PED_RELATIONSHIP_GROUP_HASH: u64 = 0x9D26_A0FB_8242_2FB7;
    /// h,h,u32,i32,i32,i32, docs/re-shards/ped-camera-world-1.0.2.1.md:264; Kerosene npc.cpp:200 (ped, me, 0, 0, 0, 0).
    pub const TASK_COMBAT_PED: u64 = 0xF845_3B7B_0E99_1B7B;
    /// Static disassembly 12-21 @ RVA 0x03CD7A40 -> 0x0208D8A0: (ped_lo, ped_hi, attr_idx <= 0xA2, bool enabled).
    pub const SET_PED_COMBAT_ATTRIBUTES: u64 = 0xF86A_1FE6_6088_6B8C;
    /// Static disassembly 12-21 @ RVA 0x04BD8D60 -> 0x02144740: (ped_lo, ped_hi, flags, bool enabled).
    pub const SET_PED_FLEE_ATTRIBUTES: u64 = 0x8371_2836_8F5D_2EEC;
    /// h,h,i32,u64, docs/re-shards/sweep-misc-remaining-1.0.2.1.md:129; Kerosene npc.cpp:195 (ped, me, 0, 0).
    pub const TASK_FLEE_PED: u64 = 0x9202_8316_02BA_E8A5;
    /// h,i32,h,i32, docs/re-shards/ped-camera-world-1.0.2.1.md:265; Kerosene npc.cpp:219 (ped, 10000, me, 0).
    pub const TASK_COWER: u64 = 0x716F_71EA_C14E_0161;
    /// h,h,i32,_,f32,_ (cells +0x28 and +0x38 unread), docs/re-shards/sweep-misc-remaining-1.0.2.1.md:212/246.
    pub const TASK_TURN_PED_TO_FACE_ENTITY: u64 = 0xEEAC_AC53_A52D_C2BF;
    /// Ped(16B), i32 -> i32, docs/re-deep/law-peds-world-1.0.2.1.md 1.5 (verified); Kerosene player.cpp:74.
    pub const GET_PLAYER_WANTED_LEVEL: u64 = 0xF674_0262_543A_CD06;
    /// Ped(16B), i32 level, docs/re-deep/law-peds-world-1.0.2.1.md 1.5 (verified, immediate, raises the cap).
    pub const SET_PLAYER_WANTED_LEVEL: u64 = 0x88C9_7E5E_37D8_2C5F;
    /// () -> i32 0..6, docs/natives-verified-1.0.2.1.md:137 and re-deep/law-peds-world-1.0.2.1.md:184 (reads
    /// g_MaxWantedLevel); VCPDFR game.cpp:621 and leonida-patrol read it the same way.
    pub const GET_MAX_WANTED_LEVEL: u64 = 0x1D48_67B5_2FB3_052E;
    /// () -> BOOL, docs/re-deep/zones-pathfind-scripts-1.0.2.1.md:333 (impl read, g_activeCutsceneId); VISE SDK
    /// vise_game.hpp AnimScene::is_cutscene_playing.
    pub const IS_CUTSCENE_PLAYING: u64 = 0x5729_0336_25ED_A6F2;
    /// UNVERIFIED (behind furry_hostility_unverified): h,h,b,b with +0x20 unread, sweep-ped-entity-player:106
    /// ("rage.tools estimate low"). Used as the "insult" on top of the stare.
    pub const REACT_TO_PED: u64 = 0xCB94_482D_D1E2_9278;
    /// 8 cells: Ped(16B), u32 scenario, i32 ms (<0 endless), BOOL enter, u32 condition, f32 heading, BOOL; VISE re-deep
    /// ped-flags-anims-tasks-1.0.2.1.md:273 ("recommended scenario native"); VCPDFR game.cpp:408 (GPL-3.0) passes
    /// (ped, hash, -1, TRUE, 0, -1.0f, FALSE).
    pub const TASK_START_SCENARIO_IN_PLACE_HASH: u64 = 0xEDD6_EAB0_ADB4_ABC9;
}

/// joaat("stand_cellphone"), from the title's scenario table (runtime-hashes data/scenarios.tsv; VISE menu
/// scenario_catalog.hpp lists the same name).
const SCENARIO_STAND_CELLPHONE: u64 = 0xA987_83F1;

/// Kerosene research/bodyguards/POLICE.md: police models are created in the `COP` relationship group.
/// Shared with vehicle_gate.rs (same hash and call shape, cited in `nat`).
pub(crate) const PLAYER_PED_ID: u64 = nat::PLAYER_PED_ID;
pub(crate) const IS_PED_IN_ANY_VEHICLE: u64 = nat::IS_PED_IN_ANY_VEHICLE;

const COP_GROUP: u32 = 0xA49E_591C;
/// IS_PED_ARMED flags: gun | explosive (usual meaning, UNVERIFIED here).
const ARMED_FLAGS: u64 = 6;
const STARE_MS: u64 = 6_000;
const COWER_MS: u64 = 10_000;
const LOG_PER_EVENT: u32 = 40;
const MAX_ARRAY: u64 = 512;
const MAX_EXAMINED: usize = 64;
/// The settings file is written once the menu's value has been still this long.
const SAVE_AFTER_MS: u64 = 700;

static CFG: OnceLock<hl::Config> = OnceLock::new();
static STATE: Mutex<Option<State>> = Mutex::new(None);
static SAVE: Mutex<Save> = Mutex::new(Save { saved: 0, seen: 0, since: 0 });

struct Save {
    saved: u64,
    seen: u64,
    since: u64,
}

struct State {
    m: hl::Machine,
    next_scan: u64,
    last_me: Option<H>,
    logged: HashMap<&'static str, u32>,
    cop_models: Vec<u64>,
    stopped: bool,
    /// The wanted cap last logged.
    max_wanted_said: Option<Option<i32>>,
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

/// An optional fact: refused = None (not a fault); a hardware fault still is one.
fn maybe(name: &'static str, hash: u64, args: &[u64]) -> R<Option<[u64; 4]>> {
    match call(name, hash, args) {
        Ok(r) => Ok(Some(r)),
        Err(Bad::Refused(_)) => Ok(None),
        Err(b) => Err(b),
    }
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

/// Main thread at load: the config, and the Settings page's values (render config, then the settings file).
pub fn configure(cfg_text: &str) {
    if CFG.get().is_some() {
        return;
    }
    let (cfg, warnings) = hl::Config::parse(cfg_text);
    for w in warnings {
        crate::log(&format!("furry_hostility_config: {w}"));
    }
    let file = crate::beside(ms::FILE).and_then(|p| std::fs::read_to_string(p).ok());
    let (vals, w) = ms::Values::load(cfg_text, file.as_deref());
    for w in w.iter().take(10) {
        crate::log(&format!("settings: {w}"));
    }
    ms::install(vals);
    let live = cfg.with_live(&vals);
    crate::log(&format!(
        "furry_hostility: master {}, NPC aggro {} ({} m), law enforcement aggro {} ({} m), anger {}%, armed {}, star {}, unverified natives {}; settings from {} (line of sight needed for all)",
        if cfg.master { "on" } else { "OFF" },
        if live.npc { "on" } else { "off" },
        live.npc_radius_m,
        if live.police { "on" } else { "off" },
        live.police_radius_m,
        live.anger,
        if cfg.armed { "on" } else { "off" },
        if cfg.star { "on" } else { "off" },
        if cfg.unverified { "ON" } else { "off" },
        if file.is_some() { ms::FILE } else { "the render config (no settings file yet)" }
    ));
    let _ = CFG.set(cfg);
}

/// Writes villain-wear-settings.txt when the menu changed a value and it has been still for SAVE_AFTER_MS.
fn persist(now: u64) {
    let (vals, ver) = ms::snapshot();
    let Ok(mut s) = SAVE.try_lock() else { return };
    if ver == s.saved {
        return;
    }
    if ver != s.seen {
        s.seen = ver;
        s.since = now;
        return;
    }
    if now.saturating_sub(s.since) < SAVE_AFTER_MS {
        return;
    }
    s.saved = ver;
    // the built-in Protagonist Swap keeps its lines in the same file: they stay as they are
    let ok = crate::beside(ms::FILE).is_some_and(|p| {
        let _held = ms::FILE_WRITE.lock().unwrap_or_else(|e| e.into_inner());
        // a file that is there but cannot be read now is not written over (its other lines would be lost); the
        // values stay in memory and are written with the next change
        ms::read_existing(&p).is_some_and(|old| crate::write_beside_atomic(ms::FILE, &ms::merge(&old, &vals.to_text())))
    });
    crate::log(&format!("settings_saved: {} {}", ms::FILE, if ok { "written" } else { "NOT written" }));
}

/// Save-load teardown: forgets tracked peds, active callouts, and timers without clearing stale handles.
pub fn on_save_load() {
    if let Ok(mut slot) = STATE.lock() {
        if let Some(st) = slot.as_mut() {
            let disabled = st.m.disabled;
            st.m = hl::Machine::new(st.m.seed);
            st.m.disabled = disabled;
            st.next_scan = 0;
            st.last_me = None;
            st.stopped = false;
            st.max_wanted_said = None;
        }
    }
}

/// Script thread (VISE tick), every tick.
pub fn tick() {
    let now = crate::preview_copy::now_ms();
    persist(now);
    let Some(base_cfg) = CFG.get() else { return };
    let Ok(mut slot) = STATE.try_lock() else { return };
    let st = slot.get_or_insert_with(|| State { m: hl::Machine::new(now ^ (base() as u64).rotate_left(17)), next_scan: 0, last_me: None, logged: HashMap::new(), cop_models: Vec::new(), stopped: false, max_wanted_said: None });
    if st.m.disabled {
        return;
    }
    if crate::gate_feed::SHUTDOWN.load(Relaxed) {
        if !st.stopped {
            st.stopped = true;
            let acts = st.m.clear_all(Why::Stopped);
            let _ = run(st, base_cfg, &acts, None);
            log_ev(st, "furry_hostility_off", format!("why=dll_stopping restored={}", acts.len()));
        }
        return;
    }
    if now < st.next_scan {
        return;
    }
    st.next_scan = now + hl::SCAN_MS;
    let cfg = base_cfg.with_live(&ms::snapshot().0);
    if let Err(b) = scan(st, &cfg, now) {
        let acts = st.m.fault();
        let _ = run(st, &cfg, &acts, None);
        log_ev(st, "furry_hostility_fault", format!("{b:?}; feature off for this session, restored {} peds", acts.len()));
    }
}

fn scan(st: &mut State, cfg: &hl::Config, now: u64) -> R<()> {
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
    let pause = if crate::preview_copy::WANT.load(Relaxed) {
        Some(Pause::MenuOpen)
    } else if respawn {
        Some(Pause::Respawn)
    } else if yes("IS_ENTITY_DEAD", nat::IS_ENTITY_DEAD, &[me.0, me.1])? {
        Some(Pause::PlayerDead)
    } else if crate::script_host::cutscene_playing() {
        Some(Pause::Cutscene)
    } else {
        None
    };
    // a player swapped into an animal: off (as furry_aggro)
    let furry = yes("IS_PED_HUMAN", nat::IS_PED_HUMAN, &[me.0, me.1])? && crate::furry_aggro::wearing_furry();
    let active = furry && pause.is_none() && (cfg.npc_on() || cfg.police_on());
    let cands = if active { nearby(st, cfg, me)? } else { Vec::new() };
    let wanted = if active && cfg.police_on() { maybe("GET_PLAYER_WANTED_LEVEL", nat::GET_PLAYER_WANTED_LEVEL, &[me.0, me.1])?.map(|r| r[0] as i32) } else { None };
    let max_wanted = if active && cfg.police_on() { maybe("GET_MAX_WANTED_LEVEL", nat::GET_MAX_WANTED_LEVEL, &[])?.map(|r| r[0] as i32) } else { None };
    if active && cfg.police_on() && st.max_wanted_said != Some(max_wanted) {
        st.max_wanted_said = Some(max_wanted);
        log_ev(st, "furry_hostility_law", format!("max_wanted={} police={}", max_wanted.map_or("unreadable".into(), |m| m.to_string()), if max_wanted.is_some_and(|m| m > 0) { "act" } else { "only_look (a mission or a police mod holds the wanted cap at 0)" }));
    }
    let acts = st.m.plan(cfg, &hl::Scan { now, furry, pause, wanted, max_wanted, cands: &cands });
    run(st, cfg, &acts, Some((me, &cands)))
}

/// Runs the machine's acts. `ctx` None = a restore-only path (stop, fault): clears only, errors logged.
fn run(st: &mut State, cfg: &hl::Config, acts: &[Act], ctx: Option<(H, &[Cand])>) -> R<()> {
    for a in acts {
        match *a {
            Act::State(on, why) => log_ev(st, if on { "furry_hostility_on" } else { "furry_hostility_off" }, format!("why={why}")),
            Act::Clear(h, why) => {
                let alive = yes("DOES_ENTITY_EXIST", nat::DOES_ENTITY_EXIST, &[h.0, h.1]).unwrap_or(false) && !yes("IS_ENTITY_DEAD", nat::IS_ENTITY_DEAD, &[h.0, h.1]).unwrap_or(true);
                // a ped a mission, a scene or the story took over keeps its tasks (theirs now); unreadable = taken over
                let ours = alive && why != Why::TakenOver && still_street(h);
                let res = if ours { Some(call("CLEAR_PED_TASKS", nat::CLEAR_PED_TASKS, &[h.0, h.1, 0]).is_ok()) } else { None };
                let left = if !alive { "gone_or_dead" } else { "no (taken over by a mission, a scene or the story)" };
                log_ev(st, "restore", format!("ped={} why={} cleared={}", hx(h), why.as_str(), match res { Some(true) => "yes", Some(false) => "failed", None => left }));
            }
            Act::Task(h, reaction) => {
                let Some((me, cands)) = ctx else { continue };
                task(cfg, h, me, reaction)?;
                let d = cands.iter().find(|c| c.h == h).map_or(-1.0, |c| c.dist_m);
                let ev = match reaction {
                    Reaction::Harass => "cop_spotted",
                    Reaction::Call => "witness_phones",
                    r if r.is_fight() => "npc_fight",
                    _ => "npc_react",
                };
                log_ev(st, ev, format!("ped={} kind={} dist_m={d:.1}", hx(h), reaction.as_str()));
            }
            Act::Spotted(h) => {
                let d = ctx.and_then(|(_, c)| c.iter().find(|c| c.h == h)).map_or(-1.0, |c| c.dist_m);
                log_ev(st, "cop_spotted", format!("ped={} dist_m={d:.1} star=yes", hx(h)));
            }
            Act::Called(h, star) => log_ev(st, "witness_called", format!("ped={} star={}", hx(h), if star { "yes" } else { "no (already wanted or a star was just given)" })),
            Act::CallCut(h, why) => log_ev(st, "witness_call_cut", format!("ped={} why={why}", hx(h))),
            Act::SetWanted(n) => {
                let Some((me, _)) = ctx else { continue };
                call("SET_PLAYER_WANTED_LEVEL", nat::SET_PLAYER_WANTED_LEVEL, &[me.0, me.1, n as u32 as u64])?;
                log_ev(st, "wanted_set", format!("level={n} (was 0)"));
            }
        }
    }
    Ok(())
}

fn task(cfg: &hl::Config, h: H, me: H, r: Reaction) -> R<()> {
    match r {
        Reaction::Fight | Reaction::Armed | Reaction::Harass => {
            // Ambient civilians default to fleeing/cancelling combat unless AlwaysFlee is cleared and AlwaysFight +
            // CanFightArmedPedsWhenNotArmed are set before TASK_COMBAT_PED.
            let _ = maybe("SET_PED_FLEE_ATTRIBUTES", nat::SET_PED_FLEE_ATTRIBUTES, &[h.0, h.1, 0, 0])?;
            let _ = maybe("SET_PED_COMBAT_ATTRIBUTES", nat::SET_PED_COMBAT_ATTRIBUTES, &[h.0, h.1, 17, 0])?;
            let _ = maybe("SET_PED_COMBAT_ATTRIBUTES", nat::SET_PED_COMBAT_ATTRIBUTES, &[h.0, h.1, 46, 1])?;
            let _ = maybe("SET_PED_COMBAT_ATTRIBUTES", nat::SET_PED_COMBAT_ATTRIBUTES, &[h.0, h.1, 5, 1])?;
            call("TASK_COMBAT_PED", nat::TASK_COMBAT_PED, &[h.0, h.1, me.0, me.1, 0, 0, 0, 0])?;
        }
        Reaction::Flee => {
            call("TASK_FLEE_PED", nat::TASK_FLEE_PED, &[h.0, h.1, me.0, me.1, 0, 0])?;
        }
        Reaction::Cower => {
            call("TASK_COWER", nat::TASK_COWER, &[h.0, h.1, COWER_MS, me.0, me.1, 0])?;
        }
        Reaction::Call => {
            // on the phone a little longer than the call takes, so the scenario does not end before the police are told
            let ms = hl::CALL_MS + 4_000;
            call("TASK_START_SCENARIO_IN_PLACE_HASH", nat::TASK_START_SCENARIO_IN_PLACE_HASH, &[h.0, h.1, SCENARIO_STAND_CELLPHONE, ms, 1, 0, u64::from((-1.0f32).to_bits()), 0])?;
        }
        Reaction::Stare => {
            call("TASK_TURN_PED_TO_FACE_ENTITY", nat::TASK_TURN_PED_TO_FACE_ENTITY, &[h.0, h.1, me.0, me.1, STARE_MS, 0, 0, 0])?;
            if cfg.unverified {
                // UNVERIFIED native (see nat::REACT_TO_PED): refused is fine, a fault is a fault
                maybe("_REACT_TO_PED", nat::REACT_TO_PED, &[h.0, h.1, me.0, me.1, 0, 0])?;
            }
        }
    }
    Ok(())
}

fn coords(h: H) -> R<[f32; 3]> {
    let r = call("GET_ENTITY_COORDS", nat::GET_ENTITY_COORDS, &[h.0, h.1, 0])?;
    Ok(crate::furry_aggro_logic::coords_from_cells(r[0], r[1]))
}

/// The nearby peds as candidates: full facts for those within the relevant active radius; tracked ones farther
/// get a bare entry (distance only) so the machine can clear them.
fn nearby(st: &mut State, cfg: &hl::Config, me: H) -> R<Vec<Cand>> {
    let pos = coords(me)?;
    #[repr(C, align(16))]
    struct NearbyBuf([u64; 8]);
    let mut buf = NearbyBuf([0u64; 8]);
    call("GET_PED_NEARBY_PEDS", nat::GET_PED_NEARBY_PEDS, &[me.0, me.1, buf.0.as_mut_ptr() as u64, 0xFFFF_FFFF])?;
    // SAFETY: our own 16-byte aligned buffer; the title wrote its first cell behind the compiler's back
    let arr = unsafe { std::ptr::read_volatile(buf.0.as_ptr()) } as usize;
    let count = if arr < 0x10000 { None } else { crate::mem::u64(arr + 0x10) };
    let Some(count) = count.filter(|c| *c <= MAX_ARRAY) else {
        log_ev(st, "furry_hostility_nearby_unreadable", format!("array=0x{arr:x}"));
        return Ok(Vec::new());
    };
    let n = count as usize;
    if n == 0 {
        return Ok(Vec::new());
    }
    let mut raw = vec![0u8; n * 16];
    if !crate::mem::bytes(arr + 0x28, &mut raw) {
        log_ev(st, "furry_hostility_nearby_unreadable", format!("array=0x{arr:x} count={count}"));
        return Ok(Vec::new());
    }
    let far = cfg.npc_radius_m.max(cfg.police_radius_m) + hl::HYSTERESIS_M;
    let max_active_r = (if cfg.npc_on() { cfg.npc_radius_m } else { 0.0 })
        .max(if cfg.police_on() { cfg.police_radius_m } else { 0.0 });
    let tracked = st.m.tasked();
    // busy lock: no scan this tick rather than risk tasking the copy
    let Some(ours) = crate::preview_copy::own_peds_checked() else { return Ok(Vec::new()) };
    let base_addr = base();
    let any_copy_ptr = (crate::preview_copy::COPY_PED.load(Acquire)
        | crate::preview_copy::PARLOR_PED.load(Acquire)
        | crate::preview_copy::PARKED_COPY_PED.load(Acquire)
        | crate::preview_copy::PARKED_PARLOR_PED.load(Acquire))
        != 0;
    let partner = maybe("VI_GET_SECONDARY_PLAYER_PED", nat::GET_SECONDARY_PLAYER_PED, &[])?.map(|r| (r[0], r[1])).filter(|h| (h.0 | h.1) != 0);
    let mut out: Vec<Cand> = Vec::new();
    for i in 0..n {
        let slot = &raw[i * 16..(i + 1) * 16];
        let a = u64::from_le_bytes(slot[0..8].try_into().unwrap());
        let b = u64::from_le_bytes(slot[8..16].try_into().unwrap());
        let h: H = (a, b);
        if (a | b) == 0 || h == me || out.iter().any(|c| c.h == h) {
            continue;
        }
        let is_tracked = tracked.contains(&h);
        if i >= MAX_EXAMINED && !is_tracked {
            continue;
        }
        if !yes("DOES_ENTITY_EXIST", nat::DOES_ENTITY_EXIST, &[a, b])? || !yes("IS_ENTITY_A_PED", nat::IS_ENTITY_A_PED, &[a, b])? {
            continue;
        }
        let dist_m = hl_dist(pos, coords(h)?);
        let mut c = Cand::street(h, dist_m);
        if !is_tracked && dist_m > max_active_r {
            continue;
        }
        if dist_m > far {
            out.push(c); // the machine clears it (left the radius)
            continue;
        }
        c.player_or_protagonist = Some(h) == partner || yes("IS_PED_A_PLAYER", nat::IS_PED_A_PLAYER, &[a, b])?;
        c.ours = ours.contains(&h)
            || (any_copy_ptr && crate::preview_copy::is_our_ped(crate::preview_copy::ped_ptr(base_addr, h, 0)));
        c.dead = yes("IS_ENTITY_DEAD", nat::IS_ENTITY_DEAD, &[a, b])?;
        c.human = yes("IS_PED_HUMAN", nat::IS_PED_HUMAN, &[a, b])?;
        if c.player_or_protagonist || c.ours || c.dead || !c.human {
            if is_tracked {
                out.push(c); // not eligible: the machine clears it if it was ours
            }
            continue;
        }
        let only_cop_relevant = !is_tracked && (!cfg.npc_on() || dist_m > cfg.npc_radius_m);
        let mut model_opt = None;
        if only_cop_relevant {
            let (is_cop, native, group) = check_cop_raw(h)?;
            if !is_cop {
                continue;
            }
            let model = call("GET_ENTITY_MODEL", nat::GET_ENTITY_MODEL, &[a, b])?[0];
            model_opt = Some(model);
            log_cop_model(st, model, is_cop, native, group);
            c.cop = true;
        }
        let model = match model_opt {
            Some(m) => m,
            None => call("GET_ENTITY_MODEL", nat::GET_ENTITY_MODEL, &[a, b])?[0],
        };
        // owner rule: a known child signifier (cac_core::people child model list) is never touched
        c.child = cac_core::people::is_child_model(model);
        let pop = call("GET_ENTITY_POPULATION_TYPE", nat::GET_ENTITY_POPULATION_TYPE, &[a, b])?[0] as u32;
        c.street = (1..=5).contains(&pop);
        if c.child || !c.street {
            if is_tracked {
                out.push(c);
            }
            continue;
        }
        if !only_cop_relevant {
            c.cop = cop(st, h, model)?;
        }
        if !is_tracked {
            let relevant = if c.cop {
                cfg.police_on() && dist_m <= cfg.police_radius_m
            } else {
                cfg.npc_on() && dist_m <= cfg.npc_radius_m
            };
            if !relevant {
                continue;
            }
        }
        c.story = story(h)?;
        if c.story {
            if is_tracked {
                out.push(c);
            }
            continue;
        }
        if yes("IS_PED_IN_ANY_VEHICLE", nat::IS_PED_IN_ANY_VEHICLE, &[a, b, 0, 0, 0])? {
            let veh = maybe("GET_VEHICLE_PED_IS_IN", nat::GET_VEHICLE_PED_IS_IN, &[a, b, 0])?.map(|r| (r[0], r[1])).filter(|v| (v.0 | v.1) != 0);
            let stopped = match veh {
                Some(v) => maybe("IS_VEHICLE_STOPPED", nat::IS_VEHICLE_STOPPED, &[v.0, v.1])?.is_some_and(|r| r[0] as u32 != 0),
                None => false,
            };
            c.in_moving_vehicle = !stopped;
        }
        if c.in_moving_vehicle {
            if is_tracked {
                out.push(c);
            }
            continue;
        }
        c.armed = if c.cop { false } else { maybe("IS_PED_ARMED", nat::IS_PED_ARMED, &[a, b, ARMED_FLAGS])?.is_some_and(|r| r[0] as u32 != 0) };
        c.in_combat = yes("IS_PED_IN_COMBAT", nat::IS_PED_IN_COMBAT, &[a, b, me.0, me.1])?;
        let radius = if c.cop { cfg.police_radius_m } else { cfg.npc_radius_m };
        c.los = dist_m <= radius && yes("HAS_ENTITY_CLEAR_LOS_TO_ENTITY", nat::HAS_ENTITY_CLEAR_LOS_TO_ENTITY, &[a, b, me.0, me.1, 0, 0])?;
        out.push(c);
    }
    Ok(out)
}

fn hl_dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    crate::furry_aggro_logic::dist2(a, b).sqrt()
}

/// fur_hostility's tasked peds right now (menu_calm leaves them alone); None when the state cannot be read this moment.
pub(crate) fn tasked_peds() -> Option<Vec<H>> {
    let slot = STATE.try_lock().ok()?;
    Some(slot.as_ref().map(|st| st.m.tasked()).unwrap_or_default())
}

/// `story` for menu_calm: None on a fault (the caller then treats the ped as a story ped and leaves it alone).
pub(crate) fn is_story_ped(h: H) -> Option<bool> {
    story(h).ok()
}

/// Still a street ped (population type 1..5, not a story character): ours to clear or release (menu_calm too). Any
/// fault or refusal = no.
pub(crate) fn still_street(h: H) -> bool {
    let street = call("GET_ENTITY_POPULATION_TYPE", nat::GET_ENTITY_POPULATION_TYPE, &[h.0, h.1]).is_ok_and(|r| (1..=5).contains(&(r[0] as u32)));
    street && story(h).is_ok_and(|s| !s)
}

/// A story character: perschar index with a character hash (target.rs char_of, Kerosene game.cpp npcRefused).
/// Fails closed (returns true) if VISE refuses either lookup so story/perschar NPCs are never treated as street peds.
fn story(h: H) -> R<bool> {
    let Some(pc) = maybe("GET_PERSCHAR_INDEX_FROM_PED_INDEX", nat::GET_PERSCHAR_INDEX_FROM_PED_INDEX, &[h.0, h.1])? else {
        return Ok(true);
    };
    if (pc[0] | pc[1]) == 0 {
        return Ok(false);
    }
    Ok(maybe("VI_GET_PERSCHAR_CHARACTER_HASH", nat::PERSCHAR_CHARACTER_HASH, &[pc[0], pc[1]])?.is_none_or(|r| r[0] as u32 != 0))
}

fn check_cop_raw(h: H) -> R<(bool, Option<bool>, Option<u32>)> {
    let native = maybe("_IS_PED_A_COP", nat::IS_PED_A_COP, &[h.0, h.1])?.map(|r| r[0] as u32 != 0);
    let group = maybe("GET_PED_RELATIONSHIP_GROUP_HASH", nat::GET_PED_RELATIONSHIP_GROUP_HASH, &[h.0, h.1])?.map(|r| r[0] as u32);
    Ok((native == Some(true) || group == Some(COP_GROUP), native, group))
}

fn log_cop_model(st: &mut State, model: u64, is: bool, native: Option<bool>, group: Option<u32>) {
    if (is || native.is_none()) && !st.cop_models.contains(&model) && st.cop_models.len() < 64 {
        st.cop_models.push(model);
        let line = format!("model=0x{model:016x} is_ped_a_cop={} group={} cop={is}", native.map_or("unavailable".into(), |n| n.to_string()), group.map_or("unavailable".into(), |g| format!("{g:08x}")));
        crate::log(&format!("furry_hostility_cop_model: {line}"));
        crate::probe_live::emit_ext("furry_hostility_cop_model", &[("detail", line)]);
    }
}

/// Police: _IS_PED_A_COP (UNVERIFIED meaning) or the COP relationship group (Kerosene, seen in game). One log line per
/// model with both answers, for the live check.
fn cop(st: &mut State, h: H, model: u64) -> R<bool> {
    let (is, native, group) = check_cop_raw(h)?;
    log_cop_model(st, model, is, native, group);
    Ok(is)
}
