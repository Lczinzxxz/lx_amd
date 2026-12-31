//! Pure logic of the card capture's photo session (owner 12-10: captures need "a bright area with good lighting for
//! consistent photos"; chosen spot: Southpoint Airfield). The game side is `photo_spot.rs`. Std only, host-tested by
//! `card-capture-pure/` (`cargo +1.98.1 test --offline`).
//!
//! * `Config`: `card_capture_session = on|off` (default off), `photo_spot = x,y[,z]`, `photo_heading` (degrees),
//!   `photo_fade = on|off` (default off, UNVERIFIED natives), `photo_weather` (default am_clear), `photo_stream_ms`.
//! * `SpotFile`: villain-wear-photo-spot.txt beside the DLL (the "Set photo spot" button, or the first live ground
//!   find), and `effective`: which spot a session uses.
//! * `Checks` / `refusal`: why a session may not start (vehicle, not on foot, wanted, cutscene, ...).
//! * `GroundFind` / `ExactHold`: Kerosene's teleport landing (src/teleport.cpp, MIT), as tick-driven steps.
//! * `Session`: the whole session as a state machine: inputs per script tick in, actions for the game side out.
//!
//! Spot: Southpoint Airfield, Kerosene data/locations.txt L1562 (x -2776.2, y -4421.3, z 0 = find the ground); the
//! positions come from the landmarks data (its contributors, CC BY 4.0; NOTICE.md).
//! Heading: no native giving the sun's direction is known for 1.0.2.1 (VISE docs: only _GET_SUNRISE_TIME /
//! _GET_SUNSET_TIME and the timecycle's sun scalar), so the default is 0 and UNVERIFIED: the section camera stands in
//! front of the copy, so the sun is behind the camera when the copy faces the sun (at noon in Leonida, ~25 N, the
//! sun is to the south: heading 180 by the usual convention of 0 = north, counter-clockwise; UNVERIFIED in this game).

/// Kerosene data/locations.txt L1562 "Southpoint Airfield" (CC BY 4.0).
pub const DEFAULT_X: f32 = -2776.2;
pub const DEFAULT_Y: f32 = -4421.3;
/// No offline evidence for the ground height there: `None` = found live (Kerosene's method) and then saved.
pub const DEFAULT_Z: Option<f32> = None;
pub const DEFAULT_HEADING_DEG: f32 = 0.0;
pub const DEFAULT_WEATHER: &str = "am_clear";
pub const FILE: &str = "villain-wear-photo-spot.txt";

pub const STREAM_MS: u64 = 3_000;
const STREAM_MIN_MS: u64 = 500;
const STREAM_MAX_MS: u64 = 15_000;
/// After the world is held and the weather set: the light settles before the first capture.
pub const SETTLE_MS: u64 = 1_500;
const FADE_WAIT_MS: u64 = 1_500;
const COPY_WAIT_MS: u64 = 3_000;
const FREEZE_WAIT_MS: u64 = 2_000;
const REFUSE_RETRY_MS: u64 = 2_000;
/// The ped's root stands about 1 m above its feet (Kerosene teleport.cpp `lift`).
pub const PED_LIFT: f32 = 1.0;
const WATCH_MS: u64 = 2_500;
/// Below the place it was put by this much: fallen through (Kerosene: ground - 4).
const SINK_M: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub x: f32,
    pub y: f32,
    /// The root height to stand at (ground + 1 m); None = find the ground.
    pub z: Option<f32>,
    pub heading_deg: f32,
}

impl Spot {
    pub fn heading_rad(&self) -> f32 {
        self.heading_deg.to_radians()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub session: bool,
    pub spot: Spot,
    pub fade: bool,
    pub weather: String,
    pub stream_ms: u64,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            session: false,
            spot: Spot { x: DEFAULT_X, y: DEFAULT_Y, z: DEFAULT_Z, heading_deg: DEFAULT_HEADING_DEG },
            fade: false,
            weather: DEFAULT_WEATHER.into(),
            stream_ms: STREAM_MS,
        }
    }
}

fn value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let mut out = None;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = line.split_once('=') else { continue };
        if k.trim().eq_ignore_ascii_case(key) {
            out = Some(v.trim());
        }
    }
    out
}

fn onoff(v: &str) -> Option<bool> {
    match v.to_ascii_lowercase().as_str() {
        "on" | "1" | "yes" | "true" => Some(true),
        "off" | "0" | "no" | "false" => Some(false),
        _ => None,
    }
}

fn finite(v: &str) -> Option<f32> {
    v.trim().parse::<f32>().ok().filter(|f| f.is_finite())
}

/// Leonida's map is within about +-10 km (Kerosene locations.txt); heights within the game's -200..2000 m.
fn plausible(x: f32, y: f32, z: Option<f32>) -> bool {
    x.abs() < 20_000.0 && y.abs() < 20_000.0 && z.is_none_or(|z| (-200.0..2_000.0).contains(&z))
}

/// `x,y` or `x,y,z` (z 0 = find the ground, as in Kerosene's locations.txt).
pub fn parse_xyz(v: &str) -> Option<(f32, f32, Option<f32>)> {
    let p: Vec<&str> = v.split(',').collect();
    let (x, y) = (finite(p.first()?)?, finite(p.get(1)?)?);
    let z = match p.get(2) {
        None => None,
        Some(z) => Some(finite(z)?).filter(|z| *z != 0.0),
    };
    (p.len() <= 3 && plausible(x, y, z)).then_some((x, y, z))
}

impl Config {
    /// Reads the keys from villain-wear-render.txt. Returns warnings.
    pub fn parse(text: &str) -> (Config, Vec<String>) {
        let mut c = Config::default();
        let mut w = Vec::new();
        if let Some(v) = value(text, "card_capture_session") {
            match onoff(v) {
                Some(b) => c.session = b,
                None => w.push(format!("card_capture_session = {v:?}: on or off; off used")),
            }
        }
        if let Some(v) = value(text, "photo_spot") {
            match parse_xyz(v) {
                Some((x, y, z)) => {
                    c.spot.x = x;
                    c.spot.y = y;
                    c.spot.z = z;
                }
                None => w.push(format!("photo_spot = {v:?}: x,y or x,y,z on the map; Southpoint Airfield used")),
            }
        }
        if let Some(v) = value(text, "photo_heading") {
            match finite(v) {
                Some(h) => c.spot.heading_deg = h.rem_euclid(360.0),
                None => w.push(format!("photo_heading = {v:?}: degrees; {DEFAULT_HEADING_DEG} used")),
            }
        }
        if let Some(v) = value(text, "photo_fade") {
            match onoff(v) {
                Some(b) => c.fade = b,
                None => w.push(format!("photo_fade = {v:?}: on or off; off used")),
            }
        }
        if let Some(v) = value(text, "photo_weather") {
            if !v.is_empty() && v.len() <= 48 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                c.weather = v.to_ascii_lowercase();
            } else {
                w.push(format!("photo_weather = {v:?}: a weather type name; {DEFAULT_WEATHER} used"));
            }
        }
        if let Some(v) = value(text, "photo_stream_ms") {
            match v.parse::<u64>() {
                Ok(ms) if (STREAM_MIN_MS..=STREAM_MAX_MS).contains(&ms) => c.stream_ms = ms,
                _ => w.push(format!("photo_stream_ms = {v:?}: {STREAM_MIN_MS} to {STREAM_MAX_MS}; {STREAM_MS} used")),
            }
        }
        (c, w)
    }
}

/// Who wrote the spot file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The owner's "Set photo spot": always wins over the config.
    Set,
    /// The first live ground find at the configured x, y: used only while the config still names that x, y.
    GroundFind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpotFile {
    pub source: Source,
    pub spot: Spot,
}

impl SpotFile {
    pub fn parse(text: &str) -> Option<SpotFile> {
        let source = match value(text, "source").map(|s| s.to_ascii_lowercase()) {
            Some(s) if s == "set" => Source::Set,
            Some(s) if s == "ground_find" => Source::GroundFind,
            _ => return None,
        };
        let (x, y, z) = (finite(value(text, "x")?)?, finite(value(text, "y")?)?, finite(value(text, "z")?)?);
        let h = value(text, "heading_deg").and_then(finite).unwrap_or(DEFAULT_HEADING_DEG);
        plausible(x, y, Some(z)).then_some(SpotFile { source, spot: Spot { x, y, z: Some(z), heading_deg: h.rem_euclid(360.0) } })
    }

    pub fn format(&self) -> String {
        let z = self.spot.z.unwrap_or(0.0);
        format!(
            "# Villain Wear photo spot for the card capture session. Written by the game ({}); overrides photo_spot and\n\
             # photo_heading in villain-wear-render.txt ({}). z is where the character's root stands (ground + 1 m).\n\
             # Delete this file to go back to the config.\n\
             source = {}\nx = {:.2}\ny = {:.2}\nz = {:.2}\nheading_deg = {:.1}\n",
            match self.source {
                Source::Set => "the Set photo spot button",
                Source::GroundFind => "the first ground find at the configured spot",
            },
            match self.source {
                Source::Set => "always",
                Source::GroundFind => "only while photo_spot names the same x, y",
            },
            match self.source {
                Source::Set => "set",
                Source::GroundFind => "ground_find",
            },
            self.spot.x,
            self.spot.y,
            z,
            self.spot.heading_deg
        )
    }
}

/// The spot a session uses and where it came from.
pub fn effective(cfg: Spot, file: Option<SpotFile>) -> (Spot, &'static str) {
    match file {
        Some(f) if f.source == Source::Set => (f.spot, "file_set"),
        Some(f) if (f.spot.x - cfg.x).abs() <= 0.5 && (f.spot.y - cfg.y).abs() <= 0.5 => {
            // the found height, the config's heading (the owner may change the heading alone)
            (Spot { z: f.spot.z, ..cfg }, "file_ground_find")
        }
        _ => (cfg, if cfg.z.is_some() { "config_exact" } else { "config_find_ground" }),
    }
}

/// What the game said about the player before a session. `None` = that read failed (refused: unknown is not safe).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Checks {
    pub in_vehicle: Option<bool>,
    pub on_foot: Option<bool>,
    pub wanted: Option<i32>,
    pub cutscene: Option<bool>,
    pub faded_out: Option<bool>,
    pub switching: Option<bool>,
    pub control_on: Option<bool>,
    pub dead: Option<bool>,
    pub ragdoll: Option<bool>,
    pub falling: Option<bool>,
    pub in_air: Option<bool>,
    pub in_water: Option<bool>,
    /// Our own model change is under way.
    pub model_busy: bool,
}

/// Why a session may not start now; None = it may.
pub fn refusal(c: &Checks) -> Option<&'static str> {
    let yes = |v: Option<bool>, unread: &'static str, why: &'static str| match v {
        None => Some(unread),
        Some(true) => Some(why),
        Some(false) => None,
    };
    if c.model_busy {
        return Some("model_change_busy");
    }
    yes(c.in_vehicle, "vehicle_unread", "in_vehicle")
        .or_else(|| yes(c.on_foot.map(|b| !b), "on_foot_unread", "not_on_foot"))
        .or_else(|| match c.wanted {
            None => Some("wanted_unread"),
            Some(n) if n > 0 => Some("wanted"),
            Some(_) => None,
        })
        .or_else(|| yes(c.cutscene, "cutscene_unread", "cutscene"))
        .or_else(|| yes(c.faded_out, "fade_unread", "screen_faded_out"))
        .or_else(|| yes(c.switching, "switch_unread", "player_switch"))
        // IS_PLAYER_CONTROL_ON is NOT a refusal: run 15 (12-10 23:17) read it off in free play with the menu open, so
        // it cannot stand in for a mission check. No mission-flag native is known for 1.0.2.1; cutscene covers scenes.
        .or_else(|| yes(c.dead, "dead_unread", "dead"))
        .or_else(|| yes(c.ragdoll, "ragdoll_unread", "ragdoll"))
        .or_else(|| yes(c.falling, "falling_unread", "falling"))
        .or_else(|| yes(c.in_air, "in_air_unread", "in_air"))
        .or_else(|| yes(c.in_water, "in_water_unread", "in_water"))
}

/// Kerosene teleport.cpp `kSteps`: held this high while the collision streams in, this long at most.
pub const STEPS: [(f32, u64); 7] = [(40.0, 1400), (140.0, 700), (8.0, 700), (280.0, 600), (450.0, 600), (650.0, 600), (850.0, 600)];
const GROUND_BUDGET_MS: u64 = 10_000;
const SETTLE_MIN_MS: u64 = 200;
const SETTLE_MAX_MS: u64 = 1_500;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GStep {
    /// Hold the player at this root height over (x, y) this tick (and ask for the collision there).
    Hold(f32),
    /// The ground; `said`: the game reported the collision loaded (else found by the probe alone).
    Done { ground: f32, said: bool, ms: u64 },
    Failed { ms: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum GPhase {
    Search { i: usize, since: u64 },
    Settle { cand: f32, same_since: u64, since: u64, said: bool },
}

/// Kerosene `findGround`, one tick at a time: the probe (`GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD` from 1000 m down,
/// which answers only where collision has loaded) and the game's "collision loaded around the player" go in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GroundFind {
    start: u64,
    ph: GPhase,
}

impl GroundFind {
    pub fn new(now: u64) -> GroundFind {
        GroundFind { start: now, ph: GPhase::Search { i: 0, since: now } }
    }

    /// Where to hold the player before the first probe.
    pub fn first_hold() -> f32 {
        STEPS[0].0
    }

    pub fn step(&mut self, now: u64, probe: Option<f32>, loaded: bool) -> GStep {
        let total = now.saturating_sub(self.start);
        match self.ph {
            GPhase::Search { i, since } => {
                if let Some(g) = probe.filter(|g| g.is_finite()) {
                    self.ph = GPhase::Settle { cand: g, same_since: now, since: now, said: loaded };
                    return GStep::Hold(g + PED_LIFT);
                }
                if total >= GROUND_BUDGET_MS {
                    return GStep::Failed { ms: total };
                }
                let (h, ms) = STEPS[i % STEPS.len()];
                if now.saturating_sub(since) >= ms {
                    let n = i + 1;
                    self.ph = GPhase::Search { i: n, since: now };
                    return GStep::Hold(STEPS[n % STEPS.len()].0);
                }
                GStep::Hold(h)
            }
            GPhase::Settle { mut cand, mut same_since, since, mut said } => {
                if let Some(g) = probe.filter(|g| g.is_finite()) {
                    if (g - cand).abs() > 0.3 {
                        cand = g; // more came in (a roof, a hilltop's detail): follow it
                        same_since = now;
                    }
                }
                said |= loaded;
                let (same, t) = (now.saturating_sub(same_since), now.saturating_sub(since));
                if (same >= SETTLE_MIN_MS && (loaded || t >= 600)) || t >= SETTLE_MAX_MS {
                    return GStep::Done { ground: cand, said, ms: total };
                }
                self.ph = GPhase::Settle { cand, same_since, since, said };
                GStep::Hold(cand + PED_LIFT)
            }
        }
    }
}

/// Kerosene `holdUntilLoaded`: held at an exact spot until the game says its collision loaded or the probe answered
/// for 0.6 s, at least `min_ms`, at most `max_ms`. `Some(confirmed)` when done.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExactHold {
    start: u64,
    probe_since: Option<u64>,
    min_ms: u64,
    max_ms: u64,
    said: bool,
}

impl ExactHold {
    pub fn new(now: u64, min_ms: u64, max_ms: u64) -> ExactHold {
        ExactHold { start: now, probe_since: None, min_ms, max_ms, said: false }
    }

    pub fn step(&mut self, now: u64, probe_found: bool, loaded: bool) -> Option<bool> {
        let t = now.saturating_sub(self.start);
        self.probe_since = if probe_found { self.probe_since.or(Some(now)) } else { None };
        self.said |= loaded;
        let probe_long = self.probe_since.is_some_and(|s| now.saturating_sub(s) >= 600);
        if t >= self.min_ms && (loaded || probe_long) {
            return Some(true);
        }
        (t >= self.max_ms).then_some(false)
    }
}

/// Root position and heading (radians, as GET_ENTITY_HEADING gives it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub pos: [f32; 3],
    pub heading: f32,
}

/// One script tick's view of things, for `Session::step`.
#[derive(Clone, Copy, Debug, Default)]
pub struct In {
    pub now: u64,
    /// The card capture waits for the session (menu open, owner idle, copy dressed, something left to capture) or
    /// captures in it.
    pub want: bool,
    /// The owner touched the menu since the last tick.
    pub owner_input: bool,
    /// Only asked for when `Session::needs_start()`: the player's place, or why a session may not start.
    pub start: Option<Result<Place, &'static str>>,
    /// Ground under the spot (probe from 1000 m down), asked while finding or holding.
    pub probe: Option<f32>,
    pub loaded: bool,
    pub faded_out: bool,
    /// The preview copy took the last move asked of it.
    pub copy_moved: bool,
    /// The world freeze holds now.
    pub freeze_on: bool,
    /// The player's root height now (the watch after the way back).
    pub player_z: Option<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// FREEZE_ENTITY_POSITION on the player (true) or off with no speed (false).
    Hold(bool),
    /// SET_ENTITY_COORDS + SET_ENTITY_HEADING on the player.
    Put(Place),
    /// REQUEST_COLLISION_AT_COORD.
    Collision([f32; 3]),
    /// The preview copy to this place (preview_copy does it from its own script).
    MoveCopy(Place),
    FadeOut,
    FadeIn,
    /// The world freeze and noon held for the session (true) or given back (false).
    World(bool),
    WeatherClear,
    WeatherBack,
    /// The card capture may capture now.
    Ready(bool),
    /// Persist the spot (the first ground find at the configured spot).
    SaveSpot(Spot),
    /// A `photo_session_*` event: (event, detail).
    Log(&'static str, String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ph {
    Idle,
    FadeOut { since: u64 },
    Find(GroundFind),
    Exact(ExactHold),
    Stream { since: u64 },
    Copy { since: u64 },
    Freeze { since: u64 },
    Settle { since: u64 },
    Ready,
    BackFade { since: u64 },
    /// The way home; the number of sink rescues so far.
    Back(ExactHold, u8),
    Watch { until: u64, rescues: u8 },
}

/// Within this of the last session's home (metres, ground plane), a new session's home is that one.
const SAME_HOME_M: f32 = 0.5;

fn same_home(last: Option<Place>, now: Place) -> Place {
    match last {
        Some(l) if (l.pos[0] - now.pos[0]).hypot(l.pos[1] - now.pos[1]) < SAME_HOME_M && (l.pos[2] - now.pos[2]).abs() < 1.0 => l,
        _ => now,
    }
}

pub struct Session {
    pub cfg: Config,
    pub spot: Spot,
    /// Where the spot came from (`effective`); a ground find is saved only for a config spot without z.
    pub source: &'static str,
    ph: Ph,
    home: Option<Place>,
    /// The last session's home: a session that starts near it goes home to it, not to where the player was put back
    /// (owner 12-16: each Random moved her 0.2 m forward until she fell into the water).
    last_home: Option<Place>,
    at: Option<Place>,
    started: u64,
    why: &'static str,
    faded: bool,
    world: bool,
    weather: bool,
    /// After the owner's input ended a session, a new one waits until the owner is quiet for `OWNER_QUIET_MS` (or
    /// `want` drops).
    backoff: bool,
    owner_at: u64,
    refused: Option<&'static str>,
    refused_at: u64,
    /// A fault: off for the rest of the game session (after the way back).
    pub disabled: bool,
    pub sessions: u32,
}

/// Quiet time after the owner's last input before a session the owner ended starts again (ms).
pub const OWNER_QUIET_MS: u64 = 5_000;

impl Session {
    pub fn new(cfg: Config, spot: Spot, source: &'static str) -> Session {
        Session { cfg, spot, source, ph: Ph::Idle, home: None, last_home: None, at: None, started: 0, why: "", faded: false, world: false, weather: false, backoff: false, owner_at: 0, refused: None, refused_at: 0, disabled: false, sessions: 0 }
    }

    /// A new spot (the Set photo spot button); used from the next session.
    pub fn set_spot(&mut self, spot: Spot, source: &'static str) {
        self.spot = spot;
        self.source = source;
    }

    /// The game side reads the checks and the player's place this tick.
    pub fn needs_start(&self, now: u64, want: bool) -> bool {
        self.ph == Ph::Idle && want && !self.backoff && !self.disabled && (self.refused.is_none() || now.saturating_sub(self.refused_at) >= REFUSE_RETRY_MS)
    }

    /// The player is away from home (or on the way): the game side probes and holds.
    pub fn active(&self) -> bool {
        self.ph != Ph::Idle
    }

    pub fn ready(&self) -> bool {
        self.ph == Ph::Ready
    }

    /// The game side asks the ground probe this tick.
    pub fn wants_probe(&self) -> bool {
        matches!(self.ph, Ph::Find(_) | Ph::Exact(_) | Ph::Back(..))
    }

    /// Where the probe looks (x, y) this tick.
    pub fn probe_xy(&self) -> Option<(f32, f32)> {
        match self.ph {
            Ph::Find(_) | Ph::Exact(_) => Some((self.spot.x, self.spot.y)),
            Ph::Back(..) => self.home.map(|h| (h.pos[0], h.pos[1])),
            _ => None,
        }
    }

    /// A native faulted: the way back now (each step of it on its own), then off for the game session.
    pub fn fault(&mut self, now: u64, what: &str) -> Vec<Act> {
        self.disabled = true;
        let mut out = vec![Act::Log("photo_session_fault", format!("{what}; going back, session off for this run"))];
        if self.active() && !matches!(self.ph, Ph::BackFade { .. } | Ph::Back(..) | Ph::Watch { .. }) {
            self.go_back(now, "fault", &mut out);
        }
        out
    }

    /// A fault on the way back too: stop where things are (the player let go), session off.
    pub fn abandon(&mut self, now: u64) -> Vec<Act> {
        self.disabled = true;
        let mut out = vec![Act::Ready(false)];
        if self.active() {
            self.why = "fault_on_the_way_back";
            self.end(now, &mut out);
        }
        out
    }

    fn spot_place(&self, z: f32) -> Place {
        Place { pos: [self.spot.x, self.spot.y, z], heading: self.spot.heading_rad() }
    }

    fn go_spot(&mut self, now: u64, out: &mut Vec<Act>) {
        match self.spot.z {
            Some(z) => {
                let p = self.spot_place(z);
                out.push(Act::Put(p));
                out.push(Act::Collision(p.pos));
                self.ph = Ph::Exact(ExactHold::new(now, 250, 3_000));
            }
            None => {
                let p = self.spot_place(GroundFind::first_hold());
                out.push(Act::Put(p));
                out.push(Act::Collision(p.pos));
                self.ph = Ph::Find(GroundFind::new(now));
            }
        }
    }

    fn landed(&mut self, now: u64, z: f32, out: &mut Vec<Act>) {
        let p = self.spot_place(z);
        out.push(Act::Put(p));
        self.at = Some(p);
        self.ph = Ph::Stream { since: now };
    }

    /// Everything given back in reverse order, then the player put back home.
    fn go_back(&mut self, now: u64, why: &'static str, out: &mut Vec<Act>) {
        self.why = why;
        out.push(Act::Ready(false));
        if std::mem::take(&mut self.weather) {
            out.push(Act::WeatherBack);
        }
        if std::mem::take(&mut self.world) {
            out.push(Act::World(false));
        }
        if self.cfg.fade && !self.faded {
            out.push(Act::FadeOut);
            self.faded = true;
            self.ph = Ph::BackFade { since: now };
        } else {
            self.put_home(now, out);
        }
    }

    fn put_home(&mut self, now: u64, out: &mut Vec<Act>) {
        match self.home {
            Some(h) => {
                out.push(Act::Put(h));
                out.push(Act::Collision(h.pos));
                // `h` is the player's own coords (its origin); SET_ENTITY_COORDS sets a ped down a metre above the
                // place asked for, and the frozen copy does not fall (owner 12-12 PengVIn run 26110: the copy stood
                // 1 m in the air after the card photos), so it is asked a metre lower, as preview_copy does.
                out.push(Act::MoveCopy(Place { pos: [h.pos[0], h.pos[1], h.pos[2] - 1.0], ..h }));
                self.ph = Ph::Back(ExactHold::new(now, 500, 3_000), 0);
            }
            None => self.end(now, out),
        }
    }

    fn end(&mut self, now: u64, out: &mut Vec<Act>) {
        out.push(Act::Hold(false));
        if std::mem::take(&mut self.faded) {
            out.push(Act::FadeIn);
        }
        out.push(Act::Log("photo_session_end", format!("why={} after_ms={}", self.why, now.saturating_sub(self.started))));
        self.ph = Ph::Idle;
        self.at = None;
        // only the owner's input backs off (the session does not start again until the capture stops wanting it).
        // A session that ended because the capture paused for a moment (12-14 overnight run: one no_preview_copy tick)
        // must start again while the capture waits for it, or the capture waits on "photo_session" for ever.
        self.backoff = self.why == "owner_input";
    }

    pub fn step(&mut self, i: &In) -> Vec<Act> {
        let mut out = Vec::new();
        let now = i.now;
        if i.owner_input {
            self.owner_at = now;
        }
        // the owner let go: the capture still wants the session, so it starts again (12-17 unattended run: one
        // pointer move left the capture waiting on "photo_session" until the game was restarted)
        if !i.want || now.saturating_sub(self.owner_at) >= OWNER_QUIET_MS {
            self.backoff = false;
        }
        // a refusal is only forgotten when the capture stops wanting the session: forgetting it while the owner is
        // idle would drop the REFUSE_RETRY_MS throttle and log "photo_session_refused" on every tick
        if !i.want {
            self.refused = None;
        }
        // any owner input, or the capture no longer wanting the session: back home
        let away = matches!(self.ph, Ph::FadeOut { .. } | Ph::Find(_) | Ph::Exact(_) | Ph::Stream { .. } | Ph::Copy { .. } | Ph::Freeze { .. } | Ph::Settle { .. } | Ph::Ready);
        if away && (i.owner_input || !i.want) {
            let why = if i.owner_input { "owner_input" } else if self.ph == Ph::Ready { "finished_or_paused" } else { "not_wanted" };
            self.go_back(now, why, &mut out);
            return out;
        }
        match self.ph {
            Ph::Idle => {
                let Some(start) = i.start.filter(|_| self.needs_start(now, i.want)) else { return out };
                match start {
                    Err(why) => {
                        if self.refused != Some(why) {
                            out.push(Act::Log("photo_session_refused", format!("why={why}")));
                        }
                        self.refused = Some(why);
                        self.refused_at = now;
                    }
                    Ok(home) => {
                        self.refused = None;
                        let home = same_home(self.last_home, home);
                        self.last_home = Some(home);
                        self.home = Some(home);
                        self.started = now;
                        self.sessions += 1;
                        out.push(Act::Log(
                            "photo_session_start",
                            format!(
                                "home=({:.2},{:.2},{:.2}) heading={:.3} vehicle=none spot=({:.2},{:.2},{}) heading_deg={:.1} source={}",
                                home.pos[0],
                                home.pos[1],
                                home.pos[2],
                                home.heading,
                                self.spot.x,
                                self.spot.y,
                                self.spot.z.map_or("find".into(), |z| format!("{z:.2}")),
                                self.spot.heading_deg,
                                self.source
                            ),
                        ));
                        out.push(Act::Hold(true));
                        if self.cfg.fade {
                            out.push(Act::FadeOut);
                            self.faded = true;
                            self.ph = Ph::FadeOut { since: now };
                        } else {
                            self.go_spot(now, &mut out);
                        }
                    }
                }
            }
            Ph::FadeOut { since } => {
                if i.faded_out || now.saturating_sub(since) >= FADE_WAIT_MS {
                    self.go_spot(now, &mut out);
                }
            }
            Ph::Find(mut g) => match g.step(now, i.probe, i.loaded) {
                GStep::Hold(z) => {
                    let p = self.spot_place(z);
                    out.push(Act::Put(p));
                    out.push(Act::Collision(p.pos));
                    self.ph = Ph::Find(g);
                }
                GStep::Done { ground, said, ms } => {
                    let z = ground + PED_LIFT;
                    out.push(Act::Log(
                        "photo_session_ground",
                        format!("x={:.2} y={:.2} ground_z={ground:.2} stand_z={z:.2} in_ms={ms} collision={}", self.spot.x, self.spot.y, if said { "reported_loaded" } else { "found_by_probe" }),
                    ));
                    self.spot.z = Some(z);
                    if self.source == "config_find_ground" {
                        self.source = "file_ground_find";
                        out.push(Act::SaveSpot(self.spot));
                    }
                    self.landed(now, z, &mut out);
                }
                GStep::Failed { ms } => {
                    out.push(Act::Log("photo_session_no_ground", format!("x={:.2} y={:.2} after_ms={ms}", self.spot.x, self.spot.y)));
                    self.go_back(now, "no_ground", &mut out);
                }
            },
            Ph::Exact(mut h) => {
                let z = self.spot.z.unwrap_or(0.0);
                let p = self.spot_place(z);
                match h.step(now, i.probe.is_some(), i.loaded) {
                    None => {
                        out.push(Act::Put(p));
                        out.push(Act::Collision(p.pos));
                        self.ph = Ph::Exact(h);
                    }
                    Some(ok) => {
                        out.push(Act::Log("photo_session_ground", format!("exact z={z:.2} collision={}", if ok { "loaded" } else { "not_confirmed" })));
                        self.landed(now, z, &mut out);
                    }
                }
            }
            Ph::Stream { since } => {
                if let Some(p) = self.at {
                    out.push(Act::Collision(p.pos));
                }
                if now.saturating_sub(since) >= self.cfg.stream_ms {
                    out.push(Act::Log("photo_session_streamed", format!("waited_ms={} collision={}", now.saturating_sub(since), if i.loaded { "loaded" } else { "not_reported" })));
                    if let Some(p) = self.at {
                        out.push(Act::MoveCopy(p));
                    }
                    self.ph = Ph::Copy { since: now };
                }
            }
            Ph::Copy { since } => {
                if i.copy_moved {
                    self.world = true;
                    out.push(Act::World(true));
                    self.ph = Ph::Freeze { since: now };
                } else if now.saturating_sub(since) >= COPY_WAIT_MS {
                    out.push(Act::Log("photo_session_copy_not_moved", format!("after_ms={COPY_WAIT_MS}")));
                    self.go_back(now, "copy_not_moved", &mut out);
                }
            }
            Ph::Freeze { since } => {
                let waited = now.saturating_sub(since);
                if i.freeze_on || waited >= FREEZE_WAIT_MS {
                    if !i.freeze_on {
                        out.push(Act::Log("photo_session_freeze_not_on", "world_freeze did not hold the world (off in the config or faulted); weather set anyway".into()));
                    }
                    self.weather = true;
                    out.push(Act::WeatherClear);
                    if std::mem::take(&mut self.faded) {
                        out.push(Act::FadeIn);
                    }
                    self.ph = Ph::Settle { since: now };
                }
            }
            Ph::Settle { since } => {
                if now.saturating_sub(since) >= SETTLE_MS {
                    out.push(Act::Ready(true));
                    out.push(Act::Log("photo_session_ready", format!("after_ms={}", now.saturating_sub(self.started))));
                    self.ph = Ph::Ready;
                }
            }
            Ph::Ready => {}
            Ph::BackFade { since } => {
                if i.faded_out || now.saturating_sub(since) >= FADE_WAIT_MS {
                    self.put_home(now, &mut out);
                }
            }
            Ph::Back(mut h, rescues) => {
                let home = self.home.expect("Back has a home");
                match h.step(now, i.probe.is_some(), i.loaded) {
                    None => {
                        out.push(Act::Put(home));
                        out.push(Act::Collision(home.pos));
                        self.ph = Ph::Back(h, rescues);
                    }
                    Some(ok) => {
                        out.push(Act::Put(home));
                        out.push(Act::Hold(false));
                        if std::mem::take(&mut self.faded) {
                            out.push(Act::FadeIn);
                        }
                        out.push(Act::Log("photo_session_back", format!("pos=({:.2},{:.2},{:.2}) heading={:.3} collision={}", home.pos[0], home.pos[1], home.pos[2], home.heading, if ok { "loaded" } else { "not_confirmed" })));
                        self.ph = Ph::Watch { until: now + WATCH_MS, rescues };
                    }
                }
            }
            Ph::Watch { until, rescues } => {
                let home = self.home.expect("Watch has a home");
                let sank = i.player_z.is_some_and(|z| z < home.pos[2] - SINK_M);
                if sank && rescues < 2 {
                    out.push(Act::Log("photo_session_sank", format!("z={:.2} home_z={:.2}: put back", i.player_z.unwrap_or(0.0), home.pos[2])));
                    out.push(Act::Hold(true));
                    out.push(Act::Put(home));
                    out.push(Act::Collision(home.pos));
                    self.ph = Ph::Back(ExactHold::new(now, 500, 3_000), rescues + 1);
                } else if now >= until || sank {
                    self.end(now, &mut out);
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_and_keys() {
        let (c, w) = Config::parse("");
        assert_eq!((c.clone(), w.len()), (Config::default(), 0));
        assert!(!c.session);
        assert_eq!((c.spot.x, c.spot.y, c.spot.z, c.spot.heading_deg), (DEFAULT_X, DEFAULT_Y, DEFAULT_Z, 0.0));
        let (c, w) = Config::parse("card_capture_session = on\nphoto_spot = 10.5, -20, 30\nphoto_heading = -90 # west\nphoto_fade = on\nphoto_weather = AM_Sunny\nphoto_stream_ms = 5000\n");
        assert_eq!(w.len(), 0, "{w:?}");
        assert_eq!((c.session, c.spot, c.fade, c.weather.as_str(), c.stream_ms), (true, Spot { x: 10.5, y: -20.0, z: Some(30.0), heading_deg: 270.0 }, true, "am_sunny", 5000));
        // z 0 = find the ground (Kerosene locations.txt)
        assert_eq!(Config::parse("photo_spot = 1,2,0").0.spot.z, None);
        assert_eq!(Config::parse("photo_spot = 1,2").0.spot.z, None);
        let (c, w) = Config::parse("card_capture_session = maybe\nphoto_spot = 1\nphoto_heading = n\nphoto_fade = 2\nphoto_weather = a b\nphoto_stream_ms = 99\n");
        assert_eq!((c, w.len()), (Config::default(), 6));
        assert!(parse_xyz("1,2,3,4").is_none());
        assert!(parse_xyz("99999,2").is_none());
        assert!(parse_xyz("1,2,nan").is_none());
    }

    #[test]
    fn spot_file_round_trip_and_precedence() {
        let cfg = Config::default().spot;
        let f = SpotFile { source: Source::GroundFind, spot: Spot { x: DEFAULT_X, y: DEFAULT_Y, z: Some(12.25), heading_deg: 90.0 } };
        let back = SpotFile::parse(&f.format()).unwrap();
        assert_eq!(back, f);
        // a ground find at the configured spot: its height, the config's heading
        assert_eq!(effective(cfg, Some(back)), (Spot { z: Some(12.25), ..cfg }, "file_ground_find"));
        // the config moved: the found height is for another place
        let moved = Spot { x: 100.0, ..cfg };
        assert_eq!(effective(moved, Some(back)), (moved, "config_find_ground"));
        // the owner's spot always wins
        let set = SpotFile { source: Source::Set, spot: Spot { x: 5.0, y: 6.0, z: Some(7.0), heading_deg: 45.0 } };
        let set = SpotFile::parse(&set.format()).unwrap();
        assert_eq!(effective(moved, Some(set)), (set.spot, "file_set"));
        assert_eq!(effective(Spot { z: Some(3.0), ..cfg }, None).1, "config_exact");
        assert_eq!(SpotFile::parse("source = set\nx = 1\ny = 2\n"), None);
        assert_eq!(SpotFile::parse("source = who\nx = 1\ny = 2\nz = 3\n"), None);
    }

    fn fine() -> Checks {
        Checks {
            in_vehicle: Some(false),
            on_foot: Some(true),
            wanted: Some(0),
            cutscene: Some(false),
            faded_out: Some(false),
            switching: Some(false),
            control_on: Some(true),
            dead: Some(false),
            ragdoll: Some(false),
            falling: Some(false),
            in_air: Some(false),
            in_water: Some(false),
            model_busy: false,
        }
    }

    #[test]
    fn refusals() {
        assert_eq!(refusal(&fine()), None);
        assert_eq!(refusal(&Checks { in_vehicle: Some(true), on_foot: Some(false), ..fine() }), Some("in_vehicle"));
        assert_eq!(refusal(&Checks { on_foot: Some(false), ..fine() }), Some("not_on_foot"));
        assert_eq!(refusal(&Checks { wanted: Some(2), ..fine() }), Some("wanted"));
        assert_eq!(refusal(&Checks { cutscene: Some(true), ..fine() }), Some("cutscene"));
        assert_eq!(refusal(&Checks { control_on: Some(false), ..fine() }), None, "control off with the menu open is not a refusal");
        assert_eq!(refusal(&Checks { in_water: Some(true), ..fine() }), Some("in_water"));
        assert_eq!(refusal(&Checks { wanted: None, ..fine() }), Some("wanted_unread"));
        assert_eq!(refusal(&Checks { in_vehicle: None, ..fine() }), Some("vehicle_unread"));
        assert_eq!(refusal(&Checks { model_busy: true, ..fine() }), Some("model_change_busy"));
        assert!(refusal(&Checks::default()).is_some());
    }

    #[test]
    fn ground_find_walks_the_steps_then_settles() {
        let mut g = GroundFind::new(0);
        assert_eq!(g.step(10, None, false), GStep::Hold(40.0));
        // the first step's time runs out: the next height
        assert_eq!(g.step(1_400, None, false), GStep::Hold(140.0));
        assert_eq!(g.step(1_500, None, false), GStep::Hold(140.0));
        // the probe answers: held just above it
        assert_eq!(g.step(1_600, Some(5.0), false), GStep::Hold(6.0));
        // more detail streams in: followed
        assert_eq!(g.step(1_700, Some(7.0), false), GStep::Hold(8.0));
        // the same for 200 ms and the game says loaded
        assert_eq!(g.step(1_800, Some(7.1), true), GStep::Hold(8.0));
        assert_eq!(g.step(1_900, Some(7.1), true), GStep::Done { ground: 7.0, said: true, ms: 1_900 });
    }

    #[test]
    fn ground_find_settles_without_the_game_and_gives_up_in_budget() {
        let mut g = GroundFind::new(0);
        assert_eq!(g.step(0, Some(3.0), false), GStep::Hold(4.0));
        assert_eq!(g.step(300, Some(3.0), false), GStep::Hold(4.0));
        assert_eq!(g.step(600, Some(3.0), false), GStep::Done { ground: 3.0, said: false, ms: 600 });
        let mut g = GroundFind::new(0);
        let mut t = 0;
        let r = loop {
            t += 50;
            match g.step(t, None, false) {
                GStep::Hold(_) => {}
                other => break other,
            }
        };
        assert_eq!(r, GStep::Failed { ms: 10_000 });
    }

    #[test]
    fn exact_hold() {
        let mut h = ExactHold::new(0, 250, 3_000);
        assert_eq!(h.step(100, false, true), None, "not before min");
        assert_eq!(h.step(250, false, true), Some(true));
        let mut h = ExactHold::new(0, 250, 3_000);
        assert_eq!(h.step(300, true, false), None);
        assert_eq!(h.step(900, true, false), Some(true), "probe answered 0.6 s");
        let mut h = ExactHold::new(0, 250, 3_000);
        assert_eq!(h.step(2_999, false, false), None);
        assert_eq!(h.step(3_000, false, false), Some(false));
    }

    const HOME: Place = Place { pos: [100.0, 200.0, 30.0], heading: 1.5 };

    fn session(z: Option<f32>, fade: bool) -> Session {
        let cfg = Config { session: true, fade, ..Config::default() };
        let spot = Spot { z, ..cfg.spot };
        let src = if z.is_some() { "config_exact" } else { "config_find_ground" };
        Session::new(cfg, spot, src)
    }

    fn base(now: u64) -> In {
        In { now, want: true, ..In::default() }
    }

    fn has(a: &[Act], f: impl Fn(&Act) -> bool) -> bool {
        a.iter().any(f)
    }

    /// Runs ticks of 50 ms until `done` says so; returns all actions.
    fn run(s: &mut Session, t: &mut u64, mut i: impl FnMut(u64, &Session) -> In, done: impl Fn(&Session, &[Act]) -> bool) -> Vec<Act> {
        let mut all = Vec::new();
        for _ in 0..2_000 {
            *t += 50;
            let a = s.step(&i(*t, s));
            let stop = done(s, &a);
            all.extend(a);
            if stop {
                return all;
            }
        }
        panic!("did not finish: {:?}", s.ph);
    }

    #[test]
    fn full_session_finds_ground_saves_it_and_comes_back() {
        let mut s = session(None, false);
        let mut t = 0;
        assert!(s.needs_start(0, true));
        let a = s.step(&In { start: Some(Ok(HOME)), ..base(0) });
        assert!(has(&a, |x| matches!(x, Act::Hold(true))));
        assert!(has(&a, |x| matches!(x, Act::Put(p) if p.pos == [DEFAULT_X, DEFAULT_Y, 40.0])));
        assert!(s.wants_probe() && s.probe_xy() == Some((DEFAULT_X, DEFAULT_Y)));
        // the ground answers at 2.0 and the game says loaded; copy moves; freeze holds
        let all = run(&mut s, &mut t, |now, _| In { probe: Some(2.0), loaded: true, copy_moved: true, freeze_on: true, ..base(now) }, |s, _| s.ready());
        assert!(has(&all, |x| matches!(x, Act::SaveSpot(sp) if sp.z == Some(3.0))), "first ground find persisted");
        assert!(has(&all, |x| matches!(x, Act::MoveCopy(p) if p.pos == [DEFAULT_X, DEFAULT_Y, 3.0])));
        assert!(has(&all, |x| matches!(x, Act::World(true))));
        assert!(has(&all, |x| matches!(x, Act::WeatherClear)));
        assert!(has(&all, |x| matches!(x, Act::Ready(true))));
        assert_eq!(s.source, "file_ground_find");
        // captures run; then nothing left: the driver stops wanting the session
        let a = s.step(&In { want: false, ..base(t + 50) });
        assert!(matches!(a[0], Act::Ready(false)));
        let order: Vec<usize> = [|x: &Act| matches!(x, Act::WeatherBack), |x: &Act| matches!(x, Act::World(false)), |x: &Act| matches!(x, Act::Put(p) if *p == HOME)]
            .iter()
            .map(|f| a.iter().position(f).expect("present"))
            .collect();
        assert!(order[0] < order[1] && order[1] < order[2], "given back in reverse, then home: {a:?}");
        assert!(has(&a, |x| matches!(x, Act::MoveCopy(p) if p.pos == [HOME.pos[0], HOME.pos[1], HOME.pos[2] - 1.0] && p.heading == HOME.heading)));
        t += 50;
        let all = run(&mut s, &mut t, |now, _| In { want: false, loaded: true, player_z: Some(30.0), ..base(now) }, |s, _| !s.active());
        assert!(has(&all, |x| matches!(x, Act::Hold(false))));
        assert!(has(&all, |x| matches!(x, Act::Log("photo_session_end", d) if d.contains("finished_or_paused"))));
        // a finished session starts again as soon as the capture wants it; the found height is used then (exact)
        assert!(s.needs_start(t, true));
        let a = s.step(&In { start: Some(Ok(HOME)), ..base(t + 50) });
        assert!(has(&a, |x| matches!(x, Act::Put(p) if p.pos == [DEFAULT_X, DEFAULT_Y, 3.0])));
        assert!(!has(&a, |x| matches!(x, Act::SaveSpot(_))));
    }

    #[test]
    fn owner_input_anywhere_goes_back_at_once() {
        for ticks in [1usize, 5, 80, 200] {
            let mut s = session(Some(3.0), true);
            s.step(&In { start: Some(Ok(HOME)), ..base(0) });
            let mut t = 0;
            for _ in 0..ticks {
                t += 50;
                s.step(&In { loaded: true, faded_out: true, copy_moved: true, freeze_on: true, ..base(t) });
            }
            t += 50;
            let a = s.step(&In { owner_input: true, ..base(t) });
            assert!(matches!(a[0], Act::Ready(false)), "{ticks}: {a:?}");
            let all = run(&mut s, &mut t, |now, _| In { faded_out: true, loaded: true, player_z: Some(30.0), ..base(now) }, |s, _| !s.active());
            let all: Vec<Act> = a.into_iter().chain(all).collect();
            assert!(has(&all, |x| matches!(x, Act::Put(p) if *p == HOME)), "{ticks}");
            assert!(has(&all, |x| matches!(x, Act::FadeIn)), "{ticks}: the screen always comes back");
            assert!(has(&all, |x| matches!(x, Act::Log("photo_session_end", d) if d.contains("owner_input"))));
        }
    }

    /// 12-14 overnight run (batch 2 stall): one tick without the capture wanting the session (a no_preview_copy blip)
    /// sent it home; the capture wanted it again at once and kept wanting it, but the session never started again.
    #[test]
    fn a_session_ended_by_a_pause_blip_starts_again_while_the_capture_waits() {
        let mut s = session(Some(3.0), true);
        s.step(&In { start: Some(Ok(HOME)), ..base(0) });
        let mut t = 0;
        for _ in 0..200 {
            t += 50;
            s.step(&In { loaded: true, faded_out: true, copy_moved: true, freeze_on: true, ..base(t) });
        }
        t += 50;
        let a = s.step(&In { want: false, ..base(t) });
        assert!(matches!(a[0], Act::Ready(false)), "{a:?}");
        let all = run(&mut s, &mut t, |now, _| In { faded_out: true, loaded: true, player_z: Some(30.0), ..base(now) }, |s, _| !s.active());
        assert!(has(&all, |x| matches!(x, Act::Log("photo_session_end", d) if d.contains("finished_or_paused"))));
        assert!(s.needs_start(t + 50, true), "the capture still waits: the session must start again");
    }

    #[test]
    fn after_owner_input_the_session_waits_until_the_capture_lets_go() {
        let mut s = session(Some(3.0), true);
        s.step(&In { start: Some(Ok(HOME)), ..base(0) });
        let mut t = 50;
        s.step(&In { loaded: true, faded_out: true, copy_moved: true, freeze_on: true, ..base(t) });
        t += 50;
        s.step(&In { owner_input: true, ..base(t) });
        run(&mut s, &mut t, |now, _| In { faded_out: true, loaded: true, player_z: Some(30.0), ..base(now) }, |s, _| !s.active());
        s.step(&In { owner_input: true, ..base(t) });
        assert!(!s.needs_start(t + 50, true), "the owner took over: no new session while the owner is busy");
        s.step(&In { want: false, ..base(t + 100) });
        assert!(s.needs_start(t + 150, true), "the capture let go");
        s.step(&In { owner_input: true, ..base(t + 200) });
        s.backoff = true;
        s.step(&In { ..base(t + 200 + OWNER_QUIET_MS - 1) });
        assert!(!s.needs_start(t + 200 + OWNER_QUIET_MS - 1, true), "owner still close");
        s.step(&In { ..base(t + 200 + OWNER_QUIET_MS) });
        assert!(s.needs_start(t + 200 + OWNER_QUIET_MS, true), "owner quiet: the session starts again while the capture still wants it");
    }

    #[test]
    fn refused_is_logged_once_and_retried() {
        let mut s = session(None, false);
        let a = s.step(&In { start: Some(Err("in_vehicle")), ..base(0) });
        assert!(has(&a, |x| matches!(x, Act::Log("photo_session_refused", d) if d == "why=in_vehicle")));
        assert!(!s.needs_start(1_000, true));
        assert!(s.needs_start(2_000, true));
        assert!(s.step(&In { start: Some(Err("in_vehicle")), ..base(2_000) }).is_empty(), "same reason not logged again");
        assert!(!s.active());
    }

    #[test]
    fn no_ground_and_copy_not_moving_go_back() {
        let mut s = session(None, false);
        s.step(&In { start: Some(Ok(HOME)), ..base(0) });
        let mut t = 0;
        let all = run(&mut s, &mut t, |now, _| In { loaded: true, player_z: Some(30.0), ..base(now) }, |s, _| !s.active());
        assert!(has(&all, |x| matches!(x, Act::Log("photo_session_no_ground", _))));
        assert!(has(&all, |x| matches!(x, Act::Put(p) if *p == HOME)));
        assert!(!has(&all, |x| matches!(x, Act::World(_) | Act::WeatherBack)), "nothing was held, nothing given back");
        let mut s = session(Some(3.0), false);
        s.step(&In { start: Some(Ok(HOME)), ..base(0) });
        let mut t = 0;
        let all = run(&mut s, &mut t, |now, _| In { loaded: true, player_z: Some(30.0), ..base(now) }, |s, _| !s.active());
        assert!(has(&all, |x| matches!(x, Act::Log("photo_session_copy_not_moved", _))));
        assert!(has(&all, |x| matches!(x, Act::Log("photo_session_end", d) if d.contains("copy_not_moved"))));
    }

    #[test]
    fn fault_goes_back_and_disables() {
        let mut s = session(Some(3.0), false);
        s.step(&In { start: Some(Ok(HOME)), ..base(0) });
        let mut t = 0;
        run(&mut s, &mut t, |now, _| In { loaded: true, copy_moved: true, freeze_on: true, ..base(now) }, |s, _| s.ready());
        let a = s.fault(t, "SET_CURR_WEATHER_STATE: fault");
        assert!(has(&a, |x| matches!(x, Act::WeatherBack)) && has(&a, |x| matches!(x, Act::Put(p) if *p == HOME)));
        run(&mut s, &mut t, |now, _| In { loaded: true, player_z: Some(30.0), ..base(now) }, |s, _| !s.active());
        s.step(&In { want: false, ..base(t) });
        assert!(!s.needs_start(t + 10_000, true), "off for the run");
        let mut s = session(Some(3.0), false);
        s.step(&In { start: Some(Ok(HOME)), ..base(0) });
        let a = s.abandon(10);
        assert!(has(&a, |x| matches!(x, Act::Hold(false))) && !s.active());
    }

    #[test]
    fn sinking_after_the_way_back_is_put_back_twice_at_most() {
        let mut s = session(Some(3.0), false);
        s.step(&In { start: Some(Ok(HOME)), ..base(0) });
        let mut t = 50;
        s.step(&In { owner_input: true, ..base(t) });
        let all = run(&mut s, &mut t, |now, _| In { loaded: true, player_z: Some(10.0), ..base(now) }, |s, _| !s.active());
        let n = all.iter().filter(|x| matches!(x, Act::Log("photo_session_sank", _))).count();
        assert_eq!(n, 2);
    }

    #[test]
    fn a_session_started_near_the_last_home_goes_back_to_that_home() {
        let p = |x: f32, y: f32| Place { pos: [x, y, 2.5], heading: 4.04 };
        let first = p(-2581.45, -4606.12);
        assert_eq!(super::same_home(None, first).pos, first.pos);
        assert_eq!(super::same_home(Some(first), p(-2581.28, -4606.25)).pos, first.pos, "0.2 m drift: same home");
        assert_eq!(super::same_home(Some(first), p(-2575.0, -4600.0)).pos, [-2575.0, -4600.0, 2.5], "walked away: new home");
    }
}
