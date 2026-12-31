//! Menu calm, pure part (host-tested in dll/probe-pure). Owner run 38 (12-11): "clicking seemed to cause a fight, why
//! aren't npcs frozen?" (world_freeze is off: its 0.05 time scale stuck after close). Replacement, only while the
//! Villain Wear menu is open: ambient human peds within `RADIUS_M` of the player are calmed, and each one we calmed is
//! released on close, fault or unload. Config `menu_calm = on|off` (villain-wear-render.txt, default on).
//!
//! Calm (live part, menu_calm.rs; natives cited there): CLEAR_PED_TASKS (stops a fight or flight already running),
//! SET_BLOCKING_OF_NON_TEMPORARY_EVENTS TRUE (no new reaction to shots, bumps or the player), FREEZE_ENTITY_POSITION
//! TRUE (stands still). Release: FREEZE_ENTITY_POSITION FALSE and SET_BLOCKING_OF_NON_TEMPORARY_EVENTS FALSE, only on
//! the handles recorded here, only if the ped still exists. The cleared task is not given back: the game's ambient AI
//! picks the ped's next task itself (no native reads a task back).
//!
//! Never touched: the player, a player or the other protagonist, our own peds (preview copy, parlor ped), peds that
//! fur_hostility has tasked (it pauses and clears its own on menu open; it owns them until then), animals (furry_aggro
//! owns predators; only humans are calmed), dead peds, story characters, any ped whose population type is not a street
//! type (1..=5, the fur_hostility / Kerosene rule: mission and scene peds are left alone), peds in a vehicle (a frozen
//! driver would strand the car).

/// Ped handle as VISE passes it (16 bytes, two cells).
pub type H = (u64, u64);

pub const SCAN_MS: u64 = 200;
/// Peds farther from the player than this are not calmed (a calmed ped that walks off stays calmed until close).
pub const RADIUS_M: f32 = 45.0;
/// At most this many calmed peds at once.
pub const MAX_CALMED: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// `menu_calm = on|off`, default on.
    pub on: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config { on: true }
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
            if k != "menu_calm" {
                continue;
            }
            match v.as_str() {
                "on" => c.on = true,
                "off" => c.on = false,
                _ => w.push(format!("menu_calm = {v}: on or off; kept {}", if c.on { "on" } else { "off" })),
            }
        }
        (c, w)
    }
}

/// The facts of one nearby ped (the live part reads them; defaults are the safe "leave it alone" answers).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cand {
    pub h: H,
    pub dist_m: f32,
    pub player_or_protagonist: bool,
    /// Our preview copy or parlor ped.
    pub ours: bool,
    /// fur_hostility has it tasked right now.
    pub fur_tasked: bool,
    pub human: bool,
    pub dead: bool,
    /// Population type 1..=5.
    pub street: bool,
    pub story: bool,
    pub in_vehicle: bool,
    /// Ped is actively in combat with the player (`IS_PED_IN_COMBAT`): calmed even if not pop 1..=5 or non-human.
    pub in_combat: bool,
}

impl Cand {
    /// A plain street pedestrian at `dist_m` (tests and the live part start here).
    pub fn street(h: H, dist_m: f32) -> Cand {
        Cand { h, dist_m, player_or_protagonist: false, ours: false, fur_tasked: false, human: true, dead: false, street: true, story: false, in_vehicle: false, in_combat: false }
    }

    /// Whether this ped may be calmed.
    pub fn eligible(&self) -> bool {
        (self.h.0 | self.h.1) != 0
            && self.dist_m <= RADIUS_M
            && !self.player_or_protagonist
            && !self.ours
            && !self.fur_tasked
            && !self.dead
            && !self.story
            && !self.in_vehicle
            && ((self.human && self.street) || self.in_combat)
    }
}

/// What the live part does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// Calm this ped (clear tasks, block events, freeze) and record it.
    Calm(H),
    /// Release this ped (unfreeze, unblock events).
    Release(H),
    /// The feature went on (menu opened) or off (`why`), with the number of peds calmed when it went off.
    On,
    Off(&'static str, usize),
}

#[derive(Debug, Default)]
pub struct Machine {
    calmed: Vec<H>,
    on: bool,
    pub disabled: bool,
}

impl Machine {
    pub fn new() -> Machine {
        Machine::default()
    }

    pub fn calmed(&self) -> &[H] {
        &self.calmed
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// One scan. `open` = the menu is open; `cands` = the nearby peds' facts (empty while closed).
    pub fn plan(&mut self, cfg: &Config, open: bool, cands: &[Cand]) -> Vec<Act> {
        if self.disabled {
            return Vec::new();
        }
        if !open || !cfg.on {
            return if self.on { self.release_all(if open { "config_off" } else { "menu_closed" }) } else { Vec::new() };
        }
        let mut acts = Vec::new();
        if !self.on {
            self.on = true;
            acts.push(Act::On);
        }
        for c in cands {
            if self.calmed.len() >= MAX_CALMED {
                break;
            }
            if c.eligible() && !self.calmed.contains(&c.h) {
                self.calmed.push(c.h);
                acts.push(Act::Calm(c.h));
            }
        }
        // a calmed ped that turned out to be ours or fur_hostility's (seen so only now) is given back at once
        for c in cands {
            if (c.ours || c.fur_tasked || c.player_or_protagonist) && self.calmed.contains(&c.h) {
                self.calmed.retain(|h| *h != c.h);
                acts.push(Act::Release(c.h));
            }
        }
        acts
    }

    /// Releases every calmed ped (close, unload). The machine stays usable.
    pub fn release_all(&mut self, why: &'static str) -> Vec<Act> {
        let n = self.calmed.len();
        let mut acts: Vec<Act> = self.calmed.drain(..).map(Act::Release).collect();
        if self.on {
            self.on = false;
            acts.push(Act::Off(why, n));
        }
        acts
    }

    /// A fault: release everything and stay off for the session.
    pub fn fault(&mut self) -> Vec<Act> {
        let acts = self.release_all("fault");
        self.disabled = true;
        acts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: H = (1, 0xA);
    const B: H = (2, 0xB);
    const C: H = (3, 0xC);

    fn on() -> Config {
        Config::default()
    }

    #[test]
    fn config_defaults_on_and_parses_off() {
        assert_eq!(Config::parse("").0, Config { on: true });
        assert_eq!(Config::parse("menu_calm = off # owner").0, Config { on: false });
        assert_eq!(Config::parse("MENU_CALM=On").0, Config { on: true });
        let (c, w) = Config::parse("menu_calm = maybe");
        assert!(c.on);
        assert_eq!(w.len(), 1);
        // other keys are not ours
        assert_eq!(Config::parse("menu_calm_radius = off\nworld_freeze = off").0, Config { on: true });
    }

    #[test]
    fn nothing_happens_while_the_menu_is_closed() {
        let mut m = Machine::new();
        assert!(m.plan(&on(), false, &[Cand::street(A, 3.0)]).is_empty());
        assert!(!m.is_on());
    }

    #[test]
    fn opening_calms_eligible_peds_once_and_closing_releases_exactly_those() {
        let mut m = Machine::new();
        let acts = m.plan(&on(), true, &[Cand::street(A, 3.0), Cand::street(B, 12.0)]);
        assert_eq!(acts, vec![Act::On, Act::Calm(A), Act::Calm(B)]);
        // the next scan: A again (no second calm), C new
        assert_eq!(m.plan(&on(), true, &[Cand::street(A, 3.0), Cand::street(C, 29.0)]), vec![Act::Calm(C)]);
        // B is no longer listed but stays calmed until close
        assert_eq!(m.calmed(), &[A, B, C]);
        let acts = m.plan(&on(), false, &[]);
        assert_eq!(acts, vec![Act::Release(A), Act::Release(B), Act::Release(C), Act::Off("menu_closed", 3)]);
        assert!(m.calmed().is_empty());
        assert!(m.plan(&on(), false, &[]).is_empty(), "closed twice: nothing more");
        // reopening starts again
        assert_eq!(m.plan(&on(), true, &[Cand::street(A, 3.0)]), vec![Act::On, Act::Calm(A)]);
    }

    #[test]
    fn the_exclusions_are_never_calmed() {
        let far = Cand::street(A, RADIUS_M + 0.1);
        let player = Cand { player_or_protagonist: true, ..Cand::street(A, 1.0) };
        let copy = Cand { ours: true, ..Cand::street(A, 0.2) };
        let fur = Cand { fur_tasked: true, ..Cand::street(A, 5.0) };
        let animal = Cand { human: false, ..Cand::street(A, 5.0) };
        let dead = Cand { dead: true, ..Cand::street(A, 5.0) };
        let mission = Cand { street: false, ..Cand::street(A, 5.0) };
        let story = Cand { story: true, ..Cand::street(A, 5.0) };
        let driver = Cand { in_vehicle: true, ..Cand::street(A, 5.0) };
        let null = Cand::street((0, 0), 1.0);
        for c in [far, player, copy, fur, animal, dead, mission, story, driver, null] {
            assert!(!c.eligible(), "{c:?}");
            let mut m = Machine::new();
            assert_eq!(m.plan(&on(), true, &[c]), vec![Act::On], "{c:?}");
        }
        assert!(Cand::street(A, RADIUS_M).eligible());
        // A non-street ped or animal actively fighting the player IS calmed, while story/driver/ours remain excluded.
        assert!(Cand { street: false, in_combat: true, ..Cand::street(A, 5.0) }.eligible());
        assert!(Cand { human: false, street: false, in_combat: true, ..Cand::street(A, 5.0) }.eligible());
        assert!(!Cand { story: true, in_combat: true, ..Cand::street(A, 5.0) }.eligible());
    }

    #[test]
    fn a_calmed_ped_that_turns_out_ours_or_fur_tasked_is_given_back() {
        let mut m = Machine::new();
        m.plan(&on(), true, &[Cand::street(A, 3.0), Cand::street(B, 3.0)]);
        let acts = m.plan(&on(), true, &[Cand { ours: true, ..Cand::street(A, 3.0) }, Cand { fur_tasked: true, ..Cand::street(B, 3.0) }]);
        assert_eq!(acts, vec![Act::Release(A), Act::Release(B)]);
        assert!(m.calmed().is_empty());
        assert_eq!(m.plan(&on(), false, &[]), vec![Act::Off("menu_closed", 0)]);
    }

    #[test]
    fn config_off_while_open_releases_and_the_cap_holds() {
        let mut m = Machine::new();
        let many: Vec<Cand> = (1..=(MAX_CALMED as u64 + 10)).map(|i| Cand::street((i, i), 5.0)).collect();
        let acts = m.plan(&on(), true, &many);
        assert_eq!(acts.iter().filter(|a| matches!(a, Act::Calm(_))).count(), MAX_CALMED);
        let acts = m.plan(&Config { on: false }, true, &many);
        assert_eq!(acts.len(), MAX_CALMED + 1);
        assert_eq!(acts.last(), Some(&Act::Off("config_off", MAX_CALMED)));
    }

    #[test]
    fn a_fault_releases_everything_and_stays_off() {
        let mut m = Machine::new();
        m.plan(&on(), true, &[Cand::street(A, 3.0)]);
        assert_eq!(m.fault(), vec![Act::Release(A), Act::Off("fault", 1)]);
        assert!(m.disabled);
        assert!(m.plan(&on(), true, &[Cand::street(B, 3.0)]).is_empty());
        assert!(m.plan(&on(), false, &[]).is_empty());
    }
}
