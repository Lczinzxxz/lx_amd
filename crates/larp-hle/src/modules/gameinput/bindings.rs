//! Controller bindings (F10 > Controls > CONTROLLER BINDINGS, the
//! `[controller]` section of `settings.ini`): a pad button, the extra ones
//! some pads have too (back paddles, Guide / PS, Share / mute), runs one of
//! Larp's actions, a macro of title pad inputs, or another title button,
//! in place of what it does now. An unbound button acts as before.
//!
//! The settings file's lines:
//!
//! ```ini
//! [controller]
//! bind_paddle_r1 = menu          ; the F10 menu
//! bind_paddle_l1 = stats_panel   ; the F3 panel
//! bind_paddle_r2 = macro_1
//! bind_paddle_l2 = pad:a         ; acts as A
//! bind_misc      = none          ; does nothing
//! bind_create_x  = trainer:heal  ; Create held, then Square
//! macro_1 = lb 400, lb+rs_right 300, wait 100, a
//! ```
//!
//! A binding's value ([`Action`]): `default` (the button acts as before),
//! `none`, `menu`, `stats_panel`, `first_person`, `macro_1` to `macro_4`,
//! `pad:<button>` for one of the title's buttons ([`REMAPS`]), or
//! `trainer:<option>` for one of the Trainer tab's options (a switch flips,
//! an action runs; `crate::trainer::ACTIONS`).
//!
//! `bind_create_<button>` binds a combination on the PlayStation pads (and,
//! through SDL3, on any pad's View): Create
//! held, then that button pressed ([`CHORDS`]). The button is kept from the
//! title until it is let go, and its own binding (`bind_<button>`) does not
//! act meanwhile. Create + Options (the F10 menu), Create + touchpad (first /
//! third person) and Create + View (the touchpad's click) are Larp's own
//! and cannot be bound.
//!
//! A macro is steps split by `,`, played on the pad whose button started it
//! ([`parse_macro`]): `<buttons> [<ms> | hold]`, buttons joined by `+`
//! (the title's buttons, `lt` and `rt` pulled fully, and the sticks pushed
//! fully: `ls_up`, `rs_left`...), or `wait <ms>`. A step with no time is a
//! tap: down 80 ms, then up 40 ms. A step with a time is held that long and
//! the next step follows at once (`lb 400, lb+a 100` keeps LB down). `hold`
//! keeps the step down until the bound button is let go.
//!
//! A bound button is kept from the title while it is held (a trigger's pull
//! too), so the press that runs an action does not also act in the game.
//! While the F10 menu is open only `menu` bindings act (the menu reads the
//! other buttons as before), and while F10 waits for a button to find its row
//! none does.
//!
//! Nothing is bound unless asked for: with no binding the pads are as before,
//! and the F10 section is only there with `LARP_PAD_BINDINGS=1` or a
//! `[controller]` line in `settings.ini` ([`section_wanted`]).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex, RwLock};
use std::time::{Duration, Instant};

use super::hotkeys::{
    self, CREATE, EXTRA, GUIDE, LT, MISC, PADDLE_L1, PADDLE_L2, PADDLE_R1, PADDLE_R2, RT, TOUCHPAD,
};
use super::{
    A, B, DOWN, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, PADS, PadState, RIGHT, RIGHT_SHOULDER, RIGHT_STICK, UP, VIEW,
    X, Y,
};
use crate::settings as menu;

/// The section of `settings.ini` the bindings are kept in.
pub const SECTION: &str = "controller";
/// How many macros there are (`macro_1` to `macro_4`).
pub const MACROS: usize = 4;
/// A tap: how long the buttons are down, then up.
const TAP_DOWN: u32 = 80;
const TAP_UP: u32 = 40;
/// Bounds on a macro: steps (taps count twice), one step's time, and all of them.
const MAX_STEPS: usize = 64;
const MAX_STEP_MS: u32 = 10_000;
const MAX_TOTAL_MS: u32 = 30_000;

/// A button that can be bound: its key in `settings.ini` (`bind_<key>`), and
/// its bit as the pads give it ([`hotkeys::held`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PadButton {
    pub key: &'static str,
    pub bit: u32,
}

const fn button(key: &'static str, bit: u32) -> PadButton {
    PadButton { key, bit }
}

/// Every button that can be bound, in F10's order: the console pad's, then
/// the PlayStation pads' Create and touchpad, then the extra ones.
pub const BUTTONS: [PadButton; 24] = [
    button("a", A),
    button("b", B),
    button("x", X),
    button("y", Y),
    button("lb", LEFT_SHOULDER),
    button("rb", RIGHT_SHOULDER),
    button("lt", LT),
    button("rt", RT),
    button("ls", LEFT_STICK),
    button("rs", RIGHT_STICK),
    button("view", VIEW),
    button("menu", MENU),
    button("up", UP),
    button("down", DOWN),
    button("left", LEFT),
    button("right", RIGHT),
    button("create", CREATE),
    button("touchpad", TOUCHPAD),
    button("guide", GUIDE),
    button("misc", MISC),
    button("paddle_r1", PADDLE_R1),
    button("paddle_l1", PADDLE_L1),
    button("paddle_r2", PADDLE_R2),
    button("paddle_l2", PADDLE_L2),
];

/// The title's buttons a binding can stand for (`pad:<key>`) and a macro can
/// press: [`BUTTONS`]' first sixteen.
pub const REMAPS: &[PadButton] = BUTTONS.split_at(16).0;

/// A button's index in [`BUTTONS`] by its key or another name players use.
pub fn button_index(name: &str) -> Option<usize> {
    let key = match name.trim().to_ascii_lowercase().as_str() {
        "a" | "cross" => "a",
        "b" | "circle" => "b",
        "x" | "square" => "x",
        "y" | "triangle" => "y",
        "lb" | "l1" => "lb",
        "rb" | "r1" => "rb",
        "lt" | "l2" => "lt",
        "rt" | "r2" => "rt",
        "ls" | "l3" => "ls",
        "rs" | "r3" => "rs",
        "view" | "select" | "back" => "view",
        "menu" | "start" | "options" => "menu",
        "up" => "up",
        "down" => "down",
        "left" => "left",
        "right" => "right",
        "create" | "share" => "create",
        "touchpad" | "touch" => "touchpad",
        "guide" | "ps" | "home" | "xbox" => "guide",
        "misc" | "mute" | "mic" | "capture" => "misc",
        // Xbox Elite: P1 upper right, P2 lower right, P3 upper left, P4 lower left.
        "paddle_r1" | "p1" => "paddle_r1",
        "paddle_l1" | "p3" => "paddle_l1",
        "paddle_r2" | "p2" => "paddle_r2",
        "paddle_l2" | "p4" => "paddle_l2",
        _ => return None,
    };
    BUTTONS.iter().position(|b| b.key == key)
}

/// What a bound button does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Action {
    /// Unbound: what it did before.
    #[default]
    Title,
    /// Nothing: kept from the title.
    Off,
    /// Opens or closes the F10 menu (as F10).
    Menu,
    /// Shows or hides the F3 panel (as F3).
    StatsPanel,
    /// First / third person (as F7).
    FirstPerson,
    /// Plays a macro (0 to [`MACROS`] - 1) on its press.
    Macro(usize),
    /// Acts as one of the title's buttons ([`REMAPS`], by its bit).
    Pad(u32),
    /// Runs one of the Trainer tab's options (`crate::trainer::ACTIONS`' index) on its press.
    Trainer(usize),
}

impl Action {
    /// As `settings.ini` keeps it.
    pub fn text(self) -> String {
        match self {
            Action::Title => "default".to_owned(),
            Action::Off => "none".to_owned(),
            Action::Menu => "menu".to_owned(),
            Action::StatsPanel => "stats_panel".to_owned(),
            Action::FirstPerson => "first_person".to_owned(),
            Action::Macro(m) => format!("macro_{}", m + 1),
            Action::Pad(bit) => {
                format!("pad:{}", REMAPS.iter().find(|b| b.bit == bit).map_or("?", |b| b.key))
            }
            Action::Trainer(i) => format!("trainer:{}", crate::trainer::ACTIONS.get(i).map_or("?", |d| d.key)),
        }
    }

    /// One written in `settings.ini` (any case, `-` or `_`).
    pub fn parse(text: &str) -> Option<Action> {
        let t = text.trim().to_ascii_lowercase().replace('-', "_");
        Some(match t.as_str() {
            "" | "default" | "title" => Action::Title,
            "none" | "off" | "disabled" => Action::Off,
            "menu" | "f10" | "f1" | "settings" => Action::Menu,
            "stats_panel" | "stats" | "panel" | "f3" => Action::StatsPanel,
            "first_person" | "firstperson" | "f7" => Action::FirstPerson,
            _ => {
                if let Some(n) = t.strip_prefix("macro_").or_else(|| t.strip_prefix("macro")) {
                    let n: usize = n.parse().ok()?;
                    return (1..=MACROS).contains(&n).then_some(Action::Macro(n - 1));
                }
                if let Some(key) = t.strip_prefix("trainer:") {
                    return crate::trainer::action_index(key).map(Action::Trainer);
                }
                let name = t.strip_prefix("pad:").or_else(|| t.strip_prefix("pad_"))?;
                let i = button_index(name)?;
                return (i < REMAPS.len()).then_some(Action::Pad(BUTTONS[i].bit));
            }
        })
    }
}

/// Every action F10 offers for a button, in its order.
pub static ACTIONS: LazyLock<Vec<Action>> = LazyLock::new(|| {
    let mut all = vec![Action::Title, Action::Off, Action::Menu, Action::StatsPanel, Action::FirstPerson];
    all.extend((0..MACROS).map(Action::Macro));
    all.extend(REMAPS.iter().map(|b| Action::Pad(b.bit)));
    // The trainer's options only where the trainer was asked for.
    if crate::trainer::wanted() {
        all.extend((0..crate::trainer::ACTIONS.len()).map(Action::Trainer));
    }
    all
});

/// The buttons Create + that button is Larp's own: F10 (Create + Options),
/// first / third person (Create + touchpad, whose click is also View).
const RESERVED: [u32; 4] = [CREATE, MENU, TOUCHPAD, VIEW];

/// The buttons a Create combination can be bound on (`bind_create_<key>`),
/// as [`BUTTONS`]' indexes, in F10's order: every one but [`RESERVED`].
pub static CHORDS: LazyLock<Vec<usize>> =
    LazyLock::new(|| (0..BUTTONS.len()).filter(|&i| !RESERVED.contains(&BUTTONS[i].bit)).collect());

/// How many rows F10 has: [`BUTTONS`]' bindings, then the Create combinations ([`CHORDS`]).
pub fn rows() -> usize {
    BUTTONS.len() + CHORDS.len()
}

/// Row `i`'s button ([`BUTTONS`]' index), and whether it is a Create combination.
pub fn row_button(i: usize) -> (usize, bool) {
    match i.checked_sub(BUTTONS.len()) {
        None => (i, false),
        Some(c) => (CHORDS.get(c).copied().unwrap_or(0), true),
    }
}

/// What a step of a macro (or a binding to a title button) presses.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Press {
    buttons: u32,
    left_trigger: bool,
    right_trigger: bool,
    /// The sticks pushed fully: x and y, -1, 0 or 1 (up positive).
    left: (i8, i8),
    right: (i8, i8),
}

impl Press {
    /// One of the title's buttons ([`REMAPS`]), the triggers as a full pull.
    fn of(bit: u32) -> Press {
        match bit {
            LT => Press { left_trigger: true, ..Press::default() },
            RT => Press { right_trigger: true, ..Press::default() },
            bit => Press { buttons: bit, ..Press::default() },
        }
    }

    fn join(self, other: Press) -> Press {
        let either = |a: (i8, i8), b: (i8, i8)| (if b.0 != 0 { b.0 } else { a.0 }, if b.1 != 0 { b.1 } else { a.1 });
        Press {
            buttons: self.buttons | other.buttons,
            left_trigger: self.left_trigger || other.left_trigger,
            right_trigger: self.right_trigger || other.right_trigger,
            left: either(self.left, other.left),
            right: either(self.right, other.right),
        }
    }

    /// One name of a macro's step.
    fn named(name: &str) -> Option<Press> {
        let stick = |dir: &str| match dir {
            "up" => Some((0, 1)),
            "down" => Some((0, -1)),
            "left" => Some((-1, 0)),
            "right" => Some((1, 0)),
            _ => None,
        };
        if let Some(dir) = name.strip_prefix("ls_") {
            return Some(Press { left: stick(dir)?, ..Press::default() });
        }
        if let Some(dir) = name.strip_prefix("rs_") {
            return Some(Press { right: stick(dir)?, ..Press::default() });
        }
        let i = button_index(name)?;
        (i < REMAPS.len()).then(|| Press::of(BUTTONS[i].bit))
    }

    /// Put on a pad's reading: buttons added, triggers and sticks set.
    fn onto(&self, pad: &mut PadState) {
        pad.buttons |= self.buttons;
        if self.left_trigger {
            pad.left_trigger = 1.0;
        }
        if self.right_trigger {
            pad.right_trigger = 1.0;
        }
        for (v, at) in [(self.left.0, &mut pad.left_x), (self.left.1, &mut pad.left_y), (self.right.0, &mut pad.right_x), (self.right.1, &mut pad.right_y)] {
            if v != 0 {
                *at = f32::from(v);
            }
        }
    }
}

/// How long a step lasts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Length {
    Ms(u32),
    /// Until the button that started the macro is let go.
    Hold,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Step {
    press: Press,
    length: Length,
}

/// A macro: its steps in order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Macro {
    steps: Vec<Step>,
}

impl Macro {
    /// How long it plays, `hold` steps not counted.
    fn total_ms(&self) -> u32 {
        self.steps.iter().map(|s| if let Length::Ms(ms) = s.length { ms } else { 0 }).sum()
    }
}

/// A step's time: `250`, `250ms`, `1.5s`.
fn parse_ms(text: &str) -> Option<u32> {
    let ms = if let Some(n) = text.strip_suffix("ms") {
        n.trim().parse::<f64>().ok()?
    } else if let Some(n) = text.strip_suffix('s') {
        n.trim().parse::<f64>().ok()? * 1000.0
    } else {
        text.parse::<f64>().ok()?
    };
    (ms.is_finite() && ms >= 1.0 && ms <= f64::from(MAX_STEP_MS)).then(|| ms.round() as u32)
}

/// A macro as `settings.ini` writes it (module comment), or why not.
pub fn parse_macro(text: &str) -> Result<Macro, String> {
    let mut steps = Vec::new();
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let lower = part.to_ascii_lowercase();
        let mut words = lower.split_whitespace();
        let what = words.next().unwrap_or_default();
        let length = match (words.next(), words.next()) {
            (None, _) => None,
            (Some("hold"), None) => Some(Length::Hold),
            (Some(t), None) => Some(Length::Ms(parse_ms(t).ok_or_else(|| {
                format!("`{part}`: `{t}` is no time (1 to {MAX_STEP_MS} ms, or hold)")
            })?)),
            (Some(_), Some(_)) => return Err(format!("`{part}`: one time at most")),
        };
        if what == "wait" {
            match length {
                Some(Length::Ms(ms)) => steps.push(Step { press: Press::default(), length: Length::Ms(ms) }),
                _ => return Err(format!("`{part}`: wait needs a time in ms")),
            }
            continue;
        }
        let mut press = Press::default();
        for name in what.split('+') {
            press = press.join(Press::named(name).ok_or_else(|| format!("`{part}`: `{name}` is no title button"))?);
        }
        match length {
            Some(length) => steps.push(Step { press, length }),
            None => {
                steps.push(Step { press, length: Length::Ms(TAP_DOWN) });
                steps.push(Step { press: Press::default(), length: Length::Ms(TAP_UP) });
            }
        }
    }
    let m = Macro { steps };
    if m.steps.is_empty() {
        return Err("no steps".to_owned());
    }
    if m.steps.len() > MAX_STEPS {
        return Err(format!("{} steps, {MAX_STEPS} at most (a tap is two)", m.steps.len()));
    }
    if m.total_ms() > MAX_TOTAL_MS {
        return Err(format!("{} ms long, {MAX_TOTAL_MS} at most", m.total_ms()));
    }
    Ok(m)
}

/// The bindings and macros in force.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    binds: [Action; BUTTONS.len()],
    /// Create held, then the button ([`BUTTONS`]' index; [`RESERVED`] ones stay unbound).
    chords: [Action; BUTTONS.len()],
    macros: [Option<Macro>; MACROS],
    /// The macros as written (shown in F10), parsed or not.
    macro_text: [String; MACROS],
}

impl Config {
    fn any(&self) -> bool {
        self.binds.iter().chain(&self.chords).any(|&a| a != Action::Title)
    }
}

/// Whether a `settings.ini` key is one of the bindings' (`bind_*`, `macro_*`).
pub fn is_key(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    k.starts_with("bind_") || k.starts_with("macro_")
}

/// The `settings.ini` key of row `i` ([`rows`]): `bind_<button>`, or `bind_create_<button>`.
pub fn key_of(i: usize) -> String {
    match row_button(i) {
        (b, false) => format!("bind_{}", BUTTONS[b].key),
        (b, true) => format!("bind_create_{}", BUTTONS[b].key),
    }
}

/// The config in `entries` (`settings.ini`'s `key = value`, the last of a
/// key counts), and a warning for each entry left out.
pub fn parse_config<'a>(entries: impl IntoIterator<Item = (&'a str, &'a str)>) -> (Config, Vec<String>) {
    let mut config = Config::default();
    let mut warnings = Vec::new();
    for (key, value) in entries {
        let k = key.trim().to_ascii_lowercase();
        if let Some(name) = k.strip_prefix("bind_create_").or_else(|| k.strip_prefix("bind_create+")) {
            match (button_index(name), Action::parse(value)) {
                (Some(i), _) if RESERVED.contains(&BUTTONS[i].bit) => {
                    warnings.push(format!("{key}: Create + {name} is Larp's own"))
                }
                (Some(i), Some(action)) => config.chords[i] = action,
                (None, _) => warnings.push(format!("{key}: `{name}` is no button")),
                (_, None) => warnings.push(format!("{key}: `{value}` is no action")),
            }
        } else if let Some(name) = k.strip_prefix("bind_") {
            match (button_index(name), Action::parse(value)) {
                (Some(i), Some(action)) => config.binds[i] = action,
                (None, _) => warnings.push(format!("{key}: `{name}` is no button")),
                (_, None) => warnings.push(format!("{key}: `{value}` is no action")),
            }
        } else if let Some(n) = k.strip_prefix("macro_") {
            match n.parse::<usize>().ok().filter(|n| (1..=MACROS).contains(n)) {
                Some(n) => {
                    config.macro_text[n - 1] = value.trim().to_owned();
                    config.macros[n - 1] = if value.trim().is_empty() {
                        None
                    } else {
                        match parse_macro(value) {
                            Ok(m) => Some(m),
                            Err(why) => {
                                warnings.push(format!("{key}: {why}"));
                                None
                            }
                        }
                    };
                }
                None => warnings.push(format!("{key}: macros are macro_1 to macro_{MACROS}")),
            }
        }
    }
    (config, warnings)
}

/// A macro playing on a pad.
#[derive(Clone, Copy, Debug)]
struct Playing {
    which: usize,
    /// The bound button that started it (a `hold` step waits on it).
    source: u32,
    step: usize,
    /// When the step began.
    since: Instant,
}

impl Playing {
    /// What the macro presses at `now`, `None` once it is over. A step ends
    /// where its time ends, not at the poll that saw it, so the polls' 8 ms
    /// do not add up over the steps.
    fn at(&mut self, m: &Macro, held: u32, now: Instant) -> Option<Press> {
        loop {
            let step = m.steps.get(self.step)?;
            let ended = match step.length {
                Length::Ms(ms) => {
                    let end = self.since + Duration::from_millis(u64::from(ms));
                    (now >= end).then_some(end)
                }
                Length::Hold => (held & self.source == 0).then_some(now),
            };
            let Some(end) = ended else { return Some(step.press) };
            self.since = end;
            self.step += 1;
        }
    }
}

/// What one poll's bindings fired besides what they did to the pads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Fired {
    /// The settings menu's actions (`crate::settings`'s bits).
    pub(super) menu: u32,
    /// The F3 panel to show or hide.
    pub(super) stats: bool,
    /// The Trainer tab's options to run (`crate::trainer::ACTIONS`' bits).
    pub(super) trainer: u64,
}

#[derive(Default)]
struct Router {
    /// Per pad: the buttons held at the last poll.
    before: [u32; PADS],
    playing: [Option<Playing>; PADS],
    /// Per pad: the buttons of Create combinations pressed and still held.
    latched: [u32; PADS],
}

/// What a bound button does at one poll: `pressed` the poll it went down.
#[allow(clippy::too_many_arguments)]
fn act(
    action: Action,
    bit: u32,
    pressed: bool,
    config: &Config,
    playing: &mut Option<Playing>,
    now: Instant,
    fired: &mut Fired,
    add: &mut Press,
) {
    match action {
        Action::Title | Action::Off => {}
        Action::Menu if pressed => fired.menu |= menu::TOGGLE,
        Action::FirstPerson if pressed => fired.menu |= menu::FIRST_PERSON,
        Action::StatsPanel if pressed => fired.stats = true,
        Action::Macro(which) if pressed && playing.is_none() => {
            if config.macros[which].is_some() {
                *playing = Some(Playing { which, source: bit, step: 0, since: now });
            }
        }
        Action::Pad(b) => *add = add.join(Press::of(b)),
        Action::Trainer(i) if pressed && i < 64 => fired.trainer |= 1 << i,
        _ => {}
    }
}

impl Router {
    /// One poll: `pads` with the bound buttons taken out and what they stand
    /// for put in, and the actions fired.
    fn step(&mut self, config: &Config, pads: &mut [Option<PadState>; PADS], menu_open: bool, now: Instant) -> Fired {
        let mut fired = Fired::default();
        for (slot, pad) in pads.iter_mut().enumerate() {
            let Some(pad) = pad else {
                self.before[slot] = 0;
                self.playing[slot] = None;
                self.latched[slot] = 0;
                continue;
            };
            let held = hotkeys::held(pad);
            let newly = held & !self.before[slot];
            self.before[slot] = held;
            if menu_open {
                // The menu reads the pads: only its own key acts, and no macro plays on.
                self.playing[slot] = None;
                self.latched[slot] = 0;
                for (b, _) in BUTTONS.iter().zip(&config.binds).filter(|(_, a)| **a == Action::Menu) {
                    if held & b.bit != 0 {
                        take(pad, b.bit);
                    }
                    if newly & b.bit != 0 {
                        fired.menu |= menu::TOGGLE;
                    }
                }
                continue;
            }
            let mut add = Press::default();
            // Create combinations: a button pressed while Create is held is the
            // combination's until it is let go (Create may go first).
            let create = held & CREATE != 0;
            let mut chorded = 0;
            for (b, &action) in BUTTONS.iter().zip(&config.chords) {
                if action == Action::Title || held & b.bit == 0 {
                    continue;
                }
                let pressed = create && newly & b.bit != 0;
                if !pressed && self.latched[slot] & b.bit == 0 {
                    continue;
                }
                chorded |= b.bit;
                take(pad, b.bit);
                act(action, b.bit, pressed, config, &mut self.playing[slot], now, &mut fired, &mut add);
            }
            self.latched[slot] = chorded;
            // Create also gives the title's View here: not while a combination is held.
            if chorded != 0 {
                pad.buttons &= !VIEW;
            }
            for (b, &action) in BUTTONS.iter().zip(&config.binds) {
                if action == Action::Title || held & b.bit == 0 || chorded & b.bit != 0 {
                    continue;
                }
                take(pad, b.bit);
                act(action, b.bit, newly & b.bit != 0, config, &mut self.playing[slot], now, &mut fired, &mut add);
            }
            if let Some(p) = &mut self.playing[slot] {
                match config.macros[p.which].as_ref().and_then(|m| p.at(m, held, now)) {
                    Some(press) => add = add.join(press),
                    None => self.playing[slot] = None,
                }
            }
            add.onto(pad);
        }
        fired
    }
}

/// Takes a held bound button from what the title sees: the touchpad with the
/// View (or split-click Menu) its click gives, a trigger's pull.
fn take(pad: &mut PadState, bit: u32) {
    match bit {
        LT => pad.left_trigger = 0.0,
        RT => pad.right_trigger = 0.0,
        TOUCHPAD => pad.buttons &= !(TOUCHPAD | VIEW | MENU),
        // Create also gives the title's View here (`super::hotkeys`).
        CREATE => pad.buttons &= !(CREATE | VIEW),
        bit => pad.buttons &= !bit,
    }
}

static CONFIG: LazyLock<RwLock<Config>> = LazyLock::new(RwLock::default);
static ROUTER: LazyLock<Mutex<Router>> = LazyLock::new(Mutex::default);
/// Whether any button is bound (the poll's fast way past).
static ANY: AtomicBool = AtomicBool::new(false);
/// F10 waits for a button to find its row: no binding acts.
static FINDING: AtomicBool = AtomicBool::new(false);
/// Whether F10 lists the bindings: asked for, or `settings.ini` has some.
static SECTION_WANTED: AtomicBool = AtomicBool::new(false);
/// Every pad's buttons as held at the last poll, before the bindings.
static RAW: AtomicU32 = AtomicU32::new(0);

fn config() -> std::sync::RwLockReadGuard<'static, Config> {
    CONFIG.read().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn set_config(c: Config) {
    ANY.store(c.any(), Ordering::Relaxed);
    *CONFIG.write().unwrap_or_else(std::sync::PoisonError::into_inner) = c;
}

/// Whether F10 > Controls has the CONTROLLER BINDINGS section.
pub fn section_wanted() -> bool {
    SECTION_WANTED.load(Ordering::Relaxed)
}

/// The bindings of `settings.ini` (its `bind_*` and `macro_*` entries), at
/// the start; each one left out is said in the log.
pub fn load<'a>(entries: impl IntoIterator<Item = (&'a str, &'a str)>) {
    let entries: Vec<(&str, &str)> = entries.into_iter().collect();
    let asked = std::env::var("LARP_PAD_BINDINGS").is_ok_and(|v| v.trim() == "1");
    SECTION_WANTED.store(asked || !entries.is_empty(), Ordering::Relaxed);
    let (mut c, mut warnings) = parse_config(entries);
    // A trainer option with no trainer would only take its button from the title.
    if !crate::trainer::wanted() {
        for action in c.binds.iter_mut().chain(c.chords.iter_mut()) {
            if matches!(action, Action::Trainer(_)) {
                warnings.push(format!("{} needs LARP_F10_TRAINER=1", action.text()));
                *action = Action::Title;
            }
        }
    }
    for w in &warnings {
        tracing::warn!("settings: [{SECTION}] {w}, left out");
    }
    let bound: Vec<String> = BUTTONS
        .iter()
        .zip(&c.binds)
        .filter(|(_, a)| **a != Action::Title)
        .map(|(b, a)| format!("{}={}", b.key, a.text()))
        .chain(
            BUTTONS
                .iter()
                .zip(&c.chords)
                .filter(|(_, a)| **a != Action::Title)
                .map(|(b, a)| format!("create+{}={}", b.key, a.text())),
        )
        .collect();
    if !bound.is_empty() {
        println!("controller     bindings: {}", bound.join(", "));
    }
    set_config(c);
}

/// What row `i` ([`rows`]: a button, then a Create combination) is bound to.
pub fn binding(i: usize) -> Action {
    if i >= rows() {
        return Action::Title;
    }
    let c = config();
    match row_button(i) {
        (b, false) => c.binds[b],
        (b, true) => c.chords[b],
    }
}

/// Binds row `i` ([`rows`]) from now on (the caller keeps it in the file).
pub fn set_binding(i: usize, action: Action) {
    if i >= rows() {
        return;
    }
    let mut c = config().clone();
    match row_button(i) {
        (b, false) => c.binds[b] = action,
        (b, true) => c.chords[b] = action,
    }
    set_config(c);
}

/// Macro `m` as written, and whether it plays (it parsed).
pub fn macro_text(m: usize) -> Option<(String, bool)> {
    let c = config();
    let text = c.macro_text.get(m)?;
    (!text.is_empty()).then(|| (text.clone(), c.macros[m].is_some()))
}

/// Every pad's buttons held at the last poll, before the bindings took any
/// ([`BUTTONS`]' bits): what F10 finds a row by.
pub fn raw_held() -> u32 {
    RAW.load(Ordering::Relaxed)
}

/// F10 waits for a button (`true`) or no longer.
pub fn finding(on: bool) {
    FINDING.store(on, Ordering::Relaxed);
}

/// One poll of the host's pads: the settings menu's actions fired. The
/// bound buttons are taken out of `pads` and what they stand for put in.
pub(super) fn apply(pads: &mut [Option<PadState>; PADS], menu_open: bool) -> u32 {
    RAW.store(pads.iter().flatten().fold(0, |all, p| all | hotkeys::held(p)), Ordering::Relaxed);
    if !ANY.load(Ordering::Relaxed) || FINDING.load(Ordering::Relaxed) {
        // With no binding the extra buttons are nothing, as before they were read.
        for pad in pads.iter_mut().flatten() {
            pad.buttons &= !EXTRA;
        }
        return 0;
    }
    let fired = super::lock(&ROUTER).step(&config(), pads, menu_open, Instant::now());
    if fired.stats {
        larp_gpu::overlay::perf::toggle_small();
    }
    for i in (0..64).filter(|i| fired.trainer >> i & 1 == 1) {
        crate::trainer::fire(i);
    }
    fired.menu
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(lines: &[(&str, &str)]) -> Config {
        let (c, warnings) = parse_config(lines.iter().copied());
        assert!(warnings.is_empty(), "{warnings:?}");
        c
    }

    fn one(state: PadState) -> [Option<PadState>; PADS] {
        let mut pads = [None; PADS];
        pads[0] = Some(state);
        pads
    }

    fn buttons(bits: u32) -> [Option<PadState>; PADS] {
        one(PadState { buttons: bits, ..Default::default() })
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn actions_parse_and_print_back_alike() {
        for &a in ACTIONS.iter() {
            assert_eq!(Action::parse(&a.text()), Some(a), "{a:?}");
        }
        assert_eq!(Action::parse(" Stats-Panel "), Some(Action::StatsPanel));
        assert_eq!(Action::parse("F1"), Some(Action::Menu));
        assert_eq!(Action::parse("macro2"), Some(Action::Macro(1)));
        assert_eq!(Action::parse("pad:cross"), Some(Action::Pad(A)));
        assert_eq!(Action::parse("pad:l2"), Some(Action::Pad(LT)));
        assert_eq!(Action::parse("macro_5"), None);
        assert_eq!(Action::parse("pad:paddle_r1"), None, "an extra button is no title button");
        assert_eq!(Action::parse("jump"), None);
        assert_eq!(Action::parse("trainer:Heal"), crate::trainer::action_index("heal").map(Action::Trainer));
        assert_eq!(Action::parse("trainer:nope"), None);
        let trainer = if crate::trainer::wanted() { crate::trainer::ACTIONS.len() } else { 0 };
        assert_eq!(ACTIONS.len(), 5 + MACROS + REMAPS.len() + trainer);
    }

    #[test]
    fn button_names_and_aliases() {
        assert_eq!(button_index("Cross"), button_index("a"));
        assert_eq!(BUTTONS[button_index("p1").unwrap()].bit, PADDLE_R1);
        assert_eq!(BUTTONS[button_index("p4").unwrap()].bit, PADDLE_L2);
        assert_eq!(BUTTONS[button_index("mute").unwrap()].bit, MISC);
        assert_eq!(BUTTONS[button_index("ps").unwrap()].bit, GUIDE);
        assert_eq!(BUTTONS[button_index("share").unwrap()].bit, CREATE);
        assert_eq!(button_index("paddle_r3"), None);
        // Every key is its own name, every bit is one button's.
        for (i, b) in BUTTONS.iter().enumerate() {
            assert_eq!(button_index(b.key), Some(i));
            assert_eq!(b.bit.count_ones(), 1);
            assert!(BUTTONS[..i].iter().all(|o| o.bit != b.bit));
        }
    }

    #[test]
    fn a_config_parses_and_leaves_out_bad_lines() {
        let (c, warnings) = parse_config([
            ("bind_paddle_r1", "menu"),
            ("BIND_P3", "stats_panel"),
            ("bind_lt", "pad:rb"),
            ("bind_nope", "menu"),
            ("bind_a", "jump"),
            ("macro_1", "lb 400, lb+a 100"),
            ("macro_2", "a 99999"),
            ("macro_9", "a"),
            ("bind_paddle_r1", "first_person"),
        ]);
        assert_eq!(warnings.len(), 4, "{warnings:?}");
        assert_eq!(c.binds[button_index("paddle_r1").unwrap()], Action::FirstPerson, "the last line counts");
        assert_eq!(c.binds[button_index("paddle_l1").unwrap()], Action::StatsPanel);
        assert_eq!(c.binds[button_index("lt").unwrap()], Action::Pad(RIGHT_SHOULDER));
        assert_eq!(c.binds[button_index("a").unwrap()], Action::Title);
        assert!(c.macros[0].is_some());
        assert!(c.macros[1].is_none());
        assert_eq!(c.macro_text[1], "a 99999", "kept as written for F1");
        assert!(is_key("bind_a") && is_key("Macro_1") && !is_key("resolution"));
    }

    #[test]
    fn macro_steps_taps_holds_and_waits() {
        let m = parse_macro("a, lb 400, lb+rs_right 300ms, wait 1.5s, lt+ls_up hold").unwrap();
        let a = Press::of(A);
        let lb = Press::of(LEFT_SHOULDER);
        assert_eq!(
            m.steps,
            vec![
                Step { press: a, length: Length::Ms(TAP_DOWN) },
                Step { press: Press::default(), length: Length::Ms(TAP_UP) },
                Step { press: lb, length: Length::Ms(400) },
                Step { press: Press { buttons: LEFT_SHOULDER, right: (1, 0), ..Press::default() }, length: Length::Ms(300) },
                Step { press: Press::default(), length: Length::Ms(1500) },
                Step { press: Press { left_trigger: true, left: (0, 1), ..Press::default() }, length: Length::Hold },
            ]
        );
        assert!(parse_macro("").is_err());
        assert!(parse_macro("wait").is_err(), "a wait needs a time");
        assert!(parse_macro("a 0").is_err());
        assert!(parse_macro("a 20000").is_err());
        assert!(parse_macro("a 10 20").is_err());
        assert!(parse_macro("paddle_r1").is_err(), "a macro presses the title's buttons");
        assert!(parse_macro("ls_sideways").is_err());
        assert!(parse_macro(&["a"; 33].join(",")).is_err(), "too many steps");
        assert!(parse_macro(&["a 9000"; 4].join(",")).is_err(), "too long");
    }

    #[test]
    fn an_unbound_button_reaches_the_title_unchanged() {
        let c = config(&[("bind_paddle_r1", "menu")]);
        let mut r = Router::default();
        let t0 = Instant::now();
        let state = PadState { buttons: A | VIEW, left_trigger: 0.7, left_x: 0.3, ..Default::default() };
        let mut p = one(state);
        assert_eq!(r.step(&c, &mut p, false, t0), Fired::default());
        assert_eq!(p[0], Some(state));
    }

    #[test]
    fn a_larp_action_fires_once_per_press_and_never_reaches_the_title() {
        let c = config(&[("bind_paddle_r1", "menu"), ("bind_view", "stats_panel"), ("bind_rt", "first_person")]);
        let mut r = Router::default();
        let t0 = Instant::now();
        let mut p = buttons(PADDLE_R1 | A);
        assert_eq!(r.step(&c, &mut p, false, t0).menu, menu::TOGGLE);
        assert_eq!(p[0].unwrap().buttons, A);
        let mut p = buttons(PADDLE_R1 | A);
        assert_eq!(r.step(&c, &mut p, false, t0 + ms(8)), Fired::default(), "held: no second fire");
        assert_eq!(p[0].unwrap().buttons, A);
        let mut p = buttons(VIEW);
        assert_eq!(r.step(&c, &mut p, false, t0 + ms(16)), Fired { menu: 0, stats: true, trainer: 0 });
        assert_eq!(p[0].unwrap().buttons, 0, "View kept from the title");
        let mut p = one(PadState { right_trigger: 0.9, ..Default::default() });
        assert_eq!(r.step(&c, &mut p, false, t0 + ms(24)).menu, menu::FIRST_PERSON);
        assert_eq!(p[0].unwrap().right_trigger, 0.0, "the trigger's pull kept from the title");
        let mut p = one(PadState { right_trigger: 0.3, ..Default::default() });
        r.step(&c, &mut p, false, t0 + ms(32));
        assert_eq!(p[0].unwrap().right_trigger, 0.3, "under half way it is no press, and stays the title's");
    }

    #[test]
    fn a_bound_touchpad_hides_the_select_its_click_gives() {
        let c = config(&[("bind_touchpad", "none")]);
        let mut r = Router::default();
        let mut p = buttons(TOUCHPAD | VIEW | B);
        r.step(&c, &mut p, false, Instant::now());
        assert_eq!(p[0].unwrap().buttons, B);
    }

    #[test]
    fn a_remap_holds_the_title_button_while_held() {
        let c = config(&[("bind_paddle_l2", "pad:a"), ("bind_a", "pad:b"), ("bind_paddle_r2", "pad:lt")]);
        let mut r = Router::default();
        let t0 = Instant::now();
        let mut p = buttons(PADDLE_L2);
        r.step(&c, &mut p, false, t0);
        assert_eq!(p[0].unwrap().buttons, A);
        // A itself now acts as B; the paddle's A is still A.
        let mut p = buttons(PADDLE_L2 | A);
        r.step(&c, &mut p, false, t0 + ms(8));
        assert_eq!(p[0].unwrap().buttons, A | B);
        let mut p = buttons(PADDLE_R2);
        r.step(&c, &mut p, false, t0 + ms(16));
        assert_eq!(p[0].unwrap().left_trigger, 1.0);
        let mut p = buttons(0);
        r.step(&c, &mut p, false, t0 + ms(24));
        assert_eq!(p[0].unwrap(), PadState::default());
    }

    #[test]
    fn a_macro_plays_its_steps_on_time() {
        let c = config(&[("bind_paddle_r1", "macro_1"), ("macro_1", "lb 400, lb+a 100, wait 50, y")]);
        let mut r = Router::default();
        let t0 = Instant::now();
        let at = |r: &mut Router, t: u64, held: u32| {
            let mut p = buttons(held);
            r.step(&c, &mut p, false, t0 + ms(t));
            p[0].unwrap().buttons
        };
        assert_eq!(at(&mut r, 0, PADDLE_R1), LEFT_SHOULDER);
        assert_eq!(at(&mut r, 8, 0), LEFT_SHOULDER, "plays on after the button is let go");
        assert_eq!(at(&mut r, 399, 0), LEFT_SHOULDER);
        assert_eq!(at(&mut r, 400, 0), LEFT_SHOULDER | A);
        assert_eq!(at(&mut r, 499, 0), LEFT_SHOULDER | A);
        assert_eq!(at(&mut r, 500, 0), 0);
        assert_eq!(at(&mut r, 549, 0), 0);
        assert_eq!(at(&mut r, 550, 0), Y);
        assert_eq!(at(&mut r, 629, 0), Y);
        assert_eq!(at(&mut r, 630, 0), 0, "the tap's 80 ms");
        assert_eq!(at(&mut r, 669, 0), 0);
        assert_eq!(at(&mut r, 670, 0), 0, "over");
        assert!(r.playing[0].is_none());
        // A late poll skips the steps whose time passed, the next one on time.
        assert_eq!(at(&mut r, 1000, PADDLE_R1), LEFT_SHOULDER);
        assert_eq!(at(&mut r, 1000 + 520, 0), 0, "500 to 550 is the wait");
        assert_eq!(at(&mut r, 1000 + 550, 0), Y);
    }

    #[test]
    fn a_press_while_a_macro_plays_does_not_start_it_again() {
        let c = config(&[("bind_paddle_r1", "macro_1"), ("macro_1", "a 100, b 100")]);
        let mut r = Router::default();
        let t0 = Instant::now();
        r.step(&c, &mut buttons(PADDLE_R1), false, t0);
        r.step(&c, &mut buttons(0), false, t0 + ms(50));
        let mut p = buttons(PADDLE_R1);
        r.step(&c, &mut p, false, t0 + ms(150));
        assert_eq!(p[0].unwrap().buttons, B);
    }

    #[test]
    fn a_hold_step_lasts_until_the_button_is_let_go() {
        let c = config(&[("bind_paddle_l1", "macro_2"), ("macro_2", "lb hold, a")]);
        let mut r = Router::default();
        let t0 = Instant::now();
        let at = |r: &mut Router, t: u64, held: u32| {
            let mut p = buttons(held);
            r.step(&c, &mut p, false, t0 + ms(t));
            p[0].unwrap().buttons
        };
        assert_eq!(at(&mut r, 0, PADDLE_L1), LEFT_SHOULDER);
        assert_eq!(at(&mut r, 5000, PADDLE_L1), LEFT_SHOULDER);
        assert_eq!(at(&mut r, 5008, 0), A, "let go: the next step");
        assert_eq!(at(&mut r, 5008 + 80, 0), 0);
    }

    #[test]
    fn a_macro_with_sticks_and_triggers_sets_them_fully() {
        let c = config(&[("bind_misc", "macro_3"), ("macro_3", "lt+rs_left+ls_down 100")]);
        let mut r = Router::default();
        let mut p = one(PadState { buttons: MISC, right_y: 0.4, ..Default::default() });
        r.step(&c, &mut p, false, Instant::now());
        let got = p[0].unwrap();
        assert_eq!((got.left_trigger, got.right_x, got.left_y, got.right_y), (1.0, -1.0, -1.0, 0.4));
        assert_eq!(got.buttons, 0);
    }

    #[test]
    fn an_unparsed_macro_does_nothing_but_its_button_stays_bound() {
        let (c, warnings) = parse_config([("bind_paddle_r1", "macro_4"), ("macro_4", "nonsense")]);
        assert_eq!(warnings.len(), 1);
        let mut r = Router::default();
        let mut p = buttons(PADDLE_R1 | X);
        assert_eq!(r.step(&c, &mut p, false, Instant::now()), Fired::default());
        assert_eq!(p[0].unwrap().buttons, X);
    }

    #[test]
    fn with_the_menu_open_only_the_menu_binding_acts() {
        let c = config(&[("bind_paddle_r1", "menu"), ("bind_a", "pad:b"), ("bind_paddle_l1", "macro_1"), ("macro_1", "y 500")]);
        let mut r = Router::default();
        let t0 = Instant::now();
        let mut p = buttons(A | PADDLE_L1);
        assert_eq!(r.step(&c, &mut p, true, t0), Fired::default());
        assert_eq!(p[0].unwrap().buttons, A | PADDLE_L1, "the menu reads A as A");
        assert!(r.playing[0].is_none());
        let mut p = buttons(PADDLE_R1);
        assert_eq!(r.step(&c, &mut p, true, t0 + ms(8)).menu, menu::TOGGLE);
        assert_eq!(p[0].unwrap().buttons, 0);
    }

    #[test]
    fn pads_are_routed_apart() {
        let c = config(&[("bind_paddle_r1", "macro_1"), ("macro_1", "a 100")]);
        let mut r = Router::default();
        let t0 = Instant::now();
        let mut p = [None; PADS];
        p[0] = Some(PadState::default());
        p[1] = Some(PadState { buttons: PADDLE_R1, ..Default::default() });
        r.step(&c, &mut p, false, t0);
        assert_eq!(p[0].unwrap().buttons, 0, "the macro plays on the pad that started it");
        assert_eq!(p[1].unwrap().buttons, A);
    }

    #[test]
    fn create_combinations_parse_and_refuse_larps_own() {
        let (c, warnings) = parse_config([
            ("bind_create_x", "trainer:heal"),
            ("bind_create_triangle", "trainer:waypoint"),
            ("bind_create_menu", "trainer:heal"),
            ("bind_create_touchpad", "menu"),
            ("bind_create_view", "menu"),
            ("bind_create_create", "menu"),
            ("bind_create_nope", "menu"),
            ("bind_create_a", "trainer:nope"),
        ]);
        assert_eq!(warnings.len(), 6, "{warnings:?}");
        let heal = crate::trainer::action_index("heal").unwrap();
        assert_eq!(c.chords[button_index("x").unwrap()], Action::Trainer(heal));
        assert_eq!(c.binds[button_index("x").unwrap()], Action::Title, "the button alone stays as it was");
        assert_eq!(c.chords[button_index("y").unwrap()], Action::Trainer(crate::trainer::action_index("waypoint").unwrap()));
        for name in ["menu", "touchpad", "view", "create"] {
            assert_eq!(c.chords[button_index(name).unwrap()], Action::Title, "{name}");
        }
        // Rows: every button, then every combination but Larp's own.
        assert_eq!(CHORDS.len(), BUTTONS.len() - RESERVED.len());
        assert_eq!(rows(), BUTTONS.len() + CHORDS.len());
        let x = BUTTONS.len() + CHORDS.iter().position(|&b| BUTTONS[b].key == "x").unwrap();
        assert_eq!(key_of(x), "bind_create_x");
        assert_eq!(key_of(button_index("x").unwrap()), "bind_x");
        assert_eq!(row_button(x), (button_index("x").unwrap(), true));
        assert!((0..rows()).all(|i| is_key(&key_of(i))));
    }

    #[test]
    fn a_create_combination_runs_its_trainer_option_and_keeps_the_button_from_the_title() {
        let c = config(&[("bind_create_x", "trainer:heal"), ("bind_x", "stats_panel")]);
        let heal = crate::trainer::action_index("heal").unwrap();
        let mut r = Router::default();
        let t0 = Instant::now();
        // Create first, then Square: the combination fires once.
        let mut p = buttons(CREATE);
        assert_eq!(r.step(&c, &mut p, false, t0), Fired::default());
        let mut p = buttons(CREATE | X);
        let f = r.step(&c, &mut p, false, t0 + ms(8));
        assert_eq!(f.trainer, 1 << heal);
        assert!(!f.stats, "the button's own binding does not act with Create");
        assert_eq!(p[0].unwrap().buttons & X, 0, "Square is kept from the title");
        // Held on: no second run, still kept, even once Create is let go.
        let mut p = buttons(CREATE | X);
        assert_eq!(r.step(&c, &mut p, false, t0 + ms(16)).trainer, 0);
        let mut p = buttons(X);
        let f = r.step(&c, &mut p, false, t0 + ms(24));
        assert_eq!(f, Fired::default());
        assert_eq!(p[0].unwrap().buttons & X, 0);
        // Let go, then Square alone: its own binding.
        let mut p = buttons(0);
        r.step(&c, &mut p, false, t0 + ms(32));
        let mut p = buttons(X);
        let f = r.step(&c, &mut p, false, t0 + ms(40));
        assert!(f.stats);
        assert_eq!(f.trainer, 0);
    }

    #[test]
    fn a_button_held_before_create_is_no_combination() {
        let c = config(&[("bind_create_a", "trainer:heal")]);
        let mut r = Router::default();
        let t0 = Instant::now();
        let mut p = buttons(A);
        r.step(&c, &mut p, false, t0);
        let mut p = buttons(A | CREATE);
        assert_eq!(r.step(&c, &mut p, false, t0 + ms(8)).trainer, 0);
        assert_eq!(p[0].unwrap().buttons & A, A, "A held from before still reaches the title");
    }

    #[test]
    fn create_combinations_do_not_act_while_the_menu_is_open() {
        let c = config(&[("bind_create_a", "trainer:heal")]);
        let mut r = Router::default();
        let t0 = Instant::now();
        let mut p = buttons(CREATE);
        r.step(&c, &mut p, true, t0);
        let mut p = buttons(CREATE | A);
        assert_eq!(r.step(&c, &mut p, true, t0 + ms(8)), Fired::default());
        assert_eq!(p[0].unwrap().buttons & A, A, "the menu reads A");
    }

    #[test]
    fn a_trainer_binding_on_a_plain_button_fires_on_its_press() {
        let c = config(&[("bind_paddle_r1", "trainer:flip")]);
        let flip = crate::trainer::action_index("flip").unwrap();
        let mut r = Router::default();
        let t0 = Instant::now();
        let mut p = buttons(PADDLE_R1);
        assert_eq!(r.step(&c, &mut p, false, t0).trainer, 1 << flip);
        let mut p = buttons(PADDLE_R1);
        assert_eq!(r.step(&c, &mut p, false, t0 + ms(8)).trainer, 0);
    }
}
