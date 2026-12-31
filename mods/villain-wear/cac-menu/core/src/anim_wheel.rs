//! The animation wheel (owner 12-11: "adding an animations wheel like the weapons/items wheels"): the pure part. A
//! radial overlay opened by holding a chord while the studio menu is closed; its slices are the favourites (up to 8 a
//! page) and then the Dances group, a centre slice stops. What is picked plays on the PLAYER (the only place an
//! animation may run on the player; the Animations tab plays on the preview copy or an NPC target).
//!
//! Here: the config (`anim_wheel`, `anim_wheel_key`, `anim_wheel_pad`), the chords, the pages, the selection geometry,
//! the open / hold / latch / commit machine, the refusal rules (never in a vehicle, cutscene, ragdoll, falling, water
//! or combat) and the move watch (moving stops it). The DLL (dll/src/anim_wheel.rs) reads the input and the game and
//! draws through cac_ui. Nothing here touches the game; std only, host-tested.

use std::sync::atomic::{AtomicU8, Ordering::{AcqRel, Acquire}};

use crate::anims::{self, Entry, FavKey};

// ---- config (villain-wear-render.txt)

/// XInput button masks (the same bits as `cac_input_pure` and XINPUT_GAMEPAD_*).
pub mod pad {
    pub const UP: u16 = 0x0001;
    pub const DOWN: u16 = 0x0002;
    pub const LEFT: u16 = 0x0004;
    pub const RIGHT: u16 = 0x0008;
    pub const START: u16 = 0x0010;
    pub const BACK: u16 = 0x0020;
    pub const L3: u16 = 0x0040;
    pub const R3: u16 = 0x0080;
    pub const LB: u16 = 0x0100;
    pub const RB: u16 = 0x0200;
    pub const A: u16 = 0x1000;
    pub const B: u16 = 0x2000;
    pub const X: u16 = 0x4000;
    pub const Y: u16 = 0x8000;
    pub const DPAD: u16 = UP | DOWN | LEFT | RIGHT;
}

/// Default keyboard key: 6 (0x36). Not used by RICO, not one of the larp
/// host's stand-in pad keys, not a key of ours, Menyoo, Kerosene, Vicky, ViceHook or larp.
pub const DEFAULT_KEY: u16 = 0x36;
/// Default pad chord: hold LB, press D-pad Up (our menu's chord was LB + D-pad Down until 12-12, now RB + D-pad Left). LB held first opens the game's
/// own weapon wheel, which closes as soon as the wheel takes input; the D-pad press is the only tap that reaches the
/// game before that, and with the game's weapon wheel up it is expected to do nothing (UNVERIFIED in game).
pub const DEFAULT_PAD: u16 = pad::LB | pad::UP;
pub const DEFAULT_PAD_CHORD: PadChord = PadChord { first: pad::LB, mask: DEFAULT_PAD };

/// A parsed pad chord: `first` is the first button listed (must be held before the rest),
/// `mask` is the full bitmask of all buttons in the chord (including `first`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PadChord {
    pub first: u16,
    pub mask: u16,
}

impl PadChord {
    pub const fn new(first: u16, mask: u16) -> PadChord {
        PadChord { first, mask }
    }
}

/// Chords other tools use: ours (RB + D-pad Left, the studio menu, from 12-12), Menyoo (4.x pad open combo RB + D-pad
/// Down; older LB + RB), the Vicky mod /
/// Protagonist Swap (RB + D-pad Right). A wheel chord may not contain any of them.
pub const RESERVED_PAD: [u16; 5] = [pad::LB | pad::LEFT, pad::RB | pad::LEFT, pad::RB | pad::DOWN, pad::LB | pad::RB, pad::RB | pad::RIGHT];

/// Keys the wheel may not use: F1 to F12 (ours F3 / F1, larp, Menyoo, Kerosene, Vicky), Kerosene's fallbacks (Home, End,
/// PgUp, PgDn, Delete, Pause, Scroll Lock), ViceHook (Insert, backtick), the larp host's stand-in pad keys and sticks
/// (Esc, Tab, Enter, Backspace, arrows, Q E F H X Y Z C, W A S D, I J K L), Space (stops in the wheel) and the modifiers.
pub fn key_reserved(vk: u16) -> bool {
    matches!(vk, 0x70..=0x7B | 0x24 | 0x23 | 0x21 | 0x22 | 0x2E | 0x13 | 0x91 | 0x2D | 0xC0 | 0x1B | 0x09 | 0x0D | 0x08 | 0x20 | 0x25..=0x28 | 0x10..=0x12 | 0xA0..=0xA5 | 0x5B | 0x5C)
        || b"QEFHXYZCWASDIJKL".contains(&(vk as u8)) && vk < 0x80
}

/// `anim_wheel_mode`: which wheel runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// No wheel (the default).
    #[default]
    Off,
    /// Our own wheel, opened by `anim_wheel_key` or `anim_wheel_pad` (the first wheel, 12-11).
    Standalone,
    /// A third page in the game's own wheel: hold LB (items), RB (weapons), RB again (animations). The keyboard key
    /// still opens the standalone wheel; the pad chord is not used (LB + D-pad is the game wheel's quick use).
    GameWheel,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Standalone => "standalone",
            Mode::GameWheel => "game_wheel",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// `anim_wheel_mode = standalone|game_wheel|off` (default off); the older `anim_wheel = on` means standalone.
    pub mode: Mode,
    /// The held key (Windows virtual key); None = keyboard off.
    pub key: Option<u16>,
    /// The pad chord (first button + full XInput bitmask); None = pad off.
    pub pad: Option<PadChord>,
}

impl Default for Config {
    fn default() -> Config {
        Config { mode: Mode::Off, key: Some(DEFAULT_KEY), pad: Some(DEFAULT_PAD_CHORD) }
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

fn off_word(v: &str) -> bool {
    matches!(v.to_ascii_lowercase().as_str(), "off" | "none" | "0" | "no" | "false")
}

/// A key name: a letter, a digit, `F1`..`F24` or a hex virtual key (`0x4E`).
pub fn parse_key(v: &str) -> Option<u16> {
    let v = v.trim();
    if let Some(h) = v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
        return u16::from_str_radix(h, 16).ok().filter(|k| (1..=0xFE).contains(k));
    }
    let up = v.to_ascii_uppercase();
    if up.len() == 1 {
        let c = up.as_bytes()[0];
        return c.is_ascii_alphanumeric().then_some(u16::from(c));
    }
    let n: u16 = up.strip_prefix('F')?.parse().ok()?;
    (1..=24).contains(&n).then(|| 0x6F + n)
}

/// A pad chord: button names joined by `+` (a b x y lb rb l3 r3 back view start menu up down left right), two at least.
/// Preserves the first listed button so callers can require it to be held before the rest.
pub fn parse_pad_chord(v: &str) -> Option<PadChord> {
    let mut first = 0u16;
    let mut bits = 0u16;
    let mut n = 0;
    for t in v.split('+') {
        let b = match t.trim().to_ascii_lowercase().as_str() {
            "a" => pad::A,
            "b" => pad::B,
            "x" => pad::X,
            "y" => pad::Y,
            "lb" => pad::LB,
            "rb" => pad::RB,
            "l3" => pad::L3,
            "r3" => pad::R3,
            "back" | "view" | "select" => pad::BACK,
            "start" | "menu" => pad::START,
            "up" => pad::UP,
            "down" => pad::DOWN,
            "left" => pad::LEFT,
            "right" => pad::RIGHT,
            _ => return None,
        };
        if first == 0 {
            first = b;
        }
        bits |= b;
        n += 1;
    }
    (n >= 2 && bits.count_ones() >= 2).then_some(PadChord { first, mask: bits })
}

/// Bitmask form of [`parse_pad_chord`].
pub fn parse_pad(v: &str) -> Option<u16> {
    parse_pad_chord(v).map(|c| c.mask)
}

/// The chord contains one of the reserved chords (pressing it would also fire that tool).
pub fn pad_reserved(bits: u16) -> bool {
    RESERVED_PAD.iter().any(|&r| bits & r == r)
}

impl Config {
    /// A wheel runs (`mode` is not off).
    pub fn on(&self) -> bool {
        self.mode != Mode::Off
    }

    /// Reads the keys from villain-wear-render.txt. Returns warnings (a refused value keeps the default).
    pub fn parse(text: &str) -> (Config, Vec<String>) {
        let mut c = Config::default();
        let mut w = vec![];
        if let Some(v) = value(text, "anim_wheel") {
            match v.to_ascii_lowercase().as_str() {
                "on" | "1" | "yes" | "true" => c.mode = Mode::Standalone,
                "off" | "0" | "no" | "false" => c.mode = Mode::Off,
                _ => w.push(format!("anim_wheel = {v:?}: on or off; off used")),
            }
        }
        // the mode wins over `anim_wheel`
        if let Some(v) = value(text, "anim_wheel_mode") {
            match v.to_ascii_lowercase().replace('-', "_").as_str() {
                "standalone" | "own" => c.mode = Mode::Standalone,
                "game_wheel" | "game" => c.mode = Mode::GameWheel,
                "off" | "none" | "0" | "no" | "false" => c.mode = Mode::Off,
                _ => {
                    c.mode = Mode::Off;
                    w.push(format!("anim_wheel_mode = {v:?}: standalone, game_wheel or off; off used"));
                }
            }
        }
        if let Some(v) = value(text, "anim_wheel_key") {
            if off_word(v) {
                c.key = None;
            } else {
                match parse_key(v) {
                    Some(k) if key_reserved(k) => w.push(format!("anim_wheel_key = {v:?}: used by the game, another tool or the wheel itself; 6 used")),
                    Some(k) => c.key = Some(k),
                    None => w.push(format!("anim_wheel_key = {v:?}: a letter, digit, F-key or 0x code; 6 used")),
                }
            }
        }
        if let Some(v) = value(text, "anim_wheel_pad") {
            if off_word(v) {
                c.pad = None;
            } else {
                match parse_pad_chord(v) {
                    Some(p) if pad_reserved(p.mask) => w.push(format!("anim_wheel_pad = {v:?}: contains LB+Down (menu), LB+RB or RB+Left (Menyoo) or RB+Right (Vicky); lb+up used")),
                    Some(p) => c.pad = Some(p),
                    None => w.push(format!("anim_wheel_pad = {v:?}: two or more of a b x y lb rb l3 r3 back start up down left right joined by +; lb+up used")),
                }
            }
        }
        (c, w)
    }
}

/// The chord is fully held.
pub fn chord_down(chord: u16, buttons: u16) -> bool {
    chord != 0 && buttons & chord == chord
}

const GATE_IDLE: u8 = 0;
const GATE_ARMED: u8 = 1;
const GATE_ACTIVE: u8 = 2;

fn step_chord_state(state: u8, chord: PadChord, buttons: u16) -> (u8, bool) {
    if chord.first == 0 || chord.mask == 0 || chord.mask & chord.first != chord.first {
        return (GATE_IDLE, false);
    }
    let rest = chord.mask & !chord.first;
    let first_down = buttons & chord.first == chord.first;
    let rest_any = buttons & rest != 0;
    let all_down = buttons & chord.mask == chord.mask;
    match state {
        GATE_IDLE => {
            if first_down && !rest_any {
                (GATE_ARMED, false)
            } else {
                (GATE_IDLE, false)
            }
        }
        GATE_ARMED => {
            if !first_down {
                (GATE_IDLE, false)
            } else if all_down {
                (GATE_ACTIVE, true)
            } else {
                (GATE_ARMED, false)
            }
        }
        _ => {
            if !first_down {
                (GATE_IDLE, false)
            } else if !rest_any {
                (GATE_ARMED, false)
            } else {
                (GATE_ACTIVE, false)
            }
        }
    }
}

/// Order-sensitive gate for a configurable pad chord: only activates when `chord.first` was
/// already held without any other button of `chord.mask`, and the remaining buttons are then
/// pressed while `chord.first` stays held.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChordGate(u8);

impl ChordGate {
    pub const fn new() -> ChordGate {
        ChordGate(GATE_IDLE)
    }

    pub fn reset(&mut self) {
        self.0 = GATE_IDLE;
    }

    /// Advance one sample. Returns `(edge, active)`: `edge` is true on the sample the chord
    /// activates; `active` is true while the chord remains held after activating.
    pub fn step(&mut self, chord: PadChord, buttons: u16) -> (bool, bool) {
        let (next, edge) = step_chord_state(self.0, chord, buttons);
        self.0 = next;
        (edge, next == GATE_ACTIVE)
    }
}

/// Lock-free atomic version of [`ChordGate`] for input-hook threads.
pub struct AtomicChordGate(AtomicU8);

impl AtomicChordGate {
    pub const fn new() -> AtomicChordGate {
        AtomicChordGate(AtomicU8::new(GATE_IDLE))
    }

    /// Advance one sample and return whether the chord is currently active (activated with
    /// `chord.first` held first and still held).
    pub fn step_active(&self, chord: PadChord, buttons: u16) -> bool {
        let mut cur = self.0.load(Acquire);
        loop {
            let (next, _) = step_chord_state(cur, chord, buttons);
            match self.0.compare_exchange_weak(cur, next, AcqRel, Acquire) {
                Ok(_) => return next == GATE_ACTIVE,
                Err(actual) => cur = actual,
            }
        }
    }
}

impl Default for AtomicChordGate {
    fn default() -> AtomicChordGate {
        AtomicChordGate::new()
    }
}

/// What must stay held to keep the wheel open: the chord without its D-pad buttons (the D-pad is the tap that opens),
/// or the whole chord when it is all D-pad.
pub fn hold_mask(chord: u16) -> u16 {
    let m = chord & !pad::DPAD;
    if m == 0 { chord } else { m }
}

pub fn chord_holding(chord: u16, buttons: u16) -> bool {
    let m = hold_mask(chord);
    m != 0 && buttons & m == m
}

/// A readable chord ("LB + D-pad Up") for the hint line and the log.
pub fn pad_name(bits: u16) -> String {
    const N: [(u16, &str); 14] = [
        (pad::LB, "LB"),
        (pad::RB, "RB"),
        (pad::L3, "L3"),
        (pad::R3, "R3"),
        (pad::BACK, "View"),
        (pad::START, "Menu"),
        (pad::A, "A"),
        (pad::B, "B"),
        (pad::X, "X"),
        (pad::Y, "Y"),
        (pad::UP, "D-pad Up"),
        (pad::DOWN, "D-pad Down"),
        (pad::LEFT, "D-pad Left"),
        (pad::RIGHT, "D-pad Right"),
    ];
    N.iter().filter(|(b, _)| bits & b != 0).map(|(_, n)| *n).collect::<Vec<_>>().join(" + ")
}

/// A readable chord with the required first button listed first.
pub fn pad_name_chord(chord: PadChord) -> String {
    let rest = chord.mask & !chord.first;
    if rest == 0 {
        return pad_name(chord.mask);
    }
    format!("{} + {}", pad_name(chord.first), pad_name(rest))
}

pub fn key_name(vk: u16) -> String {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => char::from(vk as u8).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        _ => format!("key {vk:#04x}"),
    }
}

// ---- pages

/// Slices per page.
pub const PER_PAGE: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    /// `anims::FAVOURITES` or `anims::FIRST_CATEGORY`.
    pub group: &'static str,
    /// Indices into the entries, at most `PER_PAGE`.
    pub items: Vec<usize>,
    /// This page within its group (0-based) and the group's page count.
    pub nth: usize,
    pub of: usize,
}

/// Favourites first (extra ones only with `extra`), then the Dances group without the entries already shown as
/// favourites (extra dances stay in the extra category), `PER_PAGE` a page.
pub fn pages(entries: &[Entry], favs: &[FavKey], extra: bool) -> Vec<Page> {
    let f = anims::entries_in(entries, anims::FAVOURITES, extra, favs);
    let d: Vec<usize> = anims::entries_in(entries, anims::FIRST_CATEGORY, extra, favs).into_iter().filter(|i| !f.contains(i)).collect();
    let mut out = vec![];
    for (group, list) in [(anims::FAVOURITES, f), (anims::FIRST_CATEGORY, d)] {
        let of = list.len().div_ceil(PER_PAGE);
        for (nth, chunk) in list.chunks(PER_PAGE).enumerate() {
            out.push(Page { group, items: chunk.to_vec(), nth, of });
        }
    }
    out
}

// ---- geometry

/// The slice under direction (x right, y up) on a wheel of `n` slices; slice 0 is centred straight up and they go
/// clockwise. None when `n` is 0 or the direction is zero / not finite.
pub fn slice_at(x: f32, y: f32, n: usize) -> Option<usize> {
    if n == 0 || !(x.is_finite() && y.is_finite()) || (x == 0.0 && y == 0.0) {
        return None;
    }
    let tau = std::f32::consts::TAU;
    let step = tau / n as f32;
    let a = x.atan2(y).rem_euclid(tau);
    Some((((a + step / 2.0) / step).floor() as usize) % n)
}

/// The centre direction of slice `i` of `n` as (x right, y up), unit length.
pub fn slice_dir(i: usize, n: usize) -> (f32, f32) {
    let a = std::f32::consts::TAU * i as f32 / n.max(1) as f32;
    (a.sin(), a.cos())
}

/// A stick (already dead-zoned, -1..1) must lean this far to pick a slice; below, the last pick stays (as the game's
/// own wheels do: letting go of the stick keeps the highlight).
pub const STICK_PICK: f32 = 0.5;
/// The mouse moves a virtual pointer of this many raw counts at most from the centre ...
pub const MOUSE_RADIUS: f32 = 240.0;
/// ... and inside this many it points at the centre (Stop).
pub const MOUSE_CENTRE: f32 = 70.0;
/// Released this soon after opening without picking anything: the wheel stays open (latched) for A / click / Enter.
pub const TAP_MS: u64 = 300;

// ---- the wheel machine

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sel {
    Stop,
    Slice(usize),
}

/// One UI tick of input while the wheel is open (edges, except `hold`, `stick` and `mouse`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct In {
    /// The opening chord / key is still held.
    pub hold: bool,
    /// The stick leaning furthest, dead-zoned, x right y up.
    pub stick: (f32, f32),
    /// Raw mouse counts since the last tick (x right, y DOWN, as raw input gives them).
    pub mouse: (i32, i32),
    pub accept: bool,
    pub cancel: bool,
    pub stop: bool,
    pub next: bool,
    pub prev: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Play entry `i` on the player.
    Play(usize),
    Stop,
    Cancel,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Wheel {
    pub opened_at: u64,
    pub page: usize,
    pub sel: Sel,
    /// Released early without a pick: open until A / click / Enter / B.
    pub latched: bool,
    /// A pick was made with the stick or the mouse.
    pub moved: bool,
    /// The mouse's virtual pointer (raw counts, x right y up), clamped to `MOUSE_RADIUS`.
    pub pointer: (f32, f32),
    /// The page inside the game's wheel: letting go of LB closes the game's wheel too, so a quick release never
    /// latches, and a release on the centre changes nothing (Y stops instead).
    pub game: bool,
}

impl Wheel {
    pub fn open(now: u64) -> Wheel {
        Wheel { opened_at: now, page: 0, sel: Sel::Stop, latched: false, moved: false, pointer: (0.0, 0.0), game: false }
    }

    /// The animations page of the game's wheel (`anim_wheel_mode = game_wheel`).
    pub fn open_game(now: u64) -> Wheel {
        Wheel { game: true, ..Wheel::open(now) }
    }

    fn commit(&self, pages: &[Page]) -> Outcome {
        match self.sel {
            Sel::Stop => Outcome::Stop,
            Sel::Slice(i) => pages.get(self.page).and_then(|p| p.items.get(i)).map_or(Outcome::Cancel, |&e| Outcome::Play(e)),
        }
    }

    /// One tick. `Some(outcome)`: the wheel closes with it.
    pub fn step(&mut self, now: u64, i: &In, pages: &[Page]) -> Option<Outcome> {
        if i.cancel {
            return Some(Outcome::Cancel);
        }
        if i.stop {
            return Some(Outcome::Stop);
        }
        if !pages.is_empty() && (i.next || i.prev) {
            let n = pages.len();
            self.page = if i.next { (self.page + 1) % n } else { (self.page + n - 1) % n };
            self.sel = Sel::Stop;
        }
        let slices = pages.get(self.page).map_or(0, |p| p.items.len());
        let (sx, sy) = i.stick;
        if (sx * sx + sy * sy).sqrt() >= STICK_PICK {
            if let Some(s) = slice_at(sx, sy, slices) {
                self.sel = Sel::Slice(s);
                self.moved = true;
            }
        }
        if i.mouse != (0, 0) {
            let (mut px, mut py) = (self.pointer.0 + i.mouse.0 as f32, self.pointer.1 - i.mouse.1 as f32);
            let m = (px * px + py * py).sqrt();
            if m > MOUSE_RADIUS {
                (px, py) = (px / m * MOUSE_RADIUS, py / m * MOUSE_RADIUS);
            }
            self.pointer = (px, py);
            self.sel = if (px * px + py * py).sqrt() < MOUSE_CENTRE { Sel::Stop } else { slice_at(px, py, slices).map_or(Sel::Stop, Sel::Slice) };
            self.moved = true;
        }
        if i.accept {
            return Some(self.commit(pages));
        }
        if !i.hold && !self.latched {
            if self.game {
                return Some(if self.sel == Sel::Stop { Outcome::Cancel } else { self.commit(pages) });
            }
            if !self.moved && now.saturating_sub(self.opened_at) < TAP_MS {
                self.latched = true;
                return None;
            }
            return Some(self.commit(pages));
        }
        None
    }
}

// ---- the game's wheel (anim_wheel_mode = game_wheel)
//
// Research 12-11 (game data, read-only): the game's wheel is the HUD scene HUD_QUICK_SELECT, data source
// `WeaponWheelRoot` with the tabs `_isCurrentTabItem`, `_isCurrentTabWeapon`, `_isCurrentTabVehicle` (shown only when
// `_isTabVehicleVisible`) and one tab input, INPUT_HUD_QUICK_SELECT_NEXT_WHEEL (no "previous wheel"). Its open state
// can be read (the HUD screen table, the DLL side); the active tab could not be (no handle to WeaponWheelRoot). So the
// tab is tracked from the pad: LB pressed opens it on Items, each RB press while it shows goes to the next tab. On foot
// (no vehicle tab) the RB press on Weapons is taken from the game and shows our Animations page over its wheel; RB
// there goes on to Items (that press reaches the game, whose wheel goes Weapons -> Items, INFERRED: NEXT_WHEEL cycles).
// Letting go of LB on our page plays the pick. While our page shows, RB, A, B, X, Y, the D-pad, the sticks and the
// triggers are hidden from the game (its wheel must not move or quick-use under ours); LB passes, so its wheel stays
// open behind our page. Nothing here touches the game.

/// Buttons hidden from the game while our page shows (XInput bits). LB passes: it holds the game's wheel open.
pub const GAME_HIDE: u16 = pad::RB | pad::A | pad::B | pad::X | pad::Y | pad::DPAD | pad::L3 | pad::R3;

/// After our page goes (LB let go, RB on, the game closed its wheel) the sticks and triggers stay hidden from the game
/// this long, so a stick still leaning at the release does not pick in the game's wheel.
pub const GAME_QUIET_MS: u64 = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Items,
    Weapons,
    Anims,
}

/// What the tracker sees. `lb` / `rb`: held (every pad OR-ed). `shown`: the game's wheel shows (HUD_QUICK_SELECT
/// visible); None = it could not be read, then the pad alone decides. `allowed`: on foot (no vehicle tab), as last read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GameIn {
    pub now: u64,
    pub lb: bool,
    pub rb: bool,
    pub shown: Option<bool>,
    pub allowed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameEv {
    /// RB on Weapons: our page shows.
    Enter,
    /// RB on our page: on to Items, our page goes (nothing plays).
    Leave,
    /// LB let go on our page: play the pick.
    Release,
    /// The game's wheel closed while our page showed (hit, cutscene, phone): nothing plays.
    Lost,
}

/// The game wheel's tab as the pad says. Stepped on every LB / RB change (from the input hooks, so the RB press that
/// shows our page is hidden in the same read) and on every change of `shown`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tracker {
    lb: bool,
    rb: bool,
    pub tab: Tab,
    /// The game's wheel was seen showing during this LB hold.
    seen: bool,
    /// This hold is no longer tracked (the game closed its wheel, or a vehicle tab follows Weapons).
    gone: bool,
    /// An RB press was taken from the game: it stays hidden until RB is let go.
    rb_taken: bool,
    quiet_until: u64,
}

impl Default for Tracker {
    fn default() -> Tracker {
        Tracker { lb: false, rb: false, tab: Tab::Items, seen: false, gone: false, rb_taken: false, quiet_until: 0 }
    }
}

impl Tracker {
    pub fn step(&mut self, i: GameIn) -> Option<GameEv> {
        let (lb_down, lb_up, rb_down) = (i.lb && !self.lb, !i.lb && self.lb, i.rb && !self.rb);
        (self.lb, self.rb) = (i.lb, i.rb);
        if !i.rb {
            self.rb_taken = false;
        }
        let was_ours = self.tab == Tab::Anims;
        if lb_up || (!i.lb && self.tab != Tab::Items) {
            (self.tab, self.seen, self.gone) = (Tab::Items, false, false);
            return was_ours.then(|| self.left(i.now, GameEv::Release));
        }
        if !i.lb {
            return None;
        }
        if lb_down {
            (self.tab, self.seen, self.gone) = (Tab::Items, false, false);
        }
        match i.shown {
            Some(true) => self.seen = true,
            Some(false) if self.seen && !self.gone => {
                (self.tab, self.gone) = (Tab::Items, true);
                return was_ours.then(|| self.left(i.now, GameEv::Lost));
            }
            _ => {}
        }
        if !rb_down || self.gone || i.shown == Some(false) {
            return None;
        }
        match self.tab {
            Tab::Items => {
                self.tab = Tab::Weapons;
                None
            }
            Tab::Weapons if i.allowed => {
                (self.tab, self.rb_taken) = (Tab::Anims, true);
                Some(GameEv::Enter)
            }
            Tab::Weapons => {
                // a vehicle tab comes next: the game's own business
                self.gone = true;
                None
            }
            Tab::Anims => {
                self.tab = Tab::Items;
                Some(self.left(i.now, GameEv::Leave))
            }
        }
    }

    fn left(&mut self, now: u64, ev: GameEv) -> GameEv {
        self.quiet_until = now + GAME_QUIET_MS;
        ev
    }

    /// Our page shows.
    pub fn ours(&self) -> bool {
        self.lb && self.tab == Tab::Anims
    }

    /// XInput buttons the game must not see now.
    pub fn hide_buttons(&self) -> u16 {
        (if self.ours() { GAME_HIDE } else { 0 }) | (if self.rb_taken { pad::RB } else { 0 })
    }

    /// The sticks and triggers are hidden from the game now.
    pub fn hide_axes(&self, now: u64) -> bool {
        now < self.axes_until()
    }

    /// Until when the sticks and triggers are hidden (`u64::MAX` while our page shows), for a lock-free read.
    pub fn axes_until(&self) -> u64 {
        if self.ours() { u64::MAX } else { self.quiet_until }
    }
}

/// LB and RB from several sources (each SDL pad the game polls, and XInput), OR-ed. The game reads every pad button
/// by button; one shared bit set flickered between pads (12-10), so each source keeps its own. A source not read for
/// `PAD_STALE_MS` no longer counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PadMerge {
    /// (source, buttons, last read ms); source 0 = a free slot.
    src: [(usize, u16, u64); 4],
}

pub const PAD_STALE_MS: u64 = 1000;

impl PadMerge {
    /// Source `src` (non-zero) read the buttons in `mask` as `bits`. Returns every fresh source's buttons OR-ed.
    pub fn set(&mut self, src: usize, mask: u16, bits: u16, now: u64) -> u16 {
        let slot = self.src.iter().position(|s| s.0 == src).unwrap_or_else(|| {
            // a free slot, else the oldest
            self.src.iter().enumerate().min_by_key(|(_, s)| if s.0 == 0 { 0 } else { s.2.max(1) }).map_or(0, |(i, _)| i)
        });
        let s = &mut self.src[slot];
        if s.0 != src {
            *s = (src, 0, now);
        }
        s.1 = (s.1 & !mask) | (bits & mask);
        s.2 = now;
        self.get(now)
    }

    pub fn get(&self, now: u64) -> u16 {
        self.src.iter().filter(|s| s.0 != 0 && now.saturating_sub(s.2) < PAD_STALE_MS).fold(0, |w, s| w | s.1)
    }
}

/// Held this long, Y on our page adds or removes the slice's animation from the favourites; a shorter press stops.
pub const HOLD_MS: u64 = 600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Tap,
    Hold,
}

/// A button's tap (let go before `HOLD_MS`) or hold (once, at `HOLD_MS`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HoldTap {
    at: Option<u64>,
    fired: bool,
}

impl HoldTap {
    pub fn step(&mut self, now: u64, down: bool) -> Option<Press> {
        match (self.at, down) {
            (None, true) => {
                (self.at, self.fired) = (Some(now), false);
                None
            }
            (Some(t), true) if !self.fired && now.saturating_sub(t) >= HOLD_MS => {
                self.fired = true;
                Some(Press::Hold)
            }
            (Some(_), false) => {
                self.at = None;
                (!self.fired).then_some(Press::Tap)
            }
            _ => None,
        }
    }

    /// Forget a press (the page went): its release is not a tap.
    pub fn clear(&mut self) {
        *self = HoldTap::default();
    }
}

// ---- refusal (where an animation may not start, or must stop, on the player)

/// What the script thread read about the player this tick. `None` = the read was refused or faulted (refuses).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Checks {
    pub in_vehicle: Option<bool>,
    pub on_foot: Option<bool>,
    pub cutscene: Option<bool>,
    pub faded_out: Option<bool>,
    pub switching: Option<bool>,
    pub dead: Option<bool>,
    pub ragdoll: Option<bool>,
    pub falling: Option<bool>,
    pub in_air: Option<bool>,
    pub in_water: Option<bool>,
    pub swimming: Option<bool>,
    pub climbing: Option<bool>,
    pub jumping: Option<bool>,
    /// IS_PED_IN_COMBAT (target: none), IS_PED_IN_MELEE_COMBAT, IS_PED_SHOOTING, _IS_PED_AIMING, IS_PLAYER_FREE_AIMING.
    pub in_combat: Option<bool>,
    pub melee: Option<bool>,
    pub shooting: Option<bool>,
    pub aiming: Option<bool>,
    pub free_aiming: Option<bool>,
    /// Our own model change is under way.
    pub model_busy: bool,
}

/// Why an animation may not play on the player now; None = it may. The photo session's order (vehicle, foot,
/// cutscene, fade, switch, dead, ragdoll, falling, air, water), then swimming / climbing / jumping and combat.
/// IS_PLAYER_CONTROL_ON is deliberately NOT read: it reads off while our menu is open (run 15, 12-10). The wanted
/// level is not a refusal (dancing while wanted is allowed; fighting is not).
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
        .or_else(|| yes(c.cutscene, "cutscene_unread", "cutscene"))
        .or_else(|| yes(c.faded_out, "fade_unread", "screen_faded_out"))
        .or_else(|| yes(c.switching, "switch_unread", "player_switch"))
        .or_else(|| yes(c.dead, "dead_unread", "dead"))
        .or_else(|| yes(c.ragdoll, "ragdoll_unread", "ragdoll"))
        .or_else(|| yes(c.falling, "falling_unread", "falling"))
        .or_else(|| yes(c.in_air, "in_air_unread", "in_air"))
        .or_else(|| yes(c.in_water, "in_water_unread", "in_water"))
        .or_else(|| yes(c.swimming, "swimming_unread", "swimming"))
        .or_else(|| yes(c.climbing, "climbing_unread", "climbing"))
        .or_else(|| yes(c.jumping, "jumping_unread", "jumping"))
        .or_else(|| yes(c.in_combat, "combat_unread", "in_combat"))
        .or_else(|| yes(c.melee, "combat_unread", "in_combat"))
        .or_else(|| yes(c.shooting, "combat_unread", "in_combat"))
        .or_else(|| yes(c.aiming, "combat_unread", "in_combat"))
        .or_else(|| yes(c.free_aiming, "combat_unread", "in_combat"))
}

/// The line the wheel shows for a refusal.
pub fn refusal_text(why: &str) -> &'static str {
    match why {
        "in_vehicle" => "Not in a vehicle",
        "not_on_foot" => "Only on foot",
        "cutscene" => "Not during a cutscene",
        "screen_faded_out" | "player_switch" => "Not while the screen is switching",
        "dead" => "Not now",
        "ragdoll" | "falling" | "in_air" | "jumping" | "climbing" => "Not while falling or climbing",
        "in_water" | "swimming" => "Not in water",
        "in_combat" => "Not in combat",
        "model_change_busy" => "Wait for the character change",
        "no_player" => "No player",
        _ => "Not now: the game state could not be read",
    }
}

/// Faster than this (m/s, GET_ENTITY_SPEED) while an animation plays: the player moved (pushed, or walked out of it);
/// it stops. A backup to the input watch below; UNVERIFIED whether a scripted animation moves the root this fast.
pub const MOVE_SPEED: f32 = 2.0;

/// While an animation plays on the player: why it must stop now (a refusal, or moving).
pub fn stop_reason(c: &Checks, speed: Option<f32>) -> Option<&'static str> {
    refusal(c).or_else(|| speed.filter(|s| s.is_finite() && *s > MOVE_SPEED).map(|_| "moving"))
}

// ---- moving stops it

/// The left stick (dead-zoned, -1..1) leaning this far is a move.
pub const MOVE_STICK: f32 = 0.35;

/// A move input: the left stick off rest, or a movement key (W A S D, Space) held.
pub fn move_input(left: (f32, f32), keys: bool) -> bool {
    keys || (left.0 * left.0 + left.1 * left.1).sqrt() >= MOVE_STICK
}

/// Moving stops the animation, but only once the controls were at rest after it started (the stick that picked the
/// slice, or a key still held, must not stop it at once).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MoveWatch {
    armed: bool,
}

impl MoveWatch {
    /// A new animation started: wait for rest first.
    pub fn reset(&mut self) {
        self.armed = false;
    }
    /// True: stop now.
    pub fn step(&mut self, moving: bool) -> bool {
        if !self.armed {
            self.armed = !moving;
            return false;
        }
        moving
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anims::parse_tsv;

    #[test]
    fn config_defaults_off_with_n_and_lb_up() {
        let (c, w) = Config::parse("");
        assert_eq!(c, Config { mode: Mode::Off, key: Some(0x36), pad: Some(DEFAULT_PAD_CHORD) });
        assert!(w.is_empty() && !c.on());
        let (c, w) = Config::parse("anim_wheel = on # yes\nanim_wheel_key = g\nanim_wheel_pad = RB + up\n");
        assert_eq!(c, Config { mode: Mode::Standalone, key: Some(0x47), pad: Some(PadChord::new(pad::RB, pad::RB | pad::UP)) });
        assert!(w.is_empty(), "{w:?}");
        let (c, _) = Config::parse("anim_wheel=on\nanim_wheel_key=off\nanim_wheel_pad=none");
        assert_eq!((c.key, c.pad), (None, None));
        let (c, _) = Config::parse("anim_wheel_key = F13\nanim_wheel_pad = lb+r3");
        assert_eq!((c.key, c.pad), (Some(0x7C), Some(PadChord::new(pad::LB, pad::LB | pad::R3))));
        let (c, _) = Config::parse("anim_wheel_pad = up+rb");
        assert_eq!(c.pad, Some(PadChord::new(pad::UP, pad::UP | pad::RB)));
        assert_eq!(pad_name_chord(c.pad.unwrap()), "D-pad Up + RB");
        let (c, _) = Config::parse("anim_wheel_key = 0x4F");
        assert_eq!(c.key, Some(0x4F));
    }

    #[test]
    fn config_refuses_clashing_keys_and_chords() {
        for bad in ["F3", "F1", "F7", "w", "Q", "e", "x", "0x2D", "0x20", "0x1B"] {
            let (c, w) = Config::parse(&format!("anim_wheel_key = {bad}"));
            assert_eq!(c.key, Some(DEFAULT_KEY), "{bad}");
            assert_eq!(w.len(), 1, "{bad}");
        }
        for bad in ["lb+left", "rb+down", "LB+RB", "rb+left", "rb+right", "lb+rb+up", "a", "lb+lb", "lb+jump", ""] {
            let (c, w) = Config::parse(&format!("anim_wheel_pad = {bad}"));
            assert_eq!(c.pad, Some(DEFAULT_PAD_CHORD), "{bad}");
            assert_eq!(w.len(), 1, "{bad}");
        }
        let (c, w) = Config::parse("anim_wheel = maybe");
        assert!(!c.on() && w.len() == 1);
        assert!(!pad_reserved(DEFAULT_PAD) && !key_reserved(DEFAULT_KEY));
    }

    #[test]
    fn chord_gate_requires_first_button_held_first() {
        let chord = PadChord::new(pad::LB, pad::LB | pad::UP);
        let mut g = ChordGate::new();
        // Reverse order (D-pad Up first, then LB) must not fire.
        assert_eq!(g.step(chord, pad::UP), (false, false));
        assert_eq!(g.step(chord, pad::LB | pad::UP), (false, false));
        assert_eq!(g.step(chord, 0), (false, false));
        // Simultaneous press must not fire.
        assert_eq!(g.step(chord, pad::LB | pad::UP), (false, false));
        assert_eq!(g.step(chord, 0), (false, false));
        // First button (LB) held first, then D-pad Up: fires once and stays active while held.
        assert_eq!(g.step(chord, pad::LB), (false, false));
        assert_eq!(g.step(chord, pad::LB | pad::UP), (true, true));
        assert_eq!(g.step(chord, pad::LB | pad::UP), (false, true));
        // Releasing D-pad Up while keeping LB re-arms for a second press.
        assert_eq!(g.step(chord, pad::LB), (false, false));
        assert_eq!(g.step(chord, pad::LB | pad::UP), (true, true));

        // 3-button custom chord: only the first listed button must be held first.
        let tri = PadChord::new(pad::A, pad::A | pad::B | pad::UP);
        let mut g3 = ChordGate::new();
        assert_eq!(g3.step(tri, pad::B), (false, false));
        assert_eq!(g3.step(tri, pad::A | pad::B), (false, false));
        assert_eq!(g3.step(tri, pad::A | pad::B | pad::UP), (false, false));
        assert_eq!(g3.step(tri, 0), (false, false));
        assert_eq!(g3.step(tri, pad::A), (false, false));
        assert_eq!(g3.step(tri, pad::A | pad::UP), (false, false));
        assert_eq!(g3.step(tri, pad::A | pad::B | pad::UP), (true, true));

        // AtomicChordGate matches the same ordering.
        let ag = AtomicChordGate::new();
        assert!(!ag.step_active(chord, pad::UP));
        assert!(!ag.step_active(chord, pad::LB | pad::UP));
        assert!(!ag.step_active(chord, 0));
        assert!(!ag.step_active(chord, pad::LB));
        assert!(ag.step_active(chord, pad::LB | pad::UP));
    }

    #[test]
    fn chord_hold_drops_the_dpad() {
        assert!(chord_down(DEFAULT_PAD, pad::LB | pad::UP | pad::A));
        assert!(!chord_down(DEFAULT_PAD, pad::LB));
        assert_eq!(hold_mask(DEFAULT_PAD), pad::LB);
        assert!(chord_holding(DEFAULT_PAD, pad::LB), "D-pad Up may be let go");
        assert!(!chord_holding(DEFAULT_PAD, pad::UP));
        assert_eq!(hold_mask(pad::UP | pad::LEFT), pad::UP | pad::LEFT);
        assert_eq!(hold_mask(pad::A | pad::B), pad::A | pad::B);
        assert!(!chord_down(0, 0xFFFF));
        assert_eq!(pad_name(DEFAULT_PAD), "LB + D-pad Up");
        assert_eq!(key_name(DEFAULT_KEY), "6");
        assert_eq!(key_name(0x7C), "F13");
    }

    fn tsv(n_dances: usize) -> String {
        let mut s = String::from("category\tname\tdict_hash\tclip_hash\tlooped\tupper_body\tgroup\n");
        for i in 0..n_dances {
            s.push_str(&format!("Dances\tD{i}\t{:#010x}\t0x00000001\tTrue\tFalse\t\n", 0x100 + i));
        }
        s.push_str("Dances\tTwerk\t0x00000900\t0x00000001\tTrue\tFalse\tadult-tab-candidate\n");
        s.push_str("Smoke & Drink\tSmoke\t0x00000901\t0x00000002\tTrue\tTrue\t\n");
        s.push_str("Strip & Pole\tPole\t0x00000902\t0x00000003\tTrue\tFalse\tadult-tab\n");
        s
    }

    #[test]
    fn pages_favourites_first_then_dances_eight_a_page() {
        let (e, w) = parse_tsv(&tsv(10));
        assert!(w.is_empty());
        let (twerk, smoke, pole) = (10, 11, 12);
        // no favourites: Dances only, 8 + 2, adult Twerk never
        let p = pages(&e, &[], true);
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].group, p[0].items.len(), p[0].nth, p[0].of), (anims::FIRST_CATEGORY, 8, 0, 2));
        assert_eq!(p[1].items, vec![8, 9]);
        assert!(!p.iter().any(|p| p.items.contains(&twerk)));
        // favourites: smoke, a dance and the adult pole; the dance is not listed twice
        let favs = vec![e[smoke].fav_key(), e[3].fav_key(), e[pole].fav_key()];
        let p = pages(&e, &favs, false);
        assert_eq!(p[0].group, anims::FAVOURITES);
        assert_eq!(p[0].items, vec![3, smoke], "list order, extra favourite hidden while extra off");
        assert_eq!(p.iter().filter(|p| p.group == anims::FIRST_CATEGORY).map(|p| p.items.len()).sum::<usize>(), 9);
        let p = pages(&e, &favs, true);
        assert_eq!(p[0].items, vec![3, smoke, pole], "extra favourite only with extra on");
        // 9 favourites: two favourite pages before the dances
        let favs: Vec<FavKey> = (0..9).map(|i| e[i].fav_key()).collect();
        let p = pages(&e, &favs, false);
        assert_eq!(p.iter().map(|p| (p.group, p.items.len(), p.nth, p.of)).collect::<Vec<_>>(), vec![(anims::FAVOURITES, 8, 0, 2), (anims::FAVOURITES, 1, 1, 2), (anims::FIRST_CATEGORY, 1, 0, 1)]);
        assert!(pages(&[], &[], true).is_empty());
    }

    #[test]
    fn geometry_slice_zero_up_then_clockwise() {
        assert_eq!(slice_at(0.0, 1.0, 8), Some(0));
        assert_eq!(slice_at(1.0, 1.0, 8), Some(1));
        assert_eq!(slice_at(1.0, 0.0, 8), Some(2));
        assert_eq!(slice_at(0.0, -1.0, 8), Some(4));
        assert_eq!(slice_at(-1.0, 0.0, 8), Some(6));
        assert_eq!(slice_at(-1.0, 1.0, 8), Some(7));
        assert_eq!(slice_at(1.0, 0.0, 4), Some(1));
        assert_eq!(slice_at(-0.01, 1.0, 4), Some(0), "just left of up is still slice 0");
        // boundaries: 22.5 degrees splits 0 and 1 on eight slices
        let a = 22.0f32.to_radians();
        assert_eq!(slice_at(a.sin(), a.cos(), 8), Some(0));
        let a = 23.0f32.to_radians();
        assert_eq!(slice_at(a.sin(), a.cos(), 8), Some(1));
        assert_eq!(slice_at(0.3, -0.9, 1), Some(0));
        assert_eq!(slice_at(1.0, 0.0, 3), Some(1));
        assert_eq!(slice_at(-1.0, 0.0, 3), Some(2));
        assert_eq!(slice_at(0.0, 0.0, 8), None);
        assert_eq!(slice_at(1.0, 0.0, 0), None);
        assert_eq!(slice_at(f32::NAN, 1.0, 8), None);
        for n in 1..=PER_PAGE {
            for i in 0..n {
                let (x, y) = slice_dir(i, n);
                assert_eq!(slice_at(x, y, n), Some(i), "centre of {i} of {n}");
            }
        }
    }

    fn pg(n: usize, base: usize) -> Page {
        Page { group: anims::FIRST_CATEGORY, items: (base..base + n).collect(), nth: 0, of: 1 }
    }

    #[test]
    fn hold_pick_release_plays_and_sticky_stick() {
        let p = vec![pg(8, 100)];
        let mut w = Wheel::open(0);
        let held = In { hold: true, ..In::default() };
        assert_eq!(w.step(10, &held, &p), None);
        assert_eq!(w.step(20, &In { stick: (1.0, 0.0), ..held }, &p), None);
        assert_eq!(w.sel, Sel::Slice(2));
        // the stick back at rest keeps the pick
        assert_eq!(w.step(30, &In { stick: (0.1, 0.0), ..held }, &p), None);
        assert_eq!(w.sel, Sel::Slice(2));
        assert_eq!(w.step(40, &In::default(), &p), Some(Outcome::Play(102)), "a quick release after a pick plays");
    }

    #[test]
    fn tap_latches_then_accept_or_cancel() {
        let p = vec![pg(4, 0)];
        let mut w = Wheel::open(1000);
        assert_eq!(w.step(1000 + TAP_MS - 1, &In::default(), &p), None);
        assert!(w.latched);
        assert_eq!(w.step(1500, &In { stick: (0.0, -1.0), ..In::default() }, &p), None, "latched: still open");
        assert_eq!(w.step(1600, &In { accept: true, ..In::default() }, &p), Some(Outcome::Play(2)));
        let mut w = Wheel::open(0);
        w.step(10, &In::default(), &p);
        assert_eq!(w.step(5000, &In { cancel: true, ..In::default() }, &p), Some(Outcome::Cancel));
    }

    #[test]
    fn long_hold_release_at_centre_stops_and_buttons() {
        let p = vec![pg(3, 0)];
        let mut w = Wheel::open(0);
        assert_eq!(w.step(TAP_MS + 1, &In::default(), &p), Some(Outcome::Stop), "held long, nothing picked: the centre (Stop)");
        let mut w = Wheel::open(0);
        assert_eq!(w.step(5, &In { hold: true, stop: true, stick: (1.0, 0.0), ..In::default() }, &p), Some(Outcome::Stop));
        let mut w = Wheel::open(0);
        assert_eq!(w.step(5, &In { hold: true, cancel: true, accept: true, ..In::default() }, &p), Some(Outcome::Cancel), "cancel wins");
        let mut w = Wheel::open(0);
        assert_eq!(w.step(5, &In { hold: true, accept: true, ..In::default() }, &p), Some(Outcome::Stop), "A on the centre stops");
        // no pages at all: only Stop and Cancel
        let mut w = Wheel::open(0);
        assert_eq!(w.step(5, &In { hold: true, stick: (1.0, 0.0), next: true, ..In::default() }, &[]), None);
        assert_eq!(w.sel, Sel::Stop);
        assert_eq!(w.step(TAP_MS + 1, &In::default(), &[]), Some(Outcome::Stop));
    }

    #[test]
    fn paging_wraps_and_resets_the_pick() {
        let p = vec![pg(8, 0), pg(8, 8), pg(2, 16)];
        let mut w = Wheel::open(0);
        let held = In { hold: true, ..In::default() };
        w.step(1, &In { stick: (0.0, 1.0), ..held }, &p);
        assert_eq!(w.sel, Sel::Slice(0));
        w.step(2, &In { next: true, ..held }, &p);
        assert_eq!((w.page, w.sel), (1, Sel::Stop));
        w.step(3, &In { prev: true, ..held }, &p);
        w.step(4, &In { prev: true, ..held }, &p);
        assert_eq!(w.page, 2, "wraps backwards");
        // two slices on this page: right is slice 1 (the bottom half belongs to slice 1 too)
        w.step(5, &In { stick: (0.9, -0.3), ..held }, &p);
        assert_eq!(w.step(6, &In { accept: true, ..held }, &p), Some(Outcome::Play(17)));
        // a pick past the page's slices cannot happen, but a stale one is a cancel
        let mut w = Wheel { sel: Sel::Slice(5), ..Wheel::open(0) };
        assert_eq!(w.step(1, &In { accept: true, hold: true, ..In::default() }, &[pg(2, 0)]), Some(Outcome::Cancel));
    }

    #[test]
    fn mouse_moves_a_clamped_pointer_with_a_stop_centre() {
        let p = vec![pg(8, 0)];
        let mut w = Wheel::open(0);
        let held = In { hold: true, ..In::default() };
        w.step(1, &In { mouse: (30, 0), ..held }, &p);
        assert_eq!(w.sel, Sel::Stop, "inside the centre");
        w.step(2, &In { mouse: (500, 0), ..held }, &p);
        assert_eq!(w.sel, Sel::Slice(2));
        assert!((w.pointer.0 - MOUSE_RADIUS).abs() < 0.01, "clamped: {:?}", w.pointer);
        // raw y is down: moving the mouse up goes to slice 0 after coming back through the clamp
        w.step(3, &In { mouse: (-MOUSE_RADIUS as i32, -400), ..held }, &p);
        assert_eq!(w.sel, Sel::Slice(0));
        w.step(4, &In { mouse: (0, MOUSE_RADIUS as i32), ..held }, &p);
        assert_eq!(w.sel, Sel::Stop, "back to the centre");
        assert_eq!(w.step(5, &In { accept: true, ..held }, &p), Some(Outcome::Stop));
    }

    fn clear() -> Checks {
        let f = Some(false);
        Checks {
            in_vehicle: f,
            on_foot: Some(true),
            cutscene: f,
            faded_out: f,
            switching: f,
            dead: f,
            ragdoll: f,
            falling: f,
            in_air: f,
            in_water: f,
            swimming: f,
            climbing: f,
            jumping: f,
            in_combat: f,
            melee: f,
            shooting: f,
            aiming: f,
            free_aiming: f,
            model_busy: false,
        }
    }

    #[test]
    fn refusal_rules() {
        assert_eq!(refusal(&clear()), None);
        assert_eq!(refusal(&Checks { in_vehicle: Some(true), ..clear() }), Some("in_vehicle"));
        assert_eq!(refusal(&Checks { on_foot: Some(false), ..clear() }), Some("not_on_foot"));
        assert_eq!(refusal(&Checks { cutscene: Some(true), ..clear() }), Some("cutscene"));
        assert_eq!(refusal(&Checks { ragdoll: Some(true), ..clear() }), Some("ragdoll"));
        assert_eq!(refusal(&Checks { falling: Some(true), ..clear() }), Some("falling"));
        assert_eq!(refusal(&Checks { in_water: Some(true), ..clear() }), Some("in_water"));
        assert_eq!(refusal(&Checks { swimming: Some(true), ..clear() }), Some("swimming"));
        for c in [
            Checks { in_combat: Some(true), ..clear() },
            Checks { melee: Some(true), ..clear() },
            Checks { shooting: Some(true), ..clear() },
            Checks { aiming: Some(true), ..clear() },
            Checks { free_aiming: Some(true), ..clear() },
        ] {
            assert_eq!(refusal(&c), Some("in_combat"));
        }
        assert_eq!(refusal(&Checks { model_busy: true, in_vehicle: Some(true), ..clear() }), Some("model_change_busy"));
        // an unread check refuses (never guessed)
        assert_eq!(refusal(&Checks::default()), Some("vehicle_unread"));
        assert_eq!(refusal(&Checks { in_combat: None, ..clear() }), Some("combat_unread"));
        assert_eq!(refusal(&Checks { in_vehicle: Some(true), cutscene: Some(true), ..clear() }), Some("in_vehicle"), "first reason wins");
        assert_eq!(refusal_text("in_vehicle"), "Not in a vehicle");
        assert_eq!(refusal_text("combat_unread"), "Not now: the game state could not be read");
    }

    #[test]
    fn stop_reason_adds_speed() {
        assert_eq!(stop_reason(&clear(), Some(0.3)), None);
        assert_eq!(stop_reason(&clear(), None), None, "an unread speed alone does not stop");
        assert_eq!(stop_reason(&clear(), Some(MOVE_SPEED + 0.1)), Some("moving"));
        assert_eq!(stop_reason(&clear(), Some(f32::NAN)), None);
        assert_eq!(stop_reason(&Checks { in_water: Some(true), ..clear() }, Some(0.0)), Some("in_water"));
    }

    #[test]
    fn move_watch_arms_at_rest_then_stops_on_move() {
        assert!(!move_input((0.2, 0.1), false));
        assert!(move_input((0.0, -0.5), false));
        assert!(move_input((0.0, 0.0), true));
        let mut m = MoveWatch::default();
        assert!(!m.step(true), "still on the stick that picked: not yet");
        assert!(!m.step(true));
        assert!(!m.step(false), "at rest: armed");
        assert!(!m.step(false));
        assert!(m.step(true), "moved: stop");
        m.reset();
        assert!(!m.step(true));
    }

    #[test]
    fn config_mode_wins_over_on_and_refuses_unknown() {
        assert_eq!(Config::parse("anim_wheel_mode = game_wheel").0.mode, Mode::GameWheel);
        assert_eq!(Config::parse("anim_wheel_mode = Game-Wheel").0.mode, Mode::GameWheel);
        assert_eq!(Config::parse("anim_wheel = on\nanim_wheel_mode = standalone").0.mode, Mode::Standalone);
        assert_eq!(Config::parse("anim_wheel = on\nanim_wheel_mode = off").0.mode, Mode::Off, "the mode wins");
        assert_eq!(Config::parse("anim_wheel_mode = game_wheel\nanim_wheel = off").0.mode, Mode::GameWheel, "whatever the order");
        let (c, w) = Config::parse("anim_wheel = on\nanim_wheel_mode = sideways");
        assert_eq!((c.mode, w.len()), (Mode::Off, 1), "an unknown mode is off, not a guess");
        assert_eq!(Mode::GameWheel.name(), "game_wheel");
    }

    #[test]
    fn game_wheel_release_on_centre_cancels_and_never_latches() {
        let p = vec![pg(8, 0)];
        let mut w = Wheel::open_game(0);
        assert_eq!(w.step(5, &In::default(), &p), Some(Outcome::Cancel), "a quick release closes; the centre changes nothing");
        let mut w = Wheel::open_game(0);
        let held = In { hold: true, ..In::default() };
        w.step(5, &In { stick: (1.0, 0.0), ..held }, &p);
        assert_eq!(w.step(6, &In::default(), &p), Some(Outcome::Play(2)), "a quick release with a pick plays");
    }

    fn gi(now: u64, lb: bool, rb: bool, shown: Option<bool>) -> GameIn {
        GameIn { now, lb, rb, shown, allowed: true }
    }

    #[test]
    fn tracker_lb_items_rb_weapons_rb_ours_release_plays() {
        let mut t = Tracker::default();
        assert_eq!(t.step(gi(0, true, false, Some(false))), None);
        assert_eq!(t.step(gi(10, true, false, Some(true))), None);
        assert_eq!(t.tab, Tab::Items);
        assert_eq!(t.step(gi(20, true, true, Some(true))), None);
        assert_eq!(t.tab, Tab::Weapons);
        assert_eq!(t.hide_buttons(), 0, "the first RB reaches the game (Items -> Weapons)");
        assert_eq!(t.step(gi(30, true, false, Some(true))), None);
        assert_eq!(t.step(gi(40, true, true, Some(true))), Some(GameEv::Enter));
        assert!(t.ours());
        assert_eq!(t.hide_buttons(), GAME_HIDE);
        assert!(t.hide_buttons() & pad::LB == 0, "LB passes: it holds the game's wheel open");
        assert!(t.hide_axes(40));
        // repeated reads of the same state change nothing
        assert_eq!(t.step(gi(41, true, true, Some(true))), None);
        assert_eq!(t.step(gi(50, true, false, Some(true))), None);
        assert!(t.ours());
        assert_eq!(t.step(gi(60, false, false, Some(true))), Some(GameEv::Release));
        assert!(!t.ours() && t.tab == Tab::Items);
        assert_eq!(t.hide_buttons(), 0);
        assert!(t.hide_axes(60 + GAME_QUIET_MS - 1), "a stick still leaning must not pick in the game's wheel");
        assert!(!t.hide_axes(60 + GAME_QUIET_MS));
        // a new hold starts on Items again
        t.step(gi(1000, true, false, Some(true)));
        assert_eq!(t.tab, Tab::Items);
    }

    #[test]
    fn tracker_rb_on_ours_goes_to_items_and_reaches_the_game() {
        let mut t = Tracker::default();
        for (n, rb) in [(0, false), (1, true), (2, false), (3, true)] {
            t.step(gi(n, true, rb, Some(true)));
        }
        assert!(t.ours());
        assert_eq!(t.hide_buttons() & pad::RB, pad::RB, "the press that showed our page is the game's no more");
        t.step(gi(4, true, false, Some(true)));
        assert_eq!(t.step(gi(5, true, true, Some(true))), Some(GameEv::Leave));
        assert_eq!(t.tab, Tab::Items);
        assert_eq!(t.hide_buttons(), 0, "this RB reaches the game: Weapons -> Items there too");
        assert!(t.hide_axes(5));
        // round again
        t.step(gi(6, true, false, Some(true)));
        t.step(gi(7, true, true, Some(true)));
        assert_eq!(t.tab, Tab::Weapons);
        t.step(gi(8, true, false, Some(true)));
        assert_eq!(t.step(gi(9, true, true, Some(true))), Some(GameEv::Enter));
    }

    #[test]
    fn tracker_taken_rb_stays_hidden_until_let_go() {
        let mut t = Tracker::default();
        for (n, rb) in [(0, false), (1, true), (2, false), (3, true)] {
            t.step(gi(n, true, rb, Some(true)));
        }
        // LB let go first, RB still held: the game must not see RB go down late
        assert_eq!(t.step(gi(4, false, true, Some(true))), Some(GameEv::Release));
        assert_eq!(t.hide_buttons(), pad::RB);
        t.step(gi(5, false, false, Some(false)));
        assert_eq!(t.hide_buttons(), 0);
    }

    #[test]
    fn tracker_game_wheel_closed_or_not_shown_or_vehicle() {
        // the game closes its wheel under our page
        let mut t = Tracker::default();
        for (n, rb) in [(0, false), (1, true), (2, false), (3, true)] {
            t.step(gi(n, true, rb, Some(true)));
        }
        assert_eq!(t.step(gi(4, true, true, Some(false))), Some(GameEv::Lost));
        assert!(!t.ours());
        assert_eq!(t.step(gi(5, true, false, Some(true))), None);
        assert_eq!(t.step(gi(6, true, true, Some(true))), None, "no longer tracked this hold");
        assert_eq!(t.step(gi(7, false, false, Some(false))), None, "nothing to play");
        // the game's wheel not showing (yet, or at all): RB is not counted
        let mut t = Tracker::default();
        t.step(gi(0, true, false, Some(false)));
        t.step(gi(1, true, true, Some(false)));
        assert_eq!(t.tab, Tab::Items);
        // unreadable: the pad alone decides
        let mut t = Tracker::default();
        for (n, rb) in [(0, false), (1, true), (2, false)] {
            t.step(gi(n, true, rb, None));
        }
        assert_eq!(t.step(gi(3, true, true, None)), Some(GameEv::Enter));
        // in a vehicle (a vehicle tab follows Weapons): never ours
        let mut t = Tracker::default();
        for (n, rb) in [(0, false), (1, true), (2, false), (3, true), (4, false), (5, true)] {
            assert_eq!(t.step(GameIn { allowed: false, ..gi(n, true, rb, Some(true)) }), None);
            assert_eq!(t.hide_buttons(), 0);
        }
        // RB without LB is nothing of ours
        let mut t = Tracker::default();
        assert_eq!(t.step(gi(0, false, true, Some(false))), None);
        assert_eq!(t.hide_buttons(), 0);
    }

    #[test]
    fn pad_merge_keeps_each_source_and_drops_stale_ones() {
        let mut m = PadMerge::default();
        let lbrb = pad::LB | pad::RB;
        assert_eq!(m.set(0x100, pad::RB, pad::RB, 0), pad::RB);
        // another pad reads RB up: the first pad's RB still counts (no flicker)
        assert_eq!(m.set(0x200, pad::RB, 0, 1), pad::RB);
        assert_eq!(m.set(0x200, pad::LB, pad::LB, 2), lbrb);
        assert_eq!(m.set(0x100, pad::RB, 0, 3), pad::LB);
        // bits outside the mask are kept per source
        assert_eq!(m.set(0x200, pad::RB, pad::RB, 4), lbrb);
        assert_eq!(m.get(4 + PAD_STALE_MS), 0, "a source not read for a second no longer counts");
        // more sources than slots: the oldest goes
        let mut m = PadMerge::default();
        for s in 1..=5usize {
            m.set(s, pad::LB, pad::LB, s as u64);
        }
        assert_eq!(m.get(5), pad::LB);
        assert!(!m.src.iter().any(|s| s.0 == 1));
    }

    #[test]
    fn hold_tap_y() {
        let mut y = HoldTap::default();
        assert_eq!(y.step(0, true), None);
        assert_eq!(y.step(HOLD_MS - 1, true), None);
        assert_eq!(y.step(HOLD_MS - 1, false), Some(Press::Tap));
        assert_eq!(y.step(1000, true), None);
        assert_eq!(y.step(1000 + HOLD_MS, true), Some(Press::Hold));
        assert_eq!(y.step(1000 + HOLD_MS + 50, true), None, "once");
        assert_eq!(y.step(3000, false), None, "a hold's release is not a tap");
        y.step(4000, true);
        y.clear();
        assert_eq!(y.step(4100, false), None);
    }
}
