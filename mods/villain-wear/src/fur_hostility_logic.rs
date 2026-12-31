//! Fur hostility, pure part (host-tested in dll/probe-pure). Owner rules 12-11 (findings/DL-fur-hostility.md): while
//! the REAL player wears any item of `villain-wear-furry.tsv` (worn by Wear or by the game; never the preview copy,
//! the parlor ped or menu browsing; paused while the menu is open):
//! - ordinary NPCs, "mixed reactions": within the NPC radius (default 20 m) and in line of sight, most react (stare /
//!   insult, cower, flee), about 1 in 4 pick a fist fight, armed peds may draw and attack. Each ped is decided once (the
//!   roll is kept per handle) and acts again only after a cooldown; new reactions are spaced out so the street does not
//!   dogpile. Never children, never the other protagonist or a player, never story / mission / scene peds, never peds
//!   in a moving vehicle (a stopped one counts as parked);
//! - police, "cops harass on sight": a cop within the police radius (default 30 m) with line of sight approaches and
//!   turns hostile; the player gets one wanted star when a cop sees them and has none;
//! - missions: there is no getter for a story mission (leonida-patrol notes the same). A mission or a police mod that
//!   wants no police sets the game's wanted cap to 0 (VCPDFR, leonida-patrol on duty); SET_PLAYER_WANTED_LEVEL would
//!   raise that cap (VISE law-peds-world 2), so with a cap of 0 (or unreadable) there is no star, no call and cops only
//!   stare. Cutscenes pause the feature. A ped a mission or a scene takes over is let go without CLEAR_PED_TASKS.
//! - witness callouts (owner 12-20, "police callout system"): a street NPC who saw the player may phone the police
//!   instead of reacting (the title's `stand_cellphone` scenario). One call at a time; when it has run `CALL_MS` and
//!   the caller is still there and alive, the player gets one star (SET_PLAYER_WANTED_LEVEL: the engine files the
//!   incident and dispatches, as for a crime; VISE law-peds-world 1.1). Kill or lose the caller in time and nothing
//!   happens. Only with the star and police switches on.
//!
//! The live part (fur_hostility.rs) gathers the facts per nearby ped and runs what `Machine::plan` returns. Undo: every
//! ped we tasked is recorded; `Act::Clear` (CLEAR_PED_TASKS) goes only to those, when the item comes off, the menu
//! opens, the player dies or respawns, a toggle goes off, the ped leaves the radius (+ hysteresis) or the nearby list,
//! a fault, or the DLL stops. Rolls stay recorded (decided once) until the handle has not been seen for `FORGET_MS`
//! (a recycled handle then gets a new roll).

/// Ped handle as VISE passes it (16 bytes, two cells).
pub type H = (u64, u64);

pub const SCAN_MS: u64 = 500;
/// A tasked ped is cleared only beyond its radius + this.
pub const HYSTERESIS_M: f32 = 5.0;
/// A ped that acted acts again no sooner than this (the roll stays the same).
pub const PED_COOLDOWN_MS: u64 = 45_000;
/// Two new NPC reactions are at least this far apart (no dogpile); one new NPC reaction per scan at most.
pub const NPC_GAP_MS: u64 = 1_500;
/// Two new cop reactions are at least this far apart; one per scan at most.
pub const COP_GAP_MS: u64 = 1_000;
/// A tasked ped counts as busy (towards the caps) for this long after its task started.
pub const BUSY_MS: u64 = 20_000;
pub const MAX_BUSY_NPC: usize = 4;
pub const MAX_BUSY_COPS: usize = 3;

/// The pacing at Fur `anger` (0..=100 %): the gaps and caps above up to 25 %, then shorter gaps and more busy peds up
/// to 100 % (Riot: NPC 120 ms / 24 busy, cops 150 ms / 10 busy). Returns (gap ms, busy cap) for the class.
pub fn pace(class: Class, anger: u32) -> (u64, usize) {
    let up = u64::from(anger.min(100).saturating_sub(25));
    match class {
        Class::Npc => (NPC_GAP_MS - (NPC_GAP_MS - 120) * up / 75, MAX_BUSY_NPC + (20 * up / 75) as usize),
        Class::Cop => (COP_GAP_MS - (COP_GAP_MS - 150) * up / 75, MAX_BUSY_COPS + (7 * up / 75) as usize),
    }
}
/// A record (roll) not seen in the nearby list for this long is forgotten (handles are recycled).
pub const FORGET_MS: u64 = 60_000;
/// After we gave a star, no new one for this long (the game owns the escalation).
pub const STAR_GAP_MS: u64 = 10_000;
/// How long a witness is on the phone before the police are told (the window to stop the caller).
pub const CALL_MS: u64 = 8_000;
/// Salt of the separate per-ped roll that decides whether a witness phones the police.
const CALL_SALT: u64 = 0x5ca1_1e45_7a4d_0911;

/// Render-config switches (villain-wear-render.txt). The NPC / police toggles and radii are live values from the
/// Settings page (cac_core::menu_settings), filled in by `with_live`.
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// `furry_hostility = on|off` (default on): master switch over NPC and police.
    pub master: bool,
    pub npc: bool,
    pub npc_radius_m: f32,
    pub police: bool,
    pub police_radius_m: f32,
    /// `furry_hostility_armed = on|off` (default on): armed peds may draw and attack (else they only stare).
    pub armed: bool,
    /// `furry_hostility_star = on|off` (default on): one wanted star when a cop sees the player or a witness's call goes
    /// through (witness callouts need it).
    pub star: bool,
    /// `furry_hostility_unverified = on|off` (default off): natives with no verified layout or meaning (see the doc).
    pub unverified: bool,
    /// The Settings page's Fur hostility as its level's anger, 0..=100 % in steps of 25 (25: the mixed reactions as they were; `npc_reaction`, `cop_harasses`,
    /// `pace`).
    pub anger: u32,
}

impl Default for Config {
    fn default() -> Self {
        Config { master: true, npc: true, npc_radius_m: 20.0, police: true, police_radius_m: 30.0, armed: true, star: true, unverified: false, anger: 25 }
    }
}

impl Config {
    pub fn parse(text: &str) -> (Config, Vec<String>) {
        let mut c = Config::default();
        let mut w = Vec::new();
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().to_ascii_lowercase());
            let slot = match k.as_str() {
                "furry_hostility" => &mut c.master,
                "furry_hostility_armed" => &mut c.armed,
                "furry_hostility_star" => &mut c.star,
                "furry_hostility_unverified" => &mut c.unverified,
                _ => continue,
            };
            match v.as_str() {
                "on" => *slot = true,
                "off" => *slot = false,
                _ => w.push(format!("{k} = {v}: on or off; kept {}", if *slot { "on" } else { "off" })),
            }
        }
        (c, w)
    }

    /// The Settings page's live values over this config.
    pub fn with_live(&self, v: &cac_core::menu_settings::Values) -> Config {
        use cac_core::menu_settings as ms;
        Config {
            npc: v.on(ms::NPC),
            npc_radius_m: v.get(ms::NPC_RADIUS),
            police: v.on(ms::POLICE),
            police_radius_m: v.get(ms::POLICE_RADIUS),
            anger: ms::on_step(ms::FUR_ANGER, v.get(ms::FUR_ANGER)).clamp(0.0, 100.0).round() as u32,
            ..self.clone()
        }
    }

    pub fn npc_on(&self) -> bool {
        self.master && self.npc
    }

    pub fn police_on(&self) -> bool {
        self.master && self.police
    }

    pub fn radius(&self, c: Class) -> f32 {
        match c {
            Class::Npc => self.npc_radius_m,
            Class::Cop => self.police_radius_m,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Npc,
    Cop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reaction {
    /// Turns to face the player (the "insult / stare" share; speech is UNVERIFIED, see the doc).
    Stare,
    Cower,
    Flee,
    /// A fist fight (unarmed ped, TASK_COMBAT_PED).
    Fight,
    /// An armed ped draws and attacks (TASK_COMBAT_PED; the game picks the weapon).
    Armed,
    /// A cop approaches and turns hostile (TASK_COMBAT_PED).
    Harass,
    /// A witness phones the police (TASK_START_SCENARIO_IN_PLACE_HASH stand_cellphone); see `CALL_MS`.
    Call,
}

impl Reaction {
    pub fn as_str(self) -> &'static str {
        match self {
            Reaction::Stare => "stare",
            Reaction::Cower => "cower",
            Reaction::Flee => "flee",
            Reaction::Fight => "fight",
            Reaction::Armed => "armed_attack",
            Reaction::Harass => "harass",
            Reaction::Call => "phone_police",
        }
    }

    pub fn is_fight(self) -> bool {
        matches!(self, Reaction::Fight | Reaction::Armed | Reaction::Harass)
    }
}

/// The ped's fixed roll 0..1000 (splitmix64 of the handle and the session seed).
pub fn roll(h: H, seed: u64) -> u32 {
    let mut z = h.0 ^ h.1.rotate_left(29) ^ seed;
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z % 1000) as u32
}

/// "Mixed reactions" at `anger` 25 %: 0..25 fight (2.5%), 25..550 stare, 550..700 cower, 700..1000 flee. An armed
/// ped with `armed` on attacks on 0..50 (5%); with it off an armed ped never fights (stares instead). Anger scales
/// Hostile (50%) ~22%, Furious (75%) ~41%, and Riot (100%) to 90% fight / 95% armed so the street actually swarms.
pub fn npc_reaction(r: u32, armed_ped: bool, armed_on: bool, anger: u32) -> Reaction {
    let a = anger.min(100);
    let (fight, armed) = if a <= 25 {
        (a, 2 * a)
    } else if a <= 75 {
        (25 + (a - 25) * 383 / 50, 50 + (a - 25) * 566 / 50)
    } else {
        (408 + (a - 75) * 492 / 25, 616 + (a - 75) * 334 / 25)
    };
    if armed_ped && armed_on && r < armed {
        return Reaction::Armed;
    }
    let rest = 1000 - fight;
    let stare = fight + rest * 525 / 975;
    let cower = stare + rest * 150 / 975;
    match r {
        r if r < fight && armed_ped => Reaction::Stare,
        r if r < fight => Reaction::Fight,
        r if r < stare => Reaction::Stare,
        r if r < cower => Reaction::Cower,
        _ => Reaction::Flee,
    }
}

/// Whether a witness with call roll `r` (0..1000, `call_roll`) phones the police at `anger`: none at 0 %, 15 % at 25 %,
/// 40 % at 100 %. Only a ped whose own reaction is not a fight calls.
pub fn calls_police(r: u32, anger: u32) -> bool {
    let a = anger.min(100);
    let share = if a <= 25 { a * 6 } else { 150 + (a - 25) * 250 / 75 };
    r < share
}

/// The ped's fixed call roll (independent of its reaction roll).
pub fn call_roll(h: H, seed: u64) -> u32 {
    roll(h, seed ^ CALL_SALT)
}

/// Whether a cop with roll `r` harasses (else he only stares): every cop at `anger` 25 % and up, none at 0 %.
pub fn cop_harasses(r: u32, anger: u32) -> bool {
    r < anger.min(100) * 40
}

fn cop_reaction(r: u32, anger: u32) -> Reaction {
    if cop_harasses(r, anger) {
        Reaction::Harass
    } else {
        Reaction::Stare
    }
}

/// One nearby ped as the live scan saw it (the player himself is left out by the scan).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cand {
    pub h: H,
    pub dist_m: f32,
    /// HAS_ENTITY_CLEAR_LOS_TO_ENTITY(ped, player).
    pub los: bool,
    pub human: bool,
    pub dead: bool,
    /// A player ped (IS_PED_A_PLAYER) or the other protagonist (VI_GET_SECONDARY_PLAYER_PED).
    pub player_or_protagonist: bool,
    /// A story character (perschar index with a character hash).
    pub story: bool,
    /// Population type 1..5 (the street's own); anything else belongs to a mission or a scene.
    pub street: bool,
    /// A known child signifier (cac_core::people: child model list, child word in the model name).
    pub child: bool,
    /// In a vehicle that is not stopped.
    pub in_moving_vehicle: bool,
    pub cop: bool,
    /// Armed with a gun (IS_PED_ARMED).
    pub armed: bool,
    /// Already fighting the player (left to the game).
    pub in_combat: bool,
    /// The preview copy or the parlor ped (never ours to touch).
    pub ours: bool,
}

impl Cand {
    /// A plain adult street NPC in view (tests start from this).
    pub fn street(h: H, dist_m: f32) -> Cand {
        Cand { h, dist_m, los: true, human: true, dead: false, player_or_protagonist: false, story: false, street: true, child: false, in_moving_vehicle: false, cop: false, armed: false, in_combat: false, ours: false }
    }
}

/// Who may be touched at all (radius and line of sight are checked by the machine).
pub fn eligible(c: &Cand) -> Result<Class, &'static str> {
    if c.child {
        return Err("child");
    }
    if c.player_or_protagonist {
        return Err("player_or_protagonist");
    }
    if c.ours {
        return Err("preview_or_parlor");
    }
    if c.dead {
        return Err("dead");
    }
    if !c.human {
        return Err("not_human");
    }
    if c.story {
        return Err("story");
    }
    if !c.street {
        return Err("mission_or_scene");
    }
    if c.in_moving_vehicle {
        return Err("in_moving_vehicle");
    }
    Ok(if c.cop { Class::Cop } else { Class::Npc })
}

/// Why the feature is paused this scan (the live part decides; the machine restores on any of them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pause {
    MenuOpen,
    PlayerDead,
    /// The player ped changed (respawn, model swap).
    Respawn,
    /// _IS_CUTSCENE_PLAYING (missions have no getter: see the module doc).
    Cutscene,
}

impl Pause {
    pub fn as_str(self) -> &'static str {
        match self {
            Pause::MenuOpen => "menu_open",
            Pause::PlayerDead => "player_dead",
            Pause::Respawn => "respawn",
            Pause::Cutscene => "cutscene",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    ItemOff,
    Paused(Pause),
    NpcOff,
    PoliceOff,
    MasterOff,
    LeftRange,
    /// A mission, a scene or the story took the ped over (the live part leaves its tasks alone).
    TakenOver,
    Gone,
    Stopped,
    Fault,
}

impl Why {
    pub fn as_str(self) -> &'static str {
        match self {
            Why::ItemOff => "item_off",
            Why::Paused(p) => p.as_str(),
            Why::NpcOff => "npc_off",
            Why::PoliceOff => "police_off",
            Why::MasterOff => "off",
            Why::LeftRange => "left_range",
            Why::TakenOver => "taken_over",
            Why::Gone => "not_nearby",
            Why::Stopped => "stopped",
            Why::Fault => "fault",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// The feature turned on / off (log furry_hostility_on / _off with the reason).
    State(bool, &'static str),
    Task(H, Reaction),
    Clear(H, Why),
    /// A cop saw the player (log cop_spotted); the star itself is `SetWanted`.
    Spotted(H),
    SetWanted(i32),
    /// The witness's call went through (log witness_called; the star, when given, is the `SetWanted` after it).
    Called(H, bool),
    /// The call did not go through: the caller died or left before `CALL_MS`, or the feature stopped.
    CallCut(H, &'static str),
}

/// One scan's inputs.
#[derive(Clone, Copy, Debug)]
pub struct Scan<'a> {
    pub now: u64,
    /// The real player wears a fur item (unreadable worn list = false).
    pub furry: bool,
    pub pause: Option<Pause>,
    /// GET_PLAYER_WANTED_LEVEL, None = unreadable (no star then).
    pub wanted: Option<i32>,
    /// GET_MAX_WANTED_LEVEL, None = unreadable. 0 or None: the game (a mission) or a police mod wants no police.
    pub max_wanted: Option<i32>,
    pub cands: &'a [Cand],
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rec {
    h: H,
    class: Class,
    reaction: Reaction,
    last_seen: u64,
    acted: Option<u64>,
    tasked: bool,
    /// The anger and call switch the reaction was decided under (decided again when either changes).
    basis: (u32, bool),
}

#[derive(Debug, Default)]
pub struct Machine {
    recs: Vec<Rec>,
    last_npc: Option<u64>,
    last_cop: Option<u64>,
    last_star: Option<u64>,
    /// The witness on the phone and when the call started.
    call: Option<(H, u64)>,
    active: bool,
    pub seed: u64,
    pub disabled: bool,
}

impl Machine {
    pub fn new(seed: u64) -> Machine {
        Machine { seed, ..Machine::default() }
    }

    /// The peds we tasked and have not cleared yet.
    pub fn tasked(&self) -> Vec<H> {
        self.recs.iter().filter(|r| r.tasked).map(|r| r.h).collect()
    }

    /// The recorded reaction of a ped (decided once).
    #[allow(dead_code)] // tests
    pub fn decided(&self, h: H) -> Option<Reaction> {
        self.recs.iter().find(|r| r.h == h).map(|r| r.reaction)
    }

    fn clear_where(&mut self, why: Why, f: impl Fn(&Rec) -> bool) -> Vec<Act> {
        let mut acts = Vec::new();
        for r in self.recs.iter_mut().filter(|r| r.tasked && f(r)) {
            r.tasked = false;
            acts.push(Act::Clear(r.h, why));
        }
        acts
    }

    /// Clear every ped we tasked (rolls and cooldowns kept).
    pub fn clear_all(&mut self, why: Why) -> Vec<Act> {
        self.clear_where(why, |_| true)
    }

    /// Any fault: off for the session, clear what we tasked.
    pub fn fault(&mut self) -> Vec<Act> {
        self.disabled = true;
        self.active = false;
        self.clear_all(Why::Fault)
    }

    fn busy(&self, class: Class, now: u64) -> usize {
        self.recs.iter().filter(|r| r.tasked && r.class == class && r.acted.is_some_and(|t| now.saturating_sub(t) < BUSY_MS)).count()
    }

    pub fn plan(&mut self, cfg: &Config, s: &Scan) -> Vec<Act> {
        if self.disabled {
            return Vec::new();
        }
        let mut acts = Vec::new();
        let any_on = cfg.npc_on() || cfg.police_on();
        let stop: Option<Why> = if !any_on {
            Some(Why::MasterOff)
        } else if !s.furry {
            Some(Why::ItemOff)
        } else {
            s.pause.map(Why::Paused)
        };
        let active = stop.is_none();
        if active != self.active {
            self.active = active;
            acts.push(Act::State(active, stop.map_or("fur_worn", |w| w.as_str())));
        }
        if let Some(why) = stop {
            if let Some((w, _)) = self.call.take() {
                acts.push(Act::CallCut(w, why.as_str()));
            }
            acts.extend(self.clear_all(why));
            return acts;
        }
        // the game's wanted cap above 0: police may act (a mission or a police mod at 0 is left alone)
        let law = s.max_wanted.is_some_and(|m| m > 0);
        let calls_on = cfg.star && cfg.police_on() && cfg.npc_on() && law && cfg.anger > 0;
        // a toggle off undoes only its own peds
        if !cfg.npc_on() {
            acts.extend(self.clear_where(Why::NpcOff, |r| r.class == Class::Npc));
        }
        if !cfg.police_on() {
            acts.extend(self.clear_where(Why::PoliceOff, |r| r.class == Class::Cop));
        }
        let now = s.now;
        // records: seen now, tasked ones that left, forgotten ones
        for r in self.recs.iter_mut() {
            match s.cands.iter().find(|c| c.h == r.h) {
                Some(c) => {
                    r.last_seen = now;
                    if r.tasked {
                        let why = match eligible(c) {
                            Err("story" | "mission_or_scene" | "player_or_protagonist" | "preview_or_parlor") => Some(Why::TakenOver),
                            Ok(k) if k == r.class && c.dist_m <= cfg.radius(r.class) + HYSTERESIS_M => None,
                            _ => Some(Why::LeftRange),
                        };
                        if let Some(why) = why {
                            r.tasked = false;
                            acts.push(Act::Clear(r.h, why));
                        }
                    }
                }
                None if r.tasked => {
                    r.tasked = false;
                    acts.push(Act::Clear(r.h, Why::Gone));
                }
                None => {}
            }
        }
        self.recs.retain(|r| r.tasked || now.saturating_sub(r.last_seen) < FORGET_MS);
        // who may act now: eligible, toggle on, in radius, in line of sight
        let mut seen: Vec<(&Cand, Class)> = s
            .cands
            .iter()
            .filter_map(|c| eligible(c).ok().map(|k| (c, k)))
            .filter(|(_, k)| match k {
                Class::Npc => cfg.npc_on(),
                Class::Cop => cfg.police_on(),
            })
            .filter(|(c, k)| c.los && c.dist_m.is_finite() && c.dist_m <= cfg.radius(*k))
            .collect();
        seen.sort_by(|a, b| a.0.dist_m.total_cmp(&b.0.dist_m));
        // the witness on the phone: still there and alive when the call has run, the police are told
        if let Some((w, since)) = self.call {
            let there = s.cands.iter().find(|c| c.h == w).is_some_and(|c| eligible(c).is_ok());
            if !calls_on {
                self.call = None;
                acts.push(Act::CallCut(w, "switched_off"));
            } else if !there {
                self.call = None;
                acts.push(Act::CallCut(w, "caller_gone_or_dead"));
            } else if now.saturating_sub(since) >= CALL_MS {
                self.call = None;
                let star = s.wanted == Some(0) && self.last_star.is_none_or(|t| now.saturating_sub(t) >= STAR_GAP_MS);
                acts.push(Act::Called(w, star));
                if star {
                    self.last_star = Some(now);
                    acts.push(Act::SetWanted(1));
                }
            }
        }
        // police star: a cop sees the player and he has none
        if let Some(&(cop, _)) = seen.iter().find(|(_, k)| *k == Class::Cop) {
            if cfg.star && law && cop_harasses(roll(cop.h, self.seed), cfg.anger) && s.wanted == Some(0) && self.last_star.is_none_or(|t| now.saturating_sub(t) >= STAR_GAP_MS) {
                self.last_star = Some(now);
                acts.push(Act::Spotted(cop.h));
                acts.push(Act::SetWanted(1));
            }
        }
        for class in [Class::Cop, Class::Npc] {
            let (last, gap, cap) = match class {
                Class::Cop => (self.last_cop, pace(class, cfg.anger).0, pace(class, cfg.anger).1),
                Class::Npc => (self.last_npc, pace(class, cfg.anger).0, pace(class, cfg.anger).1),
            };
            if last.is_some_and(|t| now.saturating_sub(t) < gap) || self.busy(class, now) >= cap {
                continue;
            }
            for &(c, _) in seen.iter().filter(|(_, k)| *k == class) {
                if c.in_combat {
                    continue; // already fighting the player: the game's
                }
                let seed = self.seed;
                let basis = (cfg.anger, calls_on);
                let i = match self.recs.iter().position(|r| r.h == c.h) {
                    Some(i) => i,
                    None => {
                        let reaction = decide(class, c, seed, cfg, calls_on);
                        self.recs.push(Rec { h: c.h, class, reaction, last_seen: now, acted: None, tasked: false, basis });
                        self.recs.len() - 1
                    }
                };
                let r = &mut self.recs[i];
                if r.class != class {
                    // a recycled handle (or a ped that changed sides): decide again
                    *r = Rec { h: c.h, class, reaction: decide(class, c, seed, cfg, calls_on), last_seen: now, acted: None, tasked: false, basis };
                } else if r.basis != basis {
                    // the level or the call switches changed: the new level's reaction (the cooldown stays)
                    r.reaction = decide(class, c, seed, cfg, calls_on);
                    r.basis = basis;
                }
                // a ped we tasked acts again once its cooldown is over (it stayed near; its new task replaces the old)
                if r.acted.is_some_and(|t| now.saturating_sub(t) < PED_COOLDOWN_MS) {
                    continue;
                }
                r.acted = Some(now);
                r.tasked = true;
                // one call at a time (and none once the switches went off): a second witness only stares
                let reaction = match r.reaction {
                    // no police wanted (wanted cap 0): cops only look
                    Reaction::Harass if !law => Reaction::Stare,
                    Reaction::Call if self.call.is_some() || !calls_on => Reaction::Stare,
                    Reaction::Call => {
                        self.call = Some((c.h, now));
                        Reaction::Call
                    }
                    other => other,
                };
                acts.push(Act::Task(c.h, reaction));
                match class {
                    Class::Cop => self.last_cop = Some(now),
                    Class::Npc => self.last_npc = Some(now),
                }
                break; // one new reaction per class per scan
            }
        }
        acts
    }
}

/// A ped's reaction, decided once: cops harass or stare; NPCs by their roll, and a non-fighting witness may phone the
/// police instead (`calls_police`, only with `calls_on`).
fn decide(class: Class, c: &Cand, seed: u64, cfg: &Config, calls_on: bool) -> Reaction {
    match class {
        Class::Cop => cop_reaction(roll(c.h, seed), cfg.anger),
        Class::Npc => match npc_reaction(roll(c.h, seed), c.armed, cfg.armed, cfg.anger) {
            r if !r.is_fight() && calls_on && calls_police(call_roll(c.h, seed), cfg.anger) => Reaction::Call,
            r => r,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: H = (1, 0x10);
    const B: H = (2, 0x20);

    fn scan(now: u64, cands: &[Cand]) -> Scan<'_> {
        Scan { now, furry: true, pause: None, wanted: Some(0), max_wanted: Some(5), cands }
    }

    fn cop(h: H, d: f32, los: bool) -> Cand {
        Cand { cop: true, los, ..Cand::street(h, d) }
    }

    fn tasks(acts: &[Act]) -> Vec<H> {
        acts.iter().filter_map(|a| if let Act::Task(h, _) = a { Some(*h) } else { None }).collect()
    }

    /// A handle whose roll gives `want` (unarmed).
    fn handle_with(want: Reaction, seed: u64) -> H {
        (1..10_000u64).map(|i| (i, i * 7)).find(|h| npc_reaction(roll(*h, seed), false, true, 25) == want && !calls_police(call_roll(*h, seed), 25)).unwrap()
    }

    /// A street NPC handle that phones the police at 25 %.
    fn caller(seed: u64) -> H {
        (1..10_000u64).map(|i| (i, i * 7)).find(|h| !npc_reaction(roll(*h, seed), false, true, 25).is_fight() && calls_police(call_roll(*h, seed), 25)).unwrap()
    }

    #[test]
    fn call_share_follows_anger() {
        let n = |a: u32| (0..1000).filter(|&r| calls_police(r, a)).count();
        assert_eq!(n(0), 0);
        assert_eq!(n(25), 150);
        assert_eq!(n(100), 400);
        assert!(n(50) > n(25) && n(100) > n(50));
    }

    #[test]
    fn witness_call_gives_a_star_after_call_ms() {
        let cfg = Config::default();
        let mut m = Machine::new(5);
        let w = caller(5);
        let acts = m.plan(&cfg, &scan(0, &[Cand::street(w, 8.0)]));
        assert!(acts.contains(&Act::Task(w, Reaction::Call)), "{acts:?}");
        let acts = m.plan(&cfg, &scan(CALL_MS - 1, &[Cand::street(w, 8.0)]));
        assert!(!acts.iter().any(|a| matches!(a, Act::Called(..) | Act::SetWanted(_))), "{acts:?}");
        let acts = m.plan(&cfg, &scan(CALL_MS, &[Cand::street(w, 8.0)]));
        assert!(acts.contains(&Act::Called(w, true)) && acts.contains(&Act::SetWanted(1)), "{acts:?}");
        // the call is over: no second star from it
        let acts = m.plan(&cfg, &scan(CALL_MS + STAR_GAP_MS, &[Cand::street(w, 8.0)]));
        assert!(!acts.contains(&Act::SetWanted(1)), "{acts:?}");
    }

    #[test]
    fn a_dead_or_gone_caller_cuts_the_call() {
        let cfg = Config::default();
        let w = caller(5);
        let mut m = Machine::new(5);
        m.plan(&cfg, &scan(0, &[Cand::street(w, 8.0)]));
        let acts = m.plan(&cfg, &scan(2_000, &[Cand { dead: true, ..Cand::street(w, 8.0) }]));
        assert!(acts.contains(&Act::CallCut(w, "caller_gone_or_dead")), "{acts:?}");
        assert!(!m.plan(&cfg, &scan(CALL_MS, &[Cand::street(w, 8.0)])).contains(&Act::SetWanted(1)));
        let mut m = Machine::new(5);
        m.plan(&cfg, &scan(0, &[Cand::street(w, 8.0)]));
        let acts = m.plan(&cfg, &scan(CALL_MS, &[]));
        assert!(acts.contains(&Act::CallCut(w, "caller_gone_or_dead")) && !acts.contains(&Act::SetWanted(1)), "{acts:?}");
    }

    #[test]
    fn calls_need_star_and_police_and_stop_with_the_feature() {
        let w = caller(5);
        let (nostar, _) = Config::parse("furry_hostility_star = off\n");
        let mut m = Machine::new(5);
        let acts = m.plan(&nostar, &scan(0, &[Cand::street(w, 8.0)]));
        assert!(!acts.iter().any(|a| matches!(a, Act::Task(_, Reaction::Call))), "{acts:?}");
        let cfg = Config::default();
        let mut m = Machine::new(5);
        m.plan(&cfg, &scan(0, &[Cand::street(w, 8.0)]));
        let acts = m.plan(&cfg, &Scan { furry: false, ..scan(1_000, &[Cand::street(w, 8.0)]) });
        assert!(acts.contains(&Act::CallCut(w, "item_off")), "{acts:?}");
        assert!(!m.plan(&cfg, &scan(CALL_MS, &[Cand::street(w, 8.0)])).contains(&Act::SetWanted(1)));
    }

    #[test]
    fn one_call_at_a_time() {
        let cfg = Config::default();
        let seed = 5;
        let callers: Vec<H> = (1..10_000u64).map(|i| (i, i * 7)).filter(|h| !npc_reaction(roll(*h, seed), false, true, 25).is_fight() && calls_police(call_roll(*h, seed), 25)).take(2).collect();
        let (a, b) = (callers[0], callers[1]);
        let mut m = Machine::new(seed);
        m.plan(&cfg, &scan(0, &[Cand::street(a, 5.0), Cand::street(b, 6.0)]));
        let acts = m.plan(&cfg, &scan(NPC_GAP_MS, &[Cand::street(a, 5.0), Cand::street(b, 6.0)]));
        assert!(acts.contains(&Act::Task(b, Reaction::Stare)), "{acts:?}");
    }

    #[test]
    fn config_keys_and_live_values() {
        let (c, w) = Config::parse("");
        assert!(w.is_empty());
        assert_eq!(c, Config::default());
        assert!(c.npc_on() && c.police_on() && c.armed && c.star && !c.unverified);
        let (c, w) = Config::parse("furry_hostility = off\nfurry_hostility_armed = off\nfurry_hostility_unverified = on\nfurry_hostility_star = maybe\n");
        assert!(!c.master && !c.armed && c.unverified && c.star);
        assert_eq!(w.len(), 1);
        assert!(!c.npc_on() && !c.police_on(), "master off turns both off");
        let mut v = cac_core::menu_settings::Values::default();
        let l0 = Config::default().with_live(&v);
        assert!(!l0.npc_on() && !l0.police_on());
        v.set(cac_core::menu_settings::NPC, 1.0);
        v.set(cac_core::menu_settings::POLICE, 0.0);
        v.set(cac_core::menu_settings::NPC_RADIUS, 35.0);
        let l = Config::default().with_live(&v);
        assert!(l.npc_on() && !l.police_on());
        assert_eq!((l.npc_radius_m, l.police_radius_m), (35.0, 30.0));
    }

    #[test]
    fn about_two_point_five_percent_fight_and_rolls_are_fixed() {
        let n = 20_000u64;
        let fights = (0..n).filter(|i| npc_reaction(roll((*i, i ^ 0x55), 7), false, true, 25) == Reaction::Fight).count();
        let share = fights as f32 / n as f32;
        assert!((0.015..0.035).contains(&share), "{share}");
        for k in [Reaction::Stare, Reaction::Cower, Reaction::Flee] {
            assert!((0..n).any(|i| npc_reaction(roll((i, 3), 7), false, true, 25) == k));
        }
        assert_eq!(roll(A, 7), roll(A, 7));
        // armed: draws on 5%, never a fist fight; with armed off never fights at all
        assert_eq!(npc_reaction(10, true, true, 25), Reaction::Armed);
        assert_eq!(npc_reaction(40, true, true, 25), Reaction::Armed);
        assert_eq!(npc_reaction(10, true, false, 25), Reaction::Stare);
        assert!(!(0..1000).any(|r| npc_reaction(r, true, false, 25).is_fight()));
    }

    #[test]
    fn fur_anger_at_a_quarter_keeps_the_mixed_reactions_and_moves_fights_both_ways() {
        let old = |r: u32, armed_ped: bool, armed_on: bool| {
            if armed_ped && armed_on && r < 50 {
                return Reaction::Armed;
            }
            match r {
                0..=24 if armed_ped => Reaction::Stare,
                0..=24 => Reaction::Fight,
                25..=549 => Reaction::Stare,
                550..=699 => Reaction::Cower,
                _ => Reaction::Flee,
            }
        };
        for r in 0..1000 {
            for (p, o) in [(false, false), (false, true), (true, false), (true, true)] {
                assert_eq!(npc_reaction(r, p, o, 25), old(r, p, o), "{r} {p} {o}");
            }
        }
        let fights = |a: u32| (0..1000).filter(|&r| npc_reaction(r, false, true, a).is_fight()).count();
        let draws = |a: u32| (0..1000).filter(|&r| npc_reaction(r, true, true, a) == Reaction::Armed).count();
        assert_eq!((fights(0), draws(0)), (0, 0));
        assert_eq!((fights(100), draws(100)), (900, 950));
        assert!((0..100).all(|a| fights(a) <= fights(a + 1) && draws(a) <= draws(a + 1)));
        // police: all harass from 25 %, none at 0 %
        assert!((0..1000).all(|r| cop_harasses(r, 25) && cop_harasses(r, 100) && !cop_harasses(r, 0)));
        assert_eq!((0..1000).filter(|&r| cop_harasses(r, 10)).count(), 400);
        // pacing: as it was up to 25 %, then faster and more at once
        assert_eq!((pace(Class::Npc, 25), pace(Class::Cop, 0)), ((NPC_GAP_MS, MAX_BUSY_NPC), (COP_GAP_MS, MAX_BUSY_COPS)));
        assert_eq!((pace(Class::Npc, 100), pace(Class::Cop, 100)), ((120, 24), (150, 10)));
    }

    #[test]
    fn never_children_protagonist_story_mission_moving_vehicles() {
        let base = Cand::street(A, 5.0);
        let bad = [
            Cand { child: true, ..base },
            Cand { player_or_protagonist: true, ..base },
            Cand { story: true, ..base },
            Cand { street: false, ..base },
            Cand { in_moving_vehicle: true, ..base },
            Cand { ours: true, ..base },
            Cand { dead: true, ..base },
            Cand { human: false, ..base },
            Cand { child: true, cop: true, ..base },
        ];
        for c in bad {
            assert!(eligible(&c).is_err(), "{c:?}");
            let mut m = Machine::new(1);
            for t in [0, 50_000, 100_000] {
                assert!(tasks(&m.plan(&Config::default(), &scan(t, &[c]))).is_empty());
            }
        }
        assert_eq!(eligible(&base), Ok(Class::Npc), "in a stopped (parked) vehicle or on foot");
        assert_eq!(eligible(&Cand { cop: true, ..base }), Ok(Class::Cop));
    }

    #[test]
    fn npc_radius_and_line_of_sight() {
        let cfg = Config::default();
        let mut m = Machine::new(1);
        assert!(tasks(&m.plan(&cfg, &scan(0, &[Cand::street(A, 21.0)]))).is_empty(), "beyond 20 m");
        assert!(tasks(&m.plan(&cfg, &scan(0, &[Cand { los: false, ..Cand::street(A, 10.0) }]))).is_empty(), "no line of sight");
        assert_eq!(tasks(&m.plan(&cfg, &scan(0, &[Cand::street(A, 19.0)]))), vec![A]);
    }

    #[test]
    fn decided_once_with_cooldown() {
        let cfg = Config::default();
        let mut m = Machine::new(9);
        let acts = m.plan(&cfg, &scan(0, &[Cand::street(A, 5.0)]));
        let Some(Act::Task(_, first)) = acts.iter().find(|a| matches!(a, Act::Task(..))).copied() else { panic!("{acts:?}") };
        assert_eq!(m.decided(A), Some(first));
        // restore (item off), worn again: still in cooldown, no new task
        m.plan(&cfg, &Scan { furry: false, ..scan(1_000, &[Cand::street(A, 5.0)]) });
        assert!(m.tasked().is_empty());
        assert!(tasks(&m.plan(&cfg, &scan(2_000, &[Cand::street(A, 5.0)]))).is_empty());
        assert!(tasks(&m.plan(&cfg, &scan(PED_COOLDOWN_MS - 1, &[Cand::street(A, 5.0)]))).is_empty());
        let acts = m.plan(&cfg, &scan(PED_COOLDOWN_MS, &[Cand::street(A, 5.0)]));
        assert!(acts.contains(&Act::Task(A, first)), "same reaction after the cooldown: {acts:?}");
    }

    #[test]
    fn spaced_out_no_dogpile() {
        let cfg = Config::default();
        let mut m = Machine::new(1);
        let c: Vec<Cand> = (0..8).map(|i| Cand::street((100 + i, 0), 3.0 + i as f32)).collect();
        assert_eq!(tasks(&m.plan(&cfg, &scan(0, &c))), vec![(100, 0)], "nearest first, one per scan");
        assert!(tasks(&m.plan(&cfg, &scan(NPC_GAP_MS - 1, &c))).is_empty(), "gap");
        assert_eq!(tasks(&m.plan(&cfg, &scan(NPC_GAP_MS, &c))), vec![(101, 0)]);
        let mut t = NPC_GAP_MS;
        for _ in 0..10 {
            t += NPC_GAP_MS;
            m.plan(&cfg, &scan(t, &c));
        }
        assert_eq!(m.tasked().len(), MAX_BUSY_NPC, "cap on busy peds");
        // busy time over: the next one may go
        assert_eq!(tasks(&m.plan(&cfg, &scan(BUSY_MS + 1, &c))).len(), 1);
    }

    #[test]
    fn police_radius_line_of_sight_and_star() {
        let cfg = Config::default();
        // 25 m with LOS: harass + one star
        let mut m = Machine::new(1);
        let acts = m.plan(&cfg, &scan(0, &[cop(A, 25.0, true)]));
        assert!(acts.contains(&Act::Task(A, Reaction::Harass)) && acts.contains(&Act::Spotted(A)) && acts.contains(&Act::SetWanted(1)), "{acts:?}");
        // 25 m without LOS: nothing
        let mut m = Machine::new(1);
        let acts = m.plan(&cfg, &scan(0, &[cop(A, 25.0, false)]));
        assert!(!acts.iter().any(|a| matches!(a, Act::Task(..) | Act::SetWanted(_) | Act::Spotted(_))), "{acts:?}");
        // 35 m with LOS: nothing
        let mut m = Machine::new(1);
        let acts = m.plan(&cfg, &scan(0, &[cop(A, 35.0, true)]));
        assert!(!acts.iter().any(|a| matches!(a, Act::Task(..) | Act::SetWanted(_))), "{acts:?}");
    }

    #[test]
    fn star_rules() {
        let cfg = Config::default();
        let mut m = Machine::new(1);
        // no cop: no star, whatever the NPCs do
        let acts = m.plan(&cfg, &scan(0, &[Cand::street(A, 3.0)]));
        assert!(!acts.contains(&Act::SetWanted(1)));
        // already wanted: the game escalates, we add nothing
        let acts = m.plan(&cfg, &Scan { wanted: Some(2), ..scan(100, &[cop(B, 10.0, true)]) });
        assert!(!acts.contains(&Act::SetWanted(1)));
        // unreadable wanted level: no star
        let mut m = Machine::new(1);
        assert!(!m.plan(&cfg, &Scan { wanted: None, ..scan(0, &[cop(B, 10.0, true)]) }).contains(&Act::SetWanted(1)));
        // star off by config
        let mut m = Machine::new(1);
        let nostar = Config { star: false, ..Config::default() };
        assert!(!m.plan(&nostar, &scan(0, &[cop(B, 10.0, true)])).contains(&Act::SetWanted(1)));
        // one star at a time
        let mut m = Machine::new(1);
        assert!(m.plan(&cfg, &scan(0, &[cop(B, 10.0, true)])).contains(&Act::SetWanted(1)));
        assert!(!m.plan(&cfg, &scan(STAR_GAP_MS - 1, &[cop(B, 10.0, true)])).contains(&Act::SetWanted(1)));
        assert!(m.plan(&cfg, &scan(STAR_GAP_MS, &[cop(B, 10.0, true)])).contains(&Act::SetWanted(1)));
    }

    #[test]
    fn toggles_are_independent() {
        let both = [Cand::street(A, 5.0), cop(B, 10.0, true)];
        // NPC off: cop still acts, NPC never
        let npc_off = Config { npc: false, ..Config::default() };
        let mut m = Machine::new(1);
        assert_eq!(tasks(&m.plan(&npc_off, &scan(0, &both))), vec![B]);
        // police off: NPC acts, no cop, no star
        let police_off = Config { police: false, ..Config::default() };
        let mut m = Machine::new(1);
        let acts = m.plan(&police_off, &scan(0, &both));
        assert_eq!(tasks(&acts), vec![A]);
        assert!(!acts.contains(&Act::SetWanted(1)));
        // both on, then each off in turn undoes only its own
        let cfg = Config::default();
        let mut m = Machine::new(1);
        m.plan(&cfg, &scan(0, &both));
        assert_eq!(m.tasked().len(), 2);
        let acts = m.plan(&npc_off, &scan(100, &both));
        assert!(acts.contains(&Act::Clear(A, Why::NpcOff)) && !acts.iter().any(|a| matches!(a, Act::Clear(h, _) if *h == B)), "{acts:?}");
        let acts = m.plan(&Config { npc: false, police: false, ..Config::default() }, &scan(200, &both));
        assert!(acts.contains(&Act::Clear(B, Why::MasterOff)) && acts.contains(&Act::State(false, "off")), "{acts:?}");
        assert!(m.tasked().is_empty());
    }

    #[test]
    fn undo_bookkeeping() {
        let cfg = Config::default();
        let mut m = Machine::new(1);
        let acts = m.plan(&cfg, &scan(0, &[Cand::street(A, 5.0)]));
        assert!(acts.contains(&Act::State(true, "fur_worn")));
        // the menu opens: restore, paused
        let acts = m.plan(&cfg, &Scan { pause: Some(Pause::MenuOpen), ..scan(100, &[Cand::street(A, 5.0)]) });
        assert_eq!(acts, vec![Act::State(false, "menu_open"), Act::Clear(A, Why::Paused(Pause::MenuOpen))]);
        assert!(m.plan(&cfg, &Scan { pause: Some(Pause::MenuOpen), ..scan(200, &[Cand::street(B, 5.0)]) }).is_empty(), "nothing while paused");
        // left the radius + hysteresis
        let mut m = Machine::new(1);
        m.plan(&cfg, &scan(0, &[Cand::street(A, 5.0)]));
        assert!(m.plan(&cfg, &scan(500, &[Cand::street(A, 24.9)])).iter().all(|a| !matches!(a, Act::Clear(..))), "inside the band");
        assert!(m.plan(&cfg, &scan(1_000, &[Cand::street(A, 25.1)])).contains(&Act::Clear(A, Why::LeftRange)));
        // gone from the nearby list
        let mut m = Machine::new(1);
        m.plan(&cfg, &scan(0, &[Cand::street(A, 5.0)]));
        assert!(m.plan(&cfg, &scan(500, &[])).contains(&Act::Clear(A, Why::Gone)));
        // forgotten after FORGET_MS unseen: a recycled handle is decided again
        assert!(m.decided(A).is_some());
        m.plan(&cfg, &scan(500 + FORGET_MS, &[]));
        assert!(m.decided(A).is_none());
        // death and respawn restore like the menu
        let mut m = Machine::new(1);
        m.plan(&cfg, &scan(0, &[Cand::street(A, 5.0)]));
        assert!(m.plan(&cfg, &Scan { pause: Some(Pause::PlayerDead), ..scan(100, &[]) }).contains(&Act::Clear(A, Why::Paused(Pause::PlayerDead))));
        // fault: clears and stays off
        let mut m = Machine::new(1);
        m.plan(&cfg, &scan(0, &[Cand::street(A, 5.0)]));
        assert_eq!(m.fault(), vec![Act::Clear(A, Why::Fault)]);
        assert!(m.plan(&cfg, &scan(100_000, &[Cand::street(B, 5.0)])).is_empty());
    }

    #[test]
    fn a_wanted_cap_of_zero_means_no_star_no_call_and_cops_only_look() {
        let cfg = Config::default();
        for cap in [Some(0), None] {
            let mut m = Machine::new(5);
            let acts = m.plan(&cfg, &Scan { max_wanted: cap, ..scan(0, &[cop(A, 10.0, true)]) });
            assert!(acts.contains(&Act::Task(A, Reaction::Stare)) && !acts.iter().any(|a| matches!(a, Act::SetWanted(_) | Act::Spotted(_))), "{cap:?} {acts:?}");
            let w = caller(5);
            let mut m = Machine::new(5);
            let acts = m.plan(&cfg, &Scan { max_wanted: cap, ..scan(0, &[Cand::street(w, 8.0)]) });
            assert!(tasks(&acts) == vec![w] && !acts.contains(&Act::Task(w, Reaction::Call)), "{cap:?} {acts:?}");
            // street NPCs still react (a fist fight stays a fist fight)
            let f = handle_with(Reaction::Fight, 5);
            let mut m = Machine::new(5);
            assert!(m.plan(&cfg, &Scan { max_wanted: cap, ..scan(0, &[Cand::street(f, 5.0)]) }).contains(&Act::Task(f, Reaction::Fight)));
        }
        // the cap back up (the mission ended): the same cop harasses after his cooldown
        let mut m = Machine::new(5);
        m.plan(&cfg, &Scan { max_wanted: Some(0), ..scan(0, &[cop(A, 10.0, true)]) });
        let acts = m.plan(&cfg, &scan(PED_COOLDOWN_MS, &[cop(A, 10.0, true)]));
        assert!(acts.contains(&Act::Task(A, Reaction::Harass)) && acts.contains(&Act::SetWanted(1)), "{acts:?}");
    }

    #[test]
    fn a_ped_a_mission_takes_over_is_let_go_not_cleared() {
        let cfg = Config::default();
        for taken in [Cand { street: false, ..Cand::street(A, 5.0) }, Cand { story: true, ..Cand::street(A, 5.0) }] {
            let mut m = Machine::new(1);
            m.plan(&cfg, &scan(0, &[Cand::street(A, 5.0)]));
            let acts = m.plan(&cfg, &scan(500, &[taken]));
            assert!(acts.contains(&Act::Clear(A, Why::TakenOver)), "{acts:?}");
            assert!(m.tasked().is_empty());
        }
    }

    #[test]
    fn a_cutscene_pauses_and_restores() {
        let cfg = Config::default();
        let mut m = Machine::new(1);
        m.plan(&cfg, &scan(0, &[Cand::street(A, 5.0)]));
        let acts = m.plan(&cfg, &Scan { pause: Some(Pause::Cutscene), ..scan(100, &[Cand::street(A, 5.0)]) });
        assert_eq!(acts, vec![Act::State(false, "cutscene"), Act::Clear(A, Why::Paused(Pause::Cutscene))]);
        assert!(m.plan(&cfg, &Scan { pause: Some(Pause::Cutscene), ..scan(20_000, &[Cand::street(B, 5.0)]) }).is_empty());
    }

    #[test]
    fn a_new_level_decides_again() {
        let calm = Config { anger: 0, ..Config::default() };
        let riot = Config { anger: 100, ..Config::default() };
        // a Wary caller, then Calm: no call
        let w = caller(5);
        let mut m = Machine::new(5);
        m.plan(&Config::default(), &scan(0, &[Cand::street(w, 8.0)]));
        assert_eq!(m.decided(w), Some(Reaction::Call));
        m.plan(&calm, &Scan { pause: Some(Pause::MenuOpen), ..scan(1_000, &[Cand::street(w, 8.0)]) });
        let acts = m.plan(&calm, &scan(PED_COOLDOWN_MS, &[Cand::street(w, 8.0)]));
        assert!(tasks(&acts) == vec![w] && !acts.iter().any(|a| matches!(a, Act::Task(_, Reaction::Call))), "{acts:?}");
        assert!(!m.decided(w).is_some_and(Reaction::is_fight));
        // a Calm starer turns into a fighter at Riot when its roll says so
        let f = (1..10_000u64).map(|i| (i, i * 7)).find(|h| npc_reaction(roll(*h, 5), false, true, 0) == Reaction::Stare && npc_reaction(roll(*h, 5), false, true, 100) == Reaction::Fight).unwrap();
        let mut m = Machine::new(5);
        m.plan(&calm, &scan(0, &[Cand::street(f, 5.0)]));
        assert_eq!(m.decided(f), Some(Reaction::Stare));
        // the level changes in the menu (which clears what we tasked)
        m.plan(&riot, &Scan { pause: Some(Pause::MenuOpen), ..scan(1_000, &[Cand::street(f, 5.0)]) });
        assert!(m.plan(&riot, &scan(PED_COOLDOWN_MS, &[Cand::street(f, 5.0)])).contains(&Act::Task(f, Reaction::Fight)));
    }

    /// Each Settings level against its help line (cac_core::menu_settings::help): shares over all rolls.
    #[test]
    fn each_level_does_what_its_help_says() {
        use cac_core::menu_settings as ms;
        let share = |f: &dyn Fn(u32) -> bool| (0..1000).filter(|&r| f(r)).count() as f32 / 1000.0;
        let level = |a: u32| {
            let fight = share(&|r| npc_reaction(r, false, true, a).is_fight());
            let draw = share(&|r| npc_reaction(r, true, true, a) == Reaction::Armed);
            // over every pair of rolls: a ped that does not fight and whose call roll says call
            let call = share(&|r| !npc_reaction(r, false, true, a).is_fight()) * share(&|r| calls_police(r, a));
            let cops = share(&|r| cop_harasses(r, a));
            (fight, draw, call, cops, pace(Class::Npc, a).0)
        };
        let names: Vec<String> = (0..=4).map(|i| ms::shown(ms::FUR_ANGER, (i * 25) as f32)).collect();
        assert_eq!(names, ["Calm", "Wary", "Hostile", "Furious", "Riot"]);
        // Calm: people stare or keep away; nobody calls the cops (and cops only look: no star)
        assert_eq!(level(0), (0.0, 0.0, 0.0, 0.0, NPC_GAP_MS));
        // Wary: a few fight, some call, cops hassle
        let (f, d, c, k, _) = level(25);
        assert!(f > 0.0 && f < 0.05 && d > 0.0 && c > 0.10 && k == 1.0, "{f} {d} {c} {k}");
        // Hostile: about 1 in 5 fight; armed ones may draw
        let (f, d, _, _, _) = level(50);
        assert!((0.18..0.25).contains(&f) && d > 0.25, "{f} {d}");
        // Furious: about 2 in 5 fight; many others call
        let (f, _, c, _, _) = level(75);
        assert!((0.37..0.44).contains(&f) && c > 0.15, "{f} {c}");
        // Riot: most fight or call, and fast
        let (f, _, c, _, gap) = level(100);
        assert!(f + c > 0.7 && gap < NPC_GAP_MS / 2, "{f} {c} {gap}");
    }

    #[test]
    fn fighters_left_to_the_game_and_kinds_reported() {
        let cfg = Config::default();
        let mut m = Machine::new(5);
        assert!(tasks(&m.plan(&cfg, &scan(0, &[Cand { in_combat: true, ..Cand::street(A, 5.0) }]))).is_empty());
        let f = handle_with(Reaction::Fight, 5);
        let acts = m.plan(&cfg, &scan(10_000, &[Cand::street(f, 5.0)]));
        assert!(acts.contains(&Act::Task(f, Reaction::Fight)), "{acts:?}");
        assert!(Reaction::Fight.is_fight() && !Reaction::Flee.is_fight());
    }
}
