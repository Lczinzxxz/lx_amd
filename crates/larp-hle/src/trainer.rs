//! The trainer (F10 > Trainer): switches and one-shot actions on the player,
//! their vehicle, the police, the world and teleports, build 1.0.2.1 only.
//!
//! Everything it does is a call of the title's own script functions, made
//! after the script update on the title's script thread (`crate::scripthook`).
//! Each function is called by its RVA in 1.0.2.1 once the hash its
//! argument-count guard names matched ([`install`]); a function that does
//! not match is never called, and the actions that need it do nothing.
//!
//! - A switch ([`Def::toggle`]) is put on when it is turned on and again
//!   every two seconds while it is on (or every update, for the ones the
//!   title resets each frame), and put back when it is turned off.
//! - An action runs once, at the next script update after it was asked for
//!   (F10, a key, or a pad binding: [`fire`]).
//!
//! The switches' states and the keys bound to the actions are kept in
//! `trainer.ini` beside `settings.ini` (`crate::settings`'s trainer rows):
//! [`config_text`] and [`parse_config`].
//!
//! Ported (credited in NOTICE.md, GPL-3.0-or-later): the options, the script
//! functions each one calls and their arguments, the flags and values used.

use std::cell::RefCell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::scripthook::{self, Native};

/// Where a row is in F10's Trainer tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Player,
    Police,
    Vehicle,
    World,
    Teleport,
}

impl Section {
    pub const ALL: [Section; 5] = [Section::Player, Section::Police, Section::Vehicle, Section::World, Section::Teleport];

    /// The section's locale key.
    pub fn locale_key(self) -> &'static str {
        match self {
            Section::Player => "trainer.section.player",
            Section::Police => "trainer.section.police",
            Section::Vehicle => "trainer.section.vehicle",
            Section::World => "trainer.section.world",
            Section::Teleport => "trainer.section.teleport",
        }
    }
}

/// One option: its key (in `trainer.ini`, the locale keys
/// `trainer.<key>.label` / `.about`, and pad bindings' `trainer:<key>`), its
/// section and whether it is a switch (else a one-shot action).
#[derive(Clone, Copy, Debug)]
pub struct Def {
    pub key: &'static str,
    pub section: Section,
    pub toggle: bool,
}

const fn t(key: &'static str, section: Section) -> Def {
    Def { key, section, toggle: true }
}

const fn a(key: &'static str, section: Section) -> Def {
    Def { key, section, toggle: false }
}

use Section::{Player as P, Police as C, Teleport as T, Vehicle as V, World as W};

/// Every option, in F10's order.
pub const ACTIONS: &[Def] = &[
    t("invincible", P),
    a("heal", P),
    t("infinite_stamina", P),
    t("infinite_ammo", P),
    t("no_ragdoll", P),
    t("no_fall_damage", P),
    t("infinite_focus", P),
    t("fast_regen", P),
    t("bulletproof", P),
    t("fireproof", P),
    t("explosion_proof", P),
    t("stagger_proof", P),
    t("never_drown", P),
    t("see_through", P),
    t("one_hit_kill", P),
    t("fire_ammo", P),
    t("explosive_ammo", P),
    a("clear_wanted", C),
    a("wanted_up", C),
    a("max_wanted", C),
    t("never_wanted", C),
    t("police_ignore", C),
    t("everyone_ignores", C),
    t("no_random_police", C),
    a("fix_vehicle", V),
    a("flip", V),
    a("boost", V),
    a("refuel", V),
    a("make_filthy", V),
    t("invincible_vehicle", V),
    t("auto_repair", V),
    t("always_clean", V),
    t("infinite_fuel", V),
    t("unlimited_nitrous", V),
    a("time_forward", W),
    a("time_back", W),
    t("freeze_time", W),
    a("weather_next", W),
    a("weather_prev", W),
    t("no_rain", W),
    t("slow_motion", W),
    t("keep_area_clear", W),
    t("no_trains", W),
    t("no_boats", W),
    t("blackout", W),
    t("thermal_vision", W),
    a("waypoint", T),
    a("forward", T),
    a("up", T),
    a("go_back", T),
];

const _: () = assert!(ACTIONS.len() <= 64, "the switches are bits of a u64");

/// An option's index by its key.
pub fn action_index(key: &str) -> Option<usize> {
    let key = key.trim();
    ACTIONS.iter().position(|d| d.key.eq_ignore_ascii_case(key))
}

fn idx(key: &str) -> usize {
    action_index(key).expect("a trainer option")
}

/// The weathers the weather actions step through: the title's own first.
pub const WEATHERS: [&str; 21] = [
    "", "am_sunny", "am_clear", "am_clouds", "am_overcast_light", "am_overcast", "am_misty", "am_fog", "am_drizzle",
    "am_rain", "am_heavyrain", "am_hail", "am_thunder", "thunderstorm", "am_hurricane", "sandstorm", "sleet",
    "snowlight", "snow", "blizzard", "am_clear",
];
/// How many of [`WEATHERS`] are stepped through (the last is "no rain"'s).
const WEATHER_STEPS: usize = 20;

// --- State shared with the input and menu threads ---

/// The script functions matched and the update hooked.
static READY: AtomicBool = AtomicBool::new(false);
/// The switches wanted on, bit per [`ACTIONS`] index.
static ON: AtomicU64 = AtomicU64::new(0);
/// The actions asked for and not run yet, bit per index.
static ASKED: AtomicU64 = AtomicU64::new(0);
/// The key bound to each option (a Windows virtual key; 0: none).
static KEYS: [AtomicU8; 64] = [const { AtomicU8::new(0) }; 64];
/// The weather picked by the weather actions (an index into [`WEATHERS`]).
static WEATHER: AtomicUsize = AtomicUsize::new(0);
/// What the last action did, for F10.
static LAST: Mutex<String> = Mutex::new(String::new());
/// Keys held at the last poll.
static KEYS_DOWN: Mutex<Vec<u8>> = Mutex::new(Vec::new());
/// Script functions that matched, bit per [`N`].
static MATCHED: [AtomicBool; COUNT] = [const { AtomicBool::new(false) }; COUNT];

/// Whether the trainer can act (build 1.0.2.1, the script update hooked).
pub fn ready() -> bool {
    READY.load(Ordering::Acquire)
}

/// Whether the trainer was asked for (`LARP_F10_TRAINER=1`, off unless set:
/// without it there is no Trainer tab, no `trainer.ini` read and no script hook
/// for it). `LARP_TRAINER` is something else (the page an external menu shares).
pub fn wanted() -> bool {
    static ON: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| std::env::var("LARP_F10_TRAINER").is_ok_and(|v| v.trim() == "1"));
    *ON
}

/// Checks the trainer's script functions (after `scripthook::install`).
pub fn install() {
    if !wanted() {
        return;
    }
    if !scripthook::hooked() {
        tracing::info!("trainer: off (the script update is not hooked; build 1.0.2.1 only)");
        return;
    }
    let mut missing = 0;
    for (i, native) in TABLE.iter().enumerate() {
        let ok = scripthook::check(std::slice::from_ref(native));
        MATCHED[i].store(ok, Ordering::Relaxed);
        missing += usize::from(!ok);
    }
    // Without the player there is nothing to act on.
    if !MATCHED[N::PlayerPedId as usize].load(Ordering::Relaxed) {
        tracing::warn!("trainer: off (the player function did not match)");
        return;
    }
    READY.store(true, Ordering::Release);
    tracing::info!(functions = COUNT, missing, "trainer: on");
}

/// Whether switch `i` is on.
pub fn is_on(i: usize) -> bool {
    ON.load(Ordering::Relaxed) >> i & 1 == 1
}

/// Turns switch `i` on or off.
pub fn set_on(i: usize, on: bool) {
    if ACTIONS.get(i).is_some_and(|d| d.toggle) {
        if on {
            ON.fetch_or(1 << i, Ordering::Relaxed);
        } else {
            ON.fetch_and(!(1 << i), Ordering::Relaxed);
        }
    }
}

/// The switches on, as bits.
pub fn switches() -> u64 {
    ON.load(Ordering::Relaxed)
}

/// Sets every switch from bits (only the switches' bits are kept).
pub fn set_switches(bits: u64) {
    ON.store(bits & toggle_mask(), Ordering::Relaxed);
}

fn toggle_mask() -> u64 {
    ACTIONS.iter().enumerate().filter(|(_, d)| d.toggle).fold(0, |m, (i, _)| m | 1 << i)
}

/// Runs option `i`: a switch is flipped, an action asked for (it runs at the
/// next script update). Safe from any thread; does nothing for an unknown `i`.
pub fn fire(i: usize) {
    let Some(d) = ACTIONS.get(i) else { return };
    if d.toggle {
        let was = ON.fetch_xor(1 << i, Ordering::Relaxed) >> i & 1 == 1;
        note(format!("{} {}", d.key, if was { "off" } else { "on" }));
    } else {
        ASKED.fetch_or(1 << i, Ordering::Relaxed);
    }
}

fn note(text: String) {
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = text;
}

/// What the last action did (its locale key, or a switch's key and state).
pub fn last() -> String {
    LAST.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The key bound to option `i` (0: none).
pub fn key(i: usize) -> u8 {
    KEYS.get(i).map_or(0, |k| k.load(Ordering::Relaxed))
}

/// Binds `vk` (0: none) to option `i`; a key bound to another option leaves it.
pub fn set_key(i: usize, vk: u8) {
    if i >= ACTIONS.len() {
        return;
    }
    if vk != 0 {
        for (j, k) in KEYS.iter().enumerate().take(ACTIONS.len()) {
            if j != i && k.load(Ordering::Relaxed) == vk {
                k.store(0, Ordering::Relaxed);
            }
        }
    }
    KEYS[i].store(vk, Ordering::Relaxed);
}

/// One poll of the keyboard (`down`: the keys held): a bound key's press runs
/// its option. Returns the bound keys held, which the title is not given.
/// While `menu_open` nothing runs and nothing is taken.
pub fn key_poll(down: &[u8], menu_open: bool) -> Vec<u8> {
    let bound: Vec<(usize, u8)> = (0..ACTIONS.len()).map(|i| (i, key(i))).filter(|&(_, k)| k != 0).collect();
    let mut before = KEYS_DOWN.lock().unwrap_or_else(|e| e.into_inner());
    if menu_open || bound.is_empty() {
        *before = down.to_vec();
        return Vec::new();
    }
    let (fired, taken) = key_edges(&bound, &before, down);
    *before = down.to_vec();
    drop(before);
    for i in fired {
        fire(i);
    }
    taken
}

/// The options whose key went down since `before`, and the bound keys held.
fn key_edges(bound: &[(usize, u8)], before: &[u8], down: &[u8]) -> (Vec<usize>, Vec<u8>) {
    let fired = bound.iter().filter(|(_, k)| down.contains(k) && !before.contains(k)).map(|&(i, _)| i).collect();
    let taken = bound.iter().map(|&(_, k)| k).filter(|k| down.contains(k)).collect();
    (fired, taken)
}

/// `trainer.ini`'s text: each switch's state and each option's key.
pub fn config_text(switches: u64, keys: &[u8], key_name: impl Fn(u8) -> String) -> String {
    let mut out = String::from("; Larp's trainer (F10 > Trainer): switches, then the key of each option.\n[switches]\n");
    for (i, d) in ACTIONS.iter().enumerate().filter(|(_, d)| d.toggle) {
        out.push_str(&format!("{} = {}\n", d.key, if switches >> i & 1 == 1 { "on" } else { "off" }));
    }
    out.push_str("[keys]\n");
    for (i, d) in ACTIONS.iter().enumerate() {
        let k = keys.get(i).copied().unwrap_or(0);
        out.push_str(&format!("{} = {}\n", d.key, if k == 0 { "none".to_owned() } else { key_name(k) }));
    }
    out
}

/// Reads `trainer.ini`'s text: the switches on and each option's key (unknown
/// keys and values are passed over; a key given twice stays on the last).
pub fn parse_config(text: &str, parse_key: impl Fn(&str) -> Option<u8>) -> (u64, Vec<u8>) {
    let mut on = 0u64;
    let mut keys = vec![0u8; ACTIONS.len()];
    let mut section = "";
    for line in text.trim_start_matches('\u{FEFF}').lines() {
        let line = line.split([';', '#']).next().unwrap_or("").trim();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = if name.trim().eq_ignore_ascii_case("keys") { "keys" } else { "switches" };
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let Some(i) = action_index(k) else { continue };
        let v = v.trim();
        if section == "keys" {
            let vk = if v.is_empty() || v.eq_ignore_ascii_case("none") { 0 } else { parse_key(v).unwrap_or(0) };
            if vk != 0 {
                keys.iter_mut().filter(|x| **x == vk).for_each(|x| *x = 0);
            }
            keys[i] = vk;
        } else if ACTIONS[i].toggle {
            match v.to_ascii_lowercase().as_str() {
                "on" | "1" | "true" | "yes" => on |= 1 << i,
                "off" | "0" | "false" | "no" => on &= !(1 << i),
                _ => {}
            }
        }
    }
    (on, keys)
}

/// Puts a read `trainer.ini` in place.
pub fn apply_config(switches: u64, keys: &[u8]) {
    set_switches(switches);
    for (i, k) in KEYS.iter().enumerate() {
        k.store(keys.get(i).copied().unwrap_or(0), Ordering::Relaxed);
    }
}

/// The weather picked by the weather actions (an index into [`WEATHERS`]).
pub fn weather() -> usize {
    WEATHER.load(Ordering::Relaxed)
}

/// The weather `steps` from `from` (backwards when `back`), among the ones
/// stepped through.
fn step_weather(from: usize, back: bool) -> usize {
    let from = from % WEATHER_STEPS;
    if back { (from + WEATHER_STEPS - 1) % WEATHER_STEPS } else { (from + 1) % WEATHER_STEPS }
}

/// The hour after (or before) `hour`.
fn step_hour(hour: i32, back: bool) -> i32 {
    (hour + if back { 23 } else { 1 }).rem_euclid(24)
}

/// The title's 32-bit name hash.
pub fn joaat(s: &str) -> u32 {
    let mut h: u32 = 0;
    for &c in s.as_bytes() {
        h = h.wrapping_add(u32::from(c.to_ascii_lowercase()));
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

// --- On the script thread ---

const INFINITE_STAMINA_FLAG: u64 = 540;
const DROWNS_IN_WATER_FLAG: u64 = 211;
const FALL_DAMAGE_TYPE: u64 = 10;
const FALL_SCALE_DEFAULT: f32 = 15.0;
const REGEN_MULT: f32 = 8.0;
const SLOWMO_SCALE: f32 = 0.4;
const ALL_RAGDOLL_BLOCKS: u64 = 0x2_f7f7;
const NITROUS_KIT: u64 = 0x587b_20f4;
const SEE_THROUGH_ALPHA: u64 = 110;
const DAMAGE_TYPES: u64 = 19;
const ONE_HIT_DAMAGE: f32 = 100.0;
const BULLET_PROOF: u64 = 1;
const FIRE_PROOF: u64 = 2;
const EXPLOSION_PROOF: u64 = 4;
const MAX_WANTED: u64 = 6;
const BOOST_SPEED: f32 = 45.0;
const FORWARD_METRES: f32 = 50.0;
const UP_METRES: f32 = 20.0;
/// How often a switch that the title may undo is put on again.
const STICKY: Duration = Duration::from_secs(2);

fn f(x: f32) -> u64 {
    u64::from(x.to_bits())
}

fn v3(p: [f32; 3]) -> [u64; 2] {
    [u64::from(p[0].to_bits()) | u64::from(p[1].to_bits()) << 32, u64::from(p[2].to_bits())]
}

fn to_v3(r: &[u64]) -> [f32; 3] {
    [f32::from_bits(r[0] as u32), f32::from_bits((r[0] >> 32) as u32), f32::from_bits(r[1] as u32)]
}

fn truthy(r: Option<[u64; 4]>) -> bool {
    r.is_some_and(|r| r[0] & 0xff != 0)
}

/// Calls `n` if it matched.
fn call(n: N, args: &[u64]) -> Option<[u64; 4]> {
    if !MATCHED[n as usize].load(Ordering::Relaxed) {
        return None;
    }
    // SAFETY: only from `tick`, on the script thread after its update, and the
    // function's hash matched in `install`.
    Some(unsafe { scripthook::call(TABLE[n as usize], args) })
}

/// Calls `n` on entity `e` (its two handle words first).
fn ent(n: N, e: [u64; 2], rest: &[u64]) -> Option<[u64; 4]> {
    let mut args = Vec::with_capacity(2 + rest.len());
    args.extend_from_slice(&e);
    args.extend_from_slice(rest);
    call(n, &args)
}

/// What a script update sees.
struct Ctx {
    ped: [u64; 2],
    player: u64,
    veh: Option<[u64; 2]>,
}

impl Ctx {
    /// The vehicle when the player is in one, else the player.
    fn carried(&self) -> [u64; 2] {
        self.veh.unwrap_or(self.ped)
    }
}

/// A waypoint teleport in progress: it takes several updates (the ground
/// must load where the entity goes).
struct Landing {
    e: [u64; 2],
    car: bool,
    x: f32,
    y: f32,
    home: [f32; 3],
    started: Instant,
    step: usize,
    step_at: Instant,
    ground: Option<(f32, Instant)>,
}

/// Heights tried while the ground loads, and how long each.
const LANDING_STEPS: [(f32, u64); 7] = [(40.0, 1400), (140.0, 700), (8.0, 700), (280.0, 600), (450.0, 600), (650.0, 600), (850.0, 600)];
const LANDING_BUDGET: Duration = Duration::from_secs(10);
const LANDING_SETTLE: Duration = Duration::from_millis(600);

#[derive(Default)]
struct Thread {
    /// The switches put on at the last update.
    done: u64,
    sticky_at: Option<Instant>,
    landing: Option<Landing>,
    back: Option<[f32; 3]>,
    weather_seen: u32,
    weather_check: Option<Instant>,
}

thread_local! {
    static THREAD: RefCell<Thread> = RefCell::new(Thread::default());
}

/// After each script update (`crate::scripthook`): the switches and the
/// actions asked for.
pub(crate) fn tick() {
    if !ready() {
        return;
    }
    let on = ON.load(Ordering::Relaxed);
    let asked = ASKED.swap(0, Ordering::Relaxed);
    THREAD.with(|t| {
        let mut t = t.borrow_mut();
        if on == 0 && t.done == 0 && asked == 0 && t.landing.is_none() && WEATHER.load(Ordering::Relaxed) == 0 {
            return;
        }
        let Some(p) = call(N::PlayerPedId, &[]) else { return };
        let ped = [p[0], p[1]];
        if ped == [0, 0] {
            return;
        }
        let player = call(N::GetPlayerIndex, &[]).map_or(0, |r| r[0]);
        let veh = call(N::GetVehiclePedIsUsing, &[ped[0], ped[1], 0]).map(|r| [r[0], r[1]]).filter(|v| *v != [0, 0]);
        let c = Ctx { ped, player, veh };
        let now = Instant::now();
        let slow = t.sticky_at.is_none_or(|at| now.duration_since(at) >= STICKY);
        if slow {
            t.sticky_at = Some(now);
        }
        for i in 0..ACTIONS.len() {
            if asked >> i & 1 == 1 {
                let text = run(&mut t, &c, ACTIONS[i].key);
                note(text.to_owned());
            }
        }
        for (i, d) in ACTIONS.iter().enumerate().filter(|(_, d)| d.toggle) {
            let (want, have) = (on >> i & 1 == 1, t.done >> i & 1 == 1);
            if want {
                apply(d.key, &c, !have, slow, on);
            } else if have {
                restore(d.key, &c, on);
            }
        }
        t.done = on;
        hold_weather(&mut t, now);
        landing_step(&mut t, now);
    });
}

fn proofs(on: u64) -> u64 {
    [("bulletproof", BULLET_PROOF), ("fireproof", FIRE_PROOF), ("explosion_proof", EXPLOSION_PROOF)]
        .iter()
        .filter(|(k, _)| on >> idx(k) & 1 == 1)
        .fold(0, |m, (_, b)| m | b)
}

fn law() -> u64 {
    u64::from(joaat("law"))
}

fn damage(ped: [u64; 2], x: f32) {
    for ty in 0..DAMAGE_TYPES {
        ent(N::SetDamageModifierForDamageType, ped, &[ty, f(x)]);
    }
}

const PED_DENSITY: [N; 3] = [N::SetPedDensityMultiplierThisFrame, N::SetAmbientPedDensityMultiplierThisFrame, N::SetScenarioPedDensityMultiplierThisFrame];
const TRAFFIC_DENSITY: [N; 3] = [N::SetVehicleDensityMultiplierThisFrame, N::SetRandomVehicleDensityMultiplierThisFrame, N::SetVehicleDensityMultiplierOnRoadsThisFrame];
const DIRT: [N; 4] = [N::SetVehicleDirtLevel, N::SetVehicleMudLevel, N::SetInteriorDirtLevel, N::SetVehicleWetLevel];

fn clear_sky() {
    call(N::SetWeatherType, &[u64::from(joaat("am_clear")), 1, 1, 0, f(0.0), 0, 1]);
    call(N::SetWeatherTypeFrozen, &[1]);
}

/// A switch, on: `first` when it was just turned on, `slow` every [`STICKY`].
fn apply(key: &str, c: &Ctx, first: bool, slow: bool, on: u64) {
    let sticky = first || slow;
    match key {
        "invincible" if sticky => drop(ent(N::SetEntityInvincible, c.ped, &[1])),
        "infinite_stamina" if sticky => drop(ent(N::SetPedConfigFlag, c.ped, &[INFINITE_STAMINA_FLAG, 1])),
        "infinite_ammo" if sticky => drop(ent(N::SetPedInfiniteAmmoAllWeapons, c.ped, &[1])),
        "no_ragdoll" if sticky => drop(ent(N::SetPedCanRagdoll, c.ped, &[0])),
        "no_fall_damage" if sticky => {
            call(N::SetPlayerDefenseTypeModifier, &[c.player, FALL_DAMAGE_TYPE, f(0.0)]);
            ent(N::SetPedFallDamageScale, c.ped, &[f(-1.0)]);
        }
        "infinite_focus" => drop(ent(N::SetSpecialAbilityMeter, c.ped, &[0, f(1.0)])),
        "fast_regen" if sticky => drop(call(N::SetPlayerHealthRechargeMultiplier, &[c.player, f(REGEN_MULT)])),
        "bulletproof" | "fireproof" | "explosion_proof" if sticky => drop(ent(N::SetEntityProofs, c.ped, &[proofs(on), 0])),
        "stagger_proof" if sticky => {
            ent(N::SetRagdollBlockingFlags, c.ped, &[ALL_RAGDOLL_BLOCKS]);
            ent(N::SetPedCanRagdollFromPlayerImpact, c.ped, &[0]);
        }
        "never_drown" if sticky => drop(ent(N::SetPedConfigFlag, c.ped, &[DROWNS_IN_WATER_FLAG, 0])),
        "see_through" if sticky => drop(ent(N::SetEntityAlpha, c.ped, &[SEE_THROUGH_ALPHA, 0])),
        "one_hit_kill" if sticky => damage(c.ped, ONE_HIT_DAMAGE),
        "fire_ammo" if sticky => drop(call(N::SetFireAmmo, &[c.player, 1])),
        "explosive_ammo" if sticky => drop(call(N::SetExplosiveAmmo, &[c.player, 1])),
        "never_wanted" if sticky => {
            call(N::SetMaxWantedLevel, &[0]);
            if first {
                ent(N::ClearPlayerWantedLevel, c.ped, &[]);
            }
        }
        "police_ignore" if sticky => {
            ent(N::AbsolvePedByFaction, c.ped, &[law(), 1]);
            ent(N::SetWantedActionInhibited, c.ped, &[1]);
        }
        "everyone_ignores" if sticky => drop(ent(N::SetEveryoneIgnorePlayer, c.ped, &[1])),
        "no_random_police" if sticky => drop(call(N::SetCreateRandomCops, &[0])),
        "invincible_vehicle" if sticky => {
            if let Some(v) = c.veh {
                ent(N::SetEntityInvincible, v, &[1]);
                ent(N::SetVehicleStrong, v, &[1]);
                ent(N::SetVehicleTyresCanBurst, v, &[0]);
            }
        }
        "auto_repair" if slow => {
            if let Some(v) = c.veh {
                ent(N::SetVehicleFixed, v, &[]);
            }
        }
        "always_clean" if sticky => {
            if let Some(v) = c.veh {
                ent(N::ResetAllVehicleDirt, v, &[]);
                ent(N::RemoveDecalsFromVehicle, v, &[]);
                for n in DIRT {
                    ent(n, v, &[f(0.0)]);
                }
            }
        }
        "infinite_fuel" if slow => {
            if let Some(v) = c.veh {
                ent(N::SetPetrolLevelFraction, v, &[f(1.0)]);
            }
        }
        "unlimited_nitrous" => {
            if let Some(v) = c.veh {
                if !truthy(ent(N::HasNitrous, v, &[])) {
                    ent(N::AddVehicleCustomItem, v, &[NITROUS_KIT]);
                }
                ent(N::SetNitrousLevel, v, &[f(1.0)]);
            }
        }
        "freeze_time" if first => drop(call(N::PauseClock, &[1, 0])),
        "no_rain" if first => clear_sky(),
        "no_rain" if slow && call(N::GetRainLevel, &[]).is_some_and(|r| f32::from_bits(r[0] as u32) > 0.01) => clear_sky(),
        "slow_motion" => drop(call(N::SetTimeScale, &[f(SLOWMO_SCALE)])),
        "keep_area_clear" => {
            for n in PED_DENSITY.into_iter().chain(TRAFFIC_DENSITY) {
                call(n, &[f(0.0)]);
            }
        }
        "no_trains" if sticky => drop(call(N::SetRandomTrains, &[0])),
        "no_boats" if sticky => drop(call(N::SetRandomBoats, &[0])),
        "blackout" if sticky => {
            call(N::DisableLodlights, &[1]);
            call(N::DisableVehicleDistantlights, &[1]);
        }
        "thermal_vision" if sticky => drop(call(N::SetThermalVisionActive, &[1])),
        _ => {}
    }
}

/// A switch, turned off: what it changed put back.
fn restore(key: &str, c: &Ctx, on: u64) {
    match key {
        "invincible" => drop(ent(N::SetEntityInvincible, c.ped, &[0])),
        "infinite_stamina" => drop(ent(N::SetPedConfigFlag, c.ped, &[INFINITE_STAMINA_FLAG, 0])),
        "infinite_ammo" => drop(ent(N::SetPedInfiniteAmmoAllWeapons, c.ped, &[0])),
        "no_ragdoll" => drop(ent(N::SetPedCanRagdoll, c.ped, &[1])),
        "no_fall_damage" => {
            ent(N::SetPedFallDamageScale, c.ped, &[f(FALL_SCALE_DEFAULT)]);
            call(N::SetPlayerDefenseTypeModifier, &[c.player, FALL_DAMAGE_TYPE, f(1.0)]);
        }
        "fast_regen" => drop(call(N::SetPlayerHealthRechargeMultiplier, &[c.player, f(1.0)])),
        "bulletproof" | "fireproof" | "explosion_proof" => drop(ent(N::SetEntityProofs, c.ped, &[proofs(on), 0])),
        "stagger_proof" => {
            ent(N::ClearRagdollBlockingFlags, c.ped, &[ALL_RAGDOLL_BLOCKS]);
            ent(N::SetPedCanRagdollFromPlayerImpact, c.ped, &[1]);
        }
        "never_drown" => drop(ent(N::SetPedConfigFlag, c.ped, &[DROWNS_IN_WATER_FLAG, 1])),
        "see_through" => drop(ent(N::ResetEntityAlpha, c.ped, &[])),
        "one_hit_kill" => damage(c.ped, 1.0),
        "fire_ammo" => drop(call(N::SetFireAmmo, &[c.player, 0])),
        "explosive_ammo" => drop(call(N::SetExplosiveAmmo, &[c.player, 0])),
        "never_wanted" => drop(call(N::SetMaxWantedLevel, &[MAX_WANTED])),
        "police_ignore" => {
            ent(N::AbsolvePedByFaction, c.ped, &[law(), 0]);
            ent(N::SetWantedActionInhibited, c.ped, &[0]);
        }
        "everyone_ignores" => drop(ent(N::SetEveryoneIgnorePlayer, c.ped, &[0])),
        "no_random_police" => drop(call(N::SetCreateRandomCops, &[1])),
        "invincible_vehicle" => {
            if let Some(v) = c.veh {
                ent(N::SetEntityInvincible, v, &[0]);
                ent(N::SetVehicleStrong, v, &[0]);
                ent(N::SetVehicleTyresCanBurst, v, &[1]);
            }
        }
        "freeze_time" => drop(call(N::PauseClock, &[0, 0])),
        "no_rain" => drop(call(N::SetWeatherTypeFrozen, &[0])),
        "slow_motion" => drop(call(N::SetTimeScale, &[f(1.0)])),
        "no_trains" => drop(call(N::SetRandomTrains, &[1])),
        "no_boats" => drop(call(N::SetRandomBoats, &[1])),
        "blackout" => {
            call(N::DisableLodlights, &[0]);
            call(N::DisableVehicleDistantlights, &[0]);
        }
        "thermal_vision" => drop(call(N::SetThermalVisionActive, &[0])),
        _ => {}
    }
}

/// A one-shot action; returns its result's locale key.
fn run(t: &mut Thread, c: &Ctx, key: &str) -> &'static str {
    let need_car = |c: &Ctx| c.veh;
    match key {
        "heal" => {
            let Some(max) = ent(N::GetPedMaxHealth, c.ped, &[]).map(|r| u64::from(r[0] as u32)) else { return "trainer.done.not_done" };
            ent(N::SetEntityHealth, c.ped, &[max, 0, 0, 1, 1]);
            "trainer.done.healed"
        }
        "clear_wanted" => {
            clear_wanted(c);
            "trainer.done.wanted_cleared"
        }
        "wanted_up" | "max_wanted" => {
            if is_on(idx("never_wanted")) {
                return "trainer.done.never_wanted_on";
            }
            let now = ent(N::GetPlayerWantedLevel, c.ped, &[]).map_or(0, |r| r[0] as u32 as u64);
            let to = if key == "max_wanted" { MAX_WANTED } else { (now + 1).min(MAX_WANTED) };
            ent(N::SetWantedLevelForPed, c.ped, &[to]);
            "trainer.done.wanted_set"
        }
        "fix_vehicle" | "flip" | "boost" | "refuel" | "make_filthy" => {
            let Some(v) = need_car(c) else { return "trainer.done.no_vehicle" };
            match key {
                "fix_vehicle" => {
                    ent(N::SetVehicleFixed, v, &[]);
                    ent(N::SetVehicleDirtLevel, v, &[f(0.0)]);
                }
                "flip" => {
                    if let Some(r) = ent(N::GetEntityRotation, v, &[2]) {
                        ent(N::SetEntityRotation, v, &[0, r[1] & 0xffff_ffff, 2, 1]);
                    }
                    ent(N::SetVehicleOnGroundProperly, v, &[0, 0, 0]);
                }
                "boost" => drop(ent(N::SetVehicleForwardSpeed, v, &[f(BOOST_SPEED), 0])),
                "refuel" => drop(ent(N::SetPetrolLevelFraction, v, &[f(1.0)])),
                _ => {
                    for n in DIRT {
                        ent(n, v, &[f(1.0)]);
                    }
                }
            }
            "trainer.done.vehicle"
        }
        "time_forward" | "time_back" => {
            let hour = call(N::GetClockHours, &[]).map_or(12, |r| r[0] as u32 as i32);
            call(N::SetClockTime, &[step_hour(hour, key == "time_back") as u32 as u64, 0, 0, 0]);
            "trainer.done.time"
        }
        "weather_next" | "weather_prev" => {
            let to = step_weather(WEATHER.load(Ordering::Relaxed), key == "weather_prev");
            WEATHER.store(to, Ordering::Relaxed);
            t.weather_seen = 0;
            t.weather_check = None;
            if to == 0 {
                call(N::SetWeatherTypeFrozen, &[0]);
                call(N::ClearWeatherTypePersist, &[]);
                call(N::ClearOverrideWeather, &[]);
            } else {
                set_on(idx("no_rain"), false);
            }
            "trainer.done.weather"
        }
        "waypoint" => {
            if t.landing.is_some() {
                return "trainer.done.still_teleporting";
            }
            if !truthy(call(N::IsWaypointActive, &[])) {
                return "trainer.done.no_waypoint";
            }
            let Some(w) = call(N::GetWaypointCoords, &[]).map(|r| to_v3(&r)) else { return "trainer.done.not_done" };
            let e = c.carried();
            let Some(home) = ent(N::GetEntityCoords, e, &[0]).map(|r| to_v3(&r)) else { return "trainer.done.not_done" };
            if !(w[0].is_finite() && w[1].is_finite()) {
                return "trainer.done.no_waypoint";
            }
            t.back = Some(home);
            let now = Instant::now();
            ent(N::FreezeEntityPosition, e, &[1]);
            t.landing = Some(Landing { e, car: c.veh.is_some(), x: w[0], y: w[1], home, started: now, step: 0, step_at: now, ground: None });
            "trainer.done.teleporting"
        }
        "forward" | "up" => {
            let e = c.carried();
            let Some(here) = ent(N::GetEntityCoords, e, &[0]).map(|r| to_v3(&r)) else { return "trainer.done.not_done" };
            let to = if key == "up" {
                [here[0], here[1], here[2] + UP_METRES]
            } else {
                let ahead = v3([0.0, FORWARD_METRES, 0.0]);
                let Some(p) = ent(N::GetOffsetFromEntityInWorldCoords, e, &ahead).map(|r| to_v3(&r)) else { return "trainer.done.not_done" };
                [p[0], p[1], here[2]]
            };
            t.back = Some(here);
            put(e, to);
            if key == "forward" && c.veh.is_some() {
                ent(N::SetVehicleOnGroundProperly, e, &[0, 0, 0]);
            }
            "trainer.done.teleported"
        }
        "go_back" => {
            let Some(to) = t.back else { return "trainer.done.no_back" };
            let e = c.carried();
            let here = ent(N::GetEntityCoords, e, &[0]).map(|r| to_v3(&r));
            put(e, [to[0], to[1], to[2] + 0.3]);
            t.back = here;
            "trainer.done.teleported"
        }
        _ => "trainer.done.not_done",
    }
}

fn put(e: [u64; 2], at: [f32; 3]) {
    let p = v3(at);
    ent(N::SetEntityCoords, e, &[p[0], p[1], 0, 1, 1, 0, f(-1.0)]);
}

fn clear_wanted(c: &Ctx) {
    let (p, law) = (c.ped, law());
    if let Some(id) = ent(N::GetWantedIncidentForPed, p, &[0, 0]).map(|r| r[0] as u32 as i32)
        && id != -1
        && truthy(call(N::IsIncidentValid, &[id as u32 as u64, 0]))
    {
        call(N::DeleteIncident, &[id as u32 as u64]);
    }
    ent(N::ClearPlayerWantedLevel, p, &[]);
    ent(N::ClearPedLawRecordsForFaction, p, &[law, 0, 1]);
    ent(N::DiscardCrimesOfPed, p, &[]);
    ent(N::ClearPedCrimesForFaction, p, &[law, 0, 0]);
    for e in std::iter::once(p).chain(c.veh) {
        for kind in 0..5 {
            ent(N::AbsolvePedCrimes, e, &[kind, 0, 0]);
        }
    }
    if let Some(v) = c.veh {
        ent(N::ClearPedCrimesForFaction, v, &[law, 0, 0]);
    }
    ent(N::ClearCrimeRecordForPed, p, &[1]);
    ent(N::ClearCrimeRecordForPed, p, &[0]);
    ent(N::ClearPedLawJurisdiction, p, &[law]);
    ent(N::AbsolvePedRecognition, p, &[law, p[0], p[1]]);
    ent(N::AbsolvePedFromWitnesses, p, &[0, 0]);
    ent(N::ResetWantedLevelDifficulty, p, &[]);
    call(N::CancelAllPoliceReports, &[]);
}

/// The weather picked is held: put back once a second if the title changed it.
fn hold_weather(t: &mut Thread, now: Instant) {
    let i = WEATHER.load(Ordering::Relaxed);
    if i == 0 || i >= WEATHER_STEPS {
        return;
    }
    if t.weather_check.is_some_and(|at| now.duration_since(at) < Duration::from_secs(1)) {
        return;
    }
    t.weather_check = Some(now);
    let seen = call(N::WeatherNow, &[]).map_or(0, |r| r[0] as u32);
    if t.weather_seen == 0 || seen != t.weather_seen {
        call(N::SetWeatherType, &[u64::from(joaat(WEATHERS[i])), 1, 1, 0, f(0.0), 0, 1]);
        call(N::SetWeatherTypeFrozen, &[1]);
        t.weather_seen = call(N::WeatherNow, &[]).map_or(0, |r| r[0] as u32);
    }
}

/// The ground under (x, y) once loaded.
fn probe(x: f32, y: f32) -> Option<f32> {
    let at = v3([x, y, 1000.0]);
    let mut z = 0u64;
    let mut normal = [0u64; 4];
    let hit = truthy(call(N::GetGroundZAndNormal, &[at[0], at[1], &raw mut z as u64, normal.as_mut_ptr() as u64]));
    let z = f32::from_bits(z as u32);
    (hit && z.is_finite()).then_some(z)
}

fn water(x: f32, y: f32, above: f32) -> Option<f32> {
    let at = v3([x, y, above]);
    let mut h = 0u64;
    let ok = truthy(call(N::GetWaterHeight, &[at[0], at[1], &raw mut h as u64]));
    let h = f32::from_bits(h as u32);
    (ok && h.is_finite() && h > -20.0 && h < 300.0).then_some(h)
}

/// One update of a waypoint teleport: the entity is held at the heights of
/// [`LANDING_STEPS`] while the ground there loads, then put on it.
fn landing_step(t: &mut Thread, now: Instant) {
    let Some(l) = t.landing.as_mut() else { return };
    let up = if l.car { 1.5 } else { 1.0 };
    let finish = |e: [u64; 2], at: [f32; 3], car: bool| {
        put(e, at);
        ent(N::FreezeEntityPosition, e, &[0]);
        let zero = v3([0.0; 3]);
        ent(N::SetEntityVelocity, e, &[zero[0], zero[1]]);
        if car {
            ent(N::SetVehicleOnGroundProperly, e, &[0, 0, 0]);
        }
    };
    if let Some((ground, since)) = l.ground {
        // Found: settle a moment on it while more of it loads.
        let ground = probe(l.x, l.y).filter(|g| (g - ground).abs() > 0.3).unwrap_or(ground);
        l.ground = Some((ground, since));
        let req = v3([l.x, l.y, ground]);
        call(N::RequestCollisionAtCoord, &[req[0], req[1]]);
        put(l.e, [l.x, l.y, ground + up]);
        if now.duration_since(since) >= LANDING_SETTLE {
            let z = match water(l.x, l.y, ground + 3.0).filter(|h| *h > ground + 0.3) {
                Some(h) => h + if l.car { up } else { 0.5 },
                None => ground + up,
            };
            let (e, at, car) = (l.e, [l.x, l.y, z], l.car);
            t.landing = None;
            finish(e, at, car);
            note("trainer.done.teleported".to_owned());
        }
        return;
    }
    if now.duration_since(l.started) >= LANDING_BUDGET {
        let (e, car) = (l.e, l.car);
        let to = match water(l.x, l.y, 40.0) {
            Some(h) => [l.x, l.y, h + 0.5],
            None => {
                note("trainer.done.no_ground".to_owned());
                l.home
            }
        };
        t.landing = None;
        finish(e, to, car);
        return;
    }
    let (h, ms) = LANDING_STEPS[l.step % LANDING_STEPS.len()];
    if now.duration_since(l.step_at) >= Duration::from_millis(ms) {
        l.step += 1;
        l.step_at = now;
    }
    let req = v3([l.x, l.y, h]);
    call(N::RequestCollisionAtCoord, &[req[0], req[1]]);
    put(l.e, [l.x, l.y, h]);
    if let Some(z) = probe(l.x, l.y) {
        l.ground = Some((z, now));
    }
}

// --- The script functions, matched against 1.0.2.1 (see `install`) ---

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
enum N {
    PlayerPedId,
    GetPlayerIndex,
    GetVehiclePedIsUsing,
    SetEntityInvincible,
    SetPedConfigFlag,
    SetPedInfiniteAmmoAllWeapons,
    GetPedMaxHealth,
    SetEntityHealth,
    SetPedCanRagdoll,
    SetPlayerDefenseTypeModifier,
    SetPedFallDamageScale,
    SetSpecialAbilityMeter,
    SetPlayerHealthRechargeMultiplier,
    SetEntityProofs,
    SetRagdollBlockingFlags,
    ClearRagdollBlockingFlags,
    SetPedCanRagdollFromPlayerImpact,
    SetEveryoneIgnorePlayer,
    AbsolvePedByFaction,
    SetWantedActionInhibited,
    ClearPlayerWantedLevel,
    SetMaxWantedLevel,
    SetWantedLevelForPed,
    GetPlayerWantedLevel,
    SetCreateRandomCops,
    SetRandomTrains,
    SetRandomBoats,
    SetPedDensityMultiplierThisFrame,
    SetAmbientPedDensityMultiplierThisFrame,
    SetScenarioPedDensityMultiplierThisFrame,
    SetVehicleDensityMultiplierThisFrame,
    SetRandomVehicleDensityMultiplierThisFrame,
    SetVehicleDensityMultiplierOnRoadsThisFrame,
    SetVehicleFixed,
    SetVehicleDirtLevel,
    SetVehicleMudLevel,
    SetInteriorDirtLevel,
    SetVehicleWetLevel,
    ResetAllVehicleDirt,
    RemoveDecalsFromVehicle,
    GetEntityRotation,
    SetEntityRotation,
    SetVehicleOnGroundProperly,
    SetVehicleForwardSpeed,
    SetPetrolLevelFraction,
    SetVehicleStrong,
    SetVehicleTyresCanBurst,
    HasNitrous,
    AddVehicleCustomItem,
    SetNitrousLevel,
    SetTimeScale,
    PauseClock,
    SetClockTime,
    GetClockHours,
    SetWeatherType,
    SetWeatherTypeFrozen,
    ClearWeatherTypePersist,
    ClearOverrideWeather,
    WeatherNow,
    GetRainLevel,
    DisableLodlights,
    DisableVehicleDistantlights,
    SetThermalVisionActive,
    SetFireAmmo,
    SetExplosiveAmmo,
    IsWaypointActive,
    GetWaypointCoords,
    GetEntityCoords,
    SetEntityCoords,
    GetOffsetFromEntityInWorldCoords,
    FreezeEntityPosition,
    SetEntityVelocity,
    RequestCollisionAtCoord,
    GetGroundZAndNormal,
    GetWaterHeight,
    DiscardCrimesOfPed,
    ClearPedCrimesForFaction,
    ClearPedLawRecordsForFaction,
    CancelAllPoliceReports,
    ResetWantedLevelDifficulty,
    AbsolvePedCrimes,
    ClearCrimeRecordForPed,
    AbsolvePedFromWitnesses,
    GetWantedIncidentForPed,
    IsIncidentValid,
    DeleteIncident,
    ClearPedLawJurisdiction,
    AbsolvePedRecognition,
    SetEntityAlpha,
    ResetEntityAlpha,
    SetDamageModifierForDamageType,
}

const COUNT: usize = 91;

/// Each [`N`]'s RVA in 1.0.2.1 and the hash its guard names, in [`N`]'s order.
const TABLE: [Native; COUNT] = [
    Native { rva: 0x4504480, hash: 0x6471f11ff69d8a77 }, // PlayerPedId
    Native { rva: 0x4501320, hash: 0x26a8372bb81c7a4f }, // GetPlayerIndex
    Native { rva: 0x4bf5050, hash: 0xe5d157829f6b52fe }, // GetVehiclePedIsUsing
    Native { rva: 0x3c14370, hash: 0x3bd903475a3c78c9 }, // SetEntityInvincible
    Native { rva: 0x4bd8670, hash: 0x40be3b9ce6ec01b3 }, // SetPedConfigFlag
    Native { rva: 0x4a90bd0, hash: 0xb97496400434a90c }, // SetPedInfiniteAmmoAllWeapons
    Native { rva: 0x4bcd2c0, hash: 0x17cdb10cb8ff5be9 }, // GetPedMaxHealth
    Native { rva: 0x3c13be0, hash: 0x742054ea53d89812 }, // SetEntityHealth
    Native { rva: 0x4bd83b0, hash: 0xa95ab1d54ed7c88f }, // SetPedCanRagdoll
    Native { rva: 0x4507db0, hash: 0x1ac032fa6c0b6635 }, // SetPlayerDefenseTypeModifier
    Native { rva: 0x4bd8cd0, hash: 0x904a2993ea9f3327 }, // SetPedFallDamageScale
    Native { rva: 0x4508320, hash: 0x74c5d2daf356c98e }, // SetSpecialAbilityMeter
    Native { rva: 0x4507fd0, hash: 0x14308f2177663dbb }, // SetPlayerHealthRechargeMultiplier
    Native { rva: 0x3c14ac0, hash: 0x9076f4470511f663 }, // SetEntityProofs
    Native { rva: 0x4bdb3b0, hash: 0x988d727bd996a138 }, // SetRagdollBlockingFlags
    Native { rva: 0x4bc8860, hash: 0x302ff5b42792efe0 }, // ClearRagdollBlockingFlags
    Native { rva: 0x4bd8330, hash: 0x16f545da2066c11a }, // SetPedCanRagdollFromPlayerImpact
    Native { rva: 0x3e90490, hash: 0x76da47adcb9cf589 }, // SetEveryoneIgnorePlayer
    Native { rva: 0x3c04080, hash: 0xf617195306751ec8 }, // AbsolvePedByFaction
    Native { rva: 0x3e91860, hash: 0xc6e004e4798b2ec7 }, // SetWantedActionInhibited
    Native { rva: 0x3e83400, hash: 0x6d738559b1b46693 }, // ClearPlayerWantedLevel
    Native { rva: 0x3e90b70, hash: 0x11dc91e6d75b42d3 }, // SetMaxWantedLevel
    Native { rva: 0x3e91db0, hash: 0x88c97e5e37d82c5f }, // SetWantedLevelForPed
    Native { rva: 0x3e885a0, hash: 0xf6740262543acd06 }, // GetPlayerWantedLevel
    Native { rva: 0x4bd5f60, hash: 0xfdb2ac92efd1974d }, // SetCreateRandomCops
    Native { rva: 0x4a90f80, hash: 0x817d5675eea93911 }, // SetRandomTrains
    Native { rva: 0x4a90f30, hash: 0xb1c924780bb2bb92 }, // SetRandomBoats
    Native { rva: 0x4bd8960, hash: 0x20e10293d13add21 }, // SetPedDensityMultiplierThisFrame
    Native { rva: 0x4bdbd40, hash: 0x1df591da54f2aac0 }, // SetAmbientPedDensityMultiplierThisFrame
    Native { rva: 0x4bdb5e0, hash: 0x5e3fc76785aa9ebc }, // SetScenarioPedDensityMultiplierThisFrame
    Native { rva: 0x4a92990, hash: 0x03d84ecc9f9c8b14 }, // SetVehicleDensityMultiplierThisFrame
    Native { rva: 0x4a90fd0, hash: 0x6f1e15f3e06e2bbb }, // SetRandomVehicleDensityMultiplierThisFrame
    Native { rva: 0x4a92940, hash: 0x48e24b3273b0167d }, // SetVehicleDensityMultiplierOnRoadsThisFrame
    Native { rva: 0x4a93300, hash: 0x562e51a9867eed7d }, // SetVehicleFixed
    Native { rva: 0x4a92aa0, hash: 0x116ea2f58a73cb9f }, // SetVehicleDirtLevel
    Native { rva: 0x4a906d0, hash: 0x9b34cd75b2ea1b68 }, // SetVehicleMudLevel
    Native { rva: 0x4a90070, hash: 0x5575cdeb38c8b5a0 }, // SetInteriorDirtLevel
    Native { rva: 0x4a94e90, hash: 0x9042e078a5544f60 }, // SetVehicleWetLevel
    Native { rva: 0x4a8d7a0, hash: 0x64f3f1110638a77e }, // ResetAllVehicleDirt
    Native { rva: 0x3c10cb0, hash: 0x28d1ea2eead34512 }, // RemoveDecalsFromVehicle
    Native { rva: 0x3c0a7b0, hash: 0x3cd34b701f635079 }, // GetEntityRotation
    Native { rva: 0x3c14d00, hash: 0x0121bbe16337ceb2 }, // SetEntityRotation
    Native { rva: 0x4a94020, hash: 0xfe1f80ad8d9cccda }, // SetVehicleOnGroundProperly
    Native { rva: 0x4a933c0, hash: 0x60ed09180606d50b }, // SetVehicleForwardSpeed
    Native { rva: 0x4a90d90, hash: 0x27af2b2cb362ac7b }, // SetPetrolLevelFraction
    Native { rva: 0x4a949c0, hash: 0x36077fc254ceaaea }, // SetVehicleStrong
    Native { rva: 0x4a94d40, hash: 0xcaef901a142f5b16 }, // SetVehicleTyresCanBurst
    Native { rva: 0x4a88170, hash: 0xcac43a3df62352dd }, // HasNitrous
    Native { rva: 0x4a7e390, hash: 0xf8d9720ab9633c40 }, // AddVehicleCustomItem
    Native { rva: 0x4a907b0, hash: 0xf8608bd96bb7a1e7 }, // SetNitrousLevel
    Native { rva: 0x3e91720, hash: 0xaf7ab7a9697d509f }, // SetTimeScale
    Native { rva: 0x3cd53c0, hash: 0x6d40c881b2e5a6f3 }, // PauseClock
    Native { rva: 0x3cd69a0, hash: 0x04d21127c5ad3a60 }, // SetClockTime
    Native { rva: 0x3cd0e10, hash: 0x3d4e6e6637d30df7 }, // GetClockHours
    Native { rva: 0x3e920d0, hash: 0x01f6a4a5a6e8b0e5 }, // SetWeatherType
    Native { rva: 0x3e91fc0, hash: 0x247eeb5028b53208 }, // SetWeatherTypeFrozen
    Native { rva: 0x3e83470, hash: 0xece1b51627a201a3 }, // ClearWeatherTypePersist
    Native { rva: 0x3e830b0, hash: 0x9001c33c7f5c670e }, // ClearOverrideWeather
    Native { rva: 0x3e86810, hash: 0x09d5557caefde2c9 }, // WeatherNow
    Native { rva: 0x3e87050, hash: 0x3ecfddb46ce4a0b3 }, // GetRainLevel
    Native { rva: 0x3c07380, hash: 0x953d811632d7b1d0 }, // DisableLodlights
    Native { rva: 0x3c07470, hash: 0x2e0e737be23808c2 }, // DisableVehicleDistantlights
    Native { rva: 0x3c164e0, hash: 0xc9a1158e603136a2 }, // SetThermalVisionActive
    Native { rva: 0x3e905e0, hash: 0x080ffe81eda3499e }, // SetFireAmmo
    Native { rva: 0x3e90510, hash: 0xfc2fb742a0e6a6f3 }, // SetExplosiveAmmo
    Native { rva: 0x44c0de0, hash: 0x3954a11bdfd4e440 }, // IsWaypointActive
    Native { rva: 0x44be440, hash: 0x3c0878c4d64cf2f8 }, // GetWaypointCoords
    Native { rva: 0x3c09d00, hash: 0x6c660bb25792a0f9 }, // GetEntityCoords
    Native { rva: 0x3c13760, hash: 0xf9f5fd94f97bc258 }, // SetEntityCoords
    Native { rva: 0x3c0bd10, hash: 0x4f1ed7b7e7660cd7 }, // GetOffsetFromEntityInWorldCoords
    Native { rva: 0x3c08a00, hash: 0x294e68ab82610485 }, // FreezeEntityPosition
    Native { rva: 0x3c14f10, hash: 0x91692e90e3664484 }, // SetEntityVelocity
    Native { rva: 0x4469e80, hash: 0x9d5fcc36f5c8df0e }, // RequestCollisionAtCoord
    Native { rva: 0x3e85910, hash: 0x9ce61954d5d63565 }, // GetGroundZAndNormal
    Native { rva: 0x4a879a0, hash: 0xd77ec09603574dc0 }, // GetWaterHeight
    Native { rva: 0x3e83c20, hash: 0x26c0fed09e467c98 }, // DiscardCrimesOfPed
    Native { rva: 0x3c06460, hash: 0xd2e370f78b14a944 }, // ClearPedCrimesForFaction
    Native { rva: 0x3c06570, hash: 0xa69a47ff7face4e7 }, // ClearPedLawRecordsForFaction
    Native { rva: 0x4bf26c0, hash: 0x898f4e904b06f050 }, // CancelAllPoliceReports
    Native { rva: 0x3e8fbd0, hash: 0x7174f351f9d2eb0e }, // ResetWantedLevelDifficulty
    Native { rva: 0x3c040e0, hash: 0x86c2f731ea528e4d }, // AbsolvePedCrimes
    Native { rva: 0x3e82fa0, hash: 0xde5e897c76041647 }, // ClearCrimeRecordForPed
    Native { rva: 0x3c04150, hash: 0x18c604751d80ce34 }, // AbsolvePedFromWitnesses
    Native { rva: 0x3e88160, hash: 0xc6083b9eaaa46238 }, // GetWantedIncidentForPed
    Native { rva: 0x3e8bd90, hash: 0x2beddb95c60d4e45 }, // IsIncidentValid
    Native { rva: 0x3e83ab0, hash: 0x9551f511a302f0f2 }, // DeleteIncident
    Native { rva: 0x3e831f0, hash: 0x0e31a388b1913533 }, // ClearPedLawJurisdiction
    Native { rva: 0x3c041b0, hash: 0x765eeacc6cbcdd50 }, // AbsolvePedRecognition
    Native { rva: 0x3c12e30, hash: 0xe2618458f20896d4 }, // SetEntityAlpha
    Native { rva: 0x3c11d20, hash: 0xb88626548bb4610b }, // ResetEntityAlpha
    Native { rva: 0x4bd5fb0, hash: 0x382010f8e2e729cb }, // SetDamageModifierForDamageType
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_have_unique_keys_and_sections_in_order() {
        for (i, d) in ACTIONS.iter().enumerate() {
            assert_eq!(action_index(d.key), Some(i), "{}", d.key);
            assert!(d.key.chars().all(|c| c.is_ascii_lowercase() || c == '_'), "{}", d.key);
        }
        assert_eq!(action_index(" HEAL "), Some(idx("heal")));
        assert_eq!(action_index("nope"), None);
        // Each section's rows are together, in Section::ALL's order.
        let order: Vec<usize> = ACTIONS.iter().map(|d| Section::ALL.iter().position(|&s| s == d.section).unwrap()).collect();
        assert!(order.windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn script_functions_are_distinct_and_match_the_impulse_ones() {
        assert_eq!(TABLE.len(), COUNT);
        assert_eq!(N::SetDamageModifierForDamageType as usize, COUNT - 1);
        for (i, a) in TABLE.iter().enumerate() {
            for b in &TABLE[i + 1..] {
                assert_ne!(a.rva, b.rva);
                assert_ne!(a.hash, b.hash);
            }
        }
        assert_eq!(TABLE[N::PlayerPedId as usize], Native { rva: 0x450_4480, hash: 0x6471_f11f_f69d_8a77 });
        assert_eq!(TABLE[N::GetVehiclePedIsUsing as usize], Native { rva: 0x4bf_5050, hash: 0xe5d1_5782_9f6b_52fe });
    }

    #[test]
    fn config_round_trips() {
        let name = |vk: u8| format!("K{vk}");
        let parse = |s: &str| s.strip_prefix('K').and_then(|n| n.parse().ok());
        let on = 1 << idx("invincible") | 1 << idx("freeze_time");
        let mut keys = vec![0u8; ACTIONS.len()];
        keys[idx("heal")] = 0x61;
        keys[idx("waypoint")] = 0x62;
        let text = config_text(on, &keys, name);
        assert_eq!(parse_config(&text, parse), (on, keys));
    }

    #[test]
    fn config_reading_passes_over_what_it_does_not_know() {
        let parse = |s: &str| crate::modules::gameinput::mouse::parse_vk(s);
        let text = "\u{FEFF}[switches]\ninvincible = on ; comment\nheal = on\nbogus = on\nno_rain = maybe\n\
                    [keys]\nheal = NUM1\nwaypoint = NUM1\nflip = none\nup = ???\n";
        let (on, keys) = parse_config(text, parse);
        // `heal` is an action, not a switch.
        assert_eq!(on, 1 << idx("invincible"));
        // A key given twice stays on the last.
        assert_eq!(keys[idx("heal")], 0);
        assert_eq!(keys[idx("waypoint")], 0x61);
        assert_eq!(keys[idx("flip")], 0);
        assert_eq!(keys[idx("up")], 0);
    }

    #[test]
    fn a_key_runs_on_its_press_and_is_kept_from_the_title_while_held() {
        let bound = [(3, 0x61u8), (7, 0x62)];
        assert_eq!(key_edges(&bound, &[], &[0x61, 0x41]), (vec![3], vec![0x61]));
        // Held: no second run, still taken.
        assert_eq!(key_edges(&bound, &[0x61], &[0x61, 0x62]), (vec![7], vec![0x61, 0x62]));
        assert_eq!(key_edges(&bound, &[0x61, 0x62], &[]), (vec![], vec![]));
    }

    #[test]
    fn steps_wrap() {
        assert_eq!(step_hour(23, false), 0);
        assert_eq!(step_hour(0, true), 23);
        assert_eq!(step_weather(0, true), WEATHER_STEPS - 1);
        assert_eq!(step_weather(WEATHER_STEPS - 1, false), 0);
        assert_eq!(WEATHERS[WEATHER_STEPS], "am_clear");
    }

    #[test]
    fn every_result_has_a_text() {
        let src = include_str!("trainer.rs");
        let mut n = 0;
        for part in src.split("\"trainer.done.").skip(1) {
            let name = part.split('"').next().unwrap();
            if name.is_empty() || !name.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
                continue;
            }
            let key = format!("trainer.done.{name}");
            assert!(larp_core::i18n::lookup(&key).is_some(), "{key} has no text");
            n += 1;
        }
        assert!(n > 10);
    }

    #[test]
    fn name_hash() {
        assert_eq!(joaat("law"), 0x11ca_4541);
        assert_eq!(joaat("LAW"), joaat("law"));
    }

    #[test]
    fn fire_flips_switches_and_asks_actions() {
        let inv = idx("invincible");
        let was = is_on(inv);
        fire(inv);
        assert_eq!(is_on(inv), !was);
        fire(inv);
        assert_eq!(is_on(inv), was);
        let heal = idx("heal");
        fire(heal);
        assert!(ASKED.load(Ordering::Relaxed) >> heal & 1 == 1);
        assert!(!is_on(heal));
        fire(usize::MAX);
    }
}
