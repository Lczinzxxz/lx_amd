//! Pure logic of the world freeze (findings/CV-world-freeze.md); the game side is `world_freeze.rs`. Std only,
//! host-tested by `card-capture-pure/` (`cargo +1.98.1 test --offline`).
//!
//! * `Config`: `world_freeze = off|capture|menu` (default off, owner 12-11 run 37: the menu freeze stuck after close and stopped animations; "turn off time freeze entirely for now"; Modmee freezes only the preview ped), `world_freeze_time_scale` (default 0.05, kept in
//!   0.05..=1.0: VISE luau-cookbook.md "Critical title 1.0.2.1 Pitfalls": SET_TIME_SCALE(0.0) triggers
//!   g_TimeScaleLocked, never pass 0.0), `hold_exposure = on|off` (default off, UNVERIFIED).
//! * `wanted`: whether the world is held now.
//! * `restore_scale`: the time scale to put back.
//! * `joaat`: the timecycle variable names' hash (VISE `vise.joaat`, case-insensitive Jenkins one-at-a-time).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Off,
    /// While the card capture is actively capturing.
    Capture,
    /// The whole time the menu is open (and while capturing).
    Menu,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Config {
    pub mode: Mode,
    pub time_scale: f32,
    pub hold_exposure: bool,
}

pub const MIN_SCALE: f32 = 0.05;
pub const DEFAULT_SCALE: f32 = 0.05;

impl Default for Config {
    fn default() -> Config {
        Config { mode: Mode::Off, time_scale: DEFAULT_SCALE, hold_exposure: false }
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

impl Config {
    /// Reads the three keys from villain-wear-render.txt. Returns warnings.
    pub fn parse(text: &str) -> (Config, Vec<String>) {
        let mut c = Config::default();
        let mut w = Vec::new();
        if let Some(v) = value(text, "world_freeze") {
            match v.to_ascii_lowercase().as_str() {
                "off" => c.mode = Mode::Off,
                "capture" => c.mode = Mode::Capture,
                "menu" => c.mode = Mode::Menu,
                _ => w.push(format!("world_freeze = {v:?}: off, capture or menu; menu used")),
            }
        }
        if let Some(v) = value(text, "world_freeze_time_scale") {
            match v.parse::<f32>() {
                Ok(s) if s.is_finite() && (MIN_SCALE..=1.0).contains(&s) => c.time_scale = s,
                Ok(s) if s.is_finite() && (0.0..=1.0).contains(&s) => {
                    w.push(format!("world_freeze_time_scale = {v}: below {MIN_SCALE} locks the game's time scale (VISE); {MIN_SCALE} used"));
                    c.time_scale = MIN_SCALE;
                }
                _ => w.push(format!("world_freeze_time_scale = {v:?}: {MIN_SCALE} to 1.0; {DEFAULT_SCALE} used")),
            }
        }
        if let Some(v) = value(text, "hold_exposure") {
            match v.to_ascii_lowercase().as_str() {
                "on" => c.hold_exposure = true,
                "off" => {}
                _ => w.push(format!("hold_exposure = {v:?}: on or off; off used")),
            }
        }
        (c, w)
    }
}

/// Whether the world is held now. `capturing`: the card capture runs (menu open, owner idle, something to capture).
/// `anim`: an animation preview is selected on the copy. In `menu` mode the hold is let go while one is (the slowed
/// time scale would play it at 5% speed) unless the capture runs.
pub fn wanted(mode: Mode, menu_open: bool, capturing: bool, anim: bool) -> bool {
    match mode {
        Mode::Off => false,
        Mode::Capture => menu_open && capturing,
        Mode::Menu => menu_open && (capturing || !anim),
    }
}

/// The time scale held while the world is held: the configured one, or the capture's slow scale for a view that needs
/// it (`card_capture_logic::needs_slow`), whichever is lower (never below `MIN_SCALE`).
pub fn held_scale(cfg: f32, slow: Option<f32>) -> f32 {
    slow.map_or(cfg, |s| s.min(cfg)).max(MIN_SCALE)
}

/// Whether the held scale has to be written this tick: the live scale (`_GET_SCRIPT_TIME_SCALE`) is not the wanted one.
/// An unreadable scale is written (the hold is the point; Kerosene world.cpp:421-424 holds it blind every frame).
pub fn scale_needs_write(live: Option<f32>, want: f32) -> bool {
    live.is_none_or(|v| !v.is_finite() || (v - want).abs() > 0.001)
}

/// The time scale to put back: always 1.0 (normal speed). The `_GET_SCRIPT_TIME_SCALE` read is logged only: owner run 37
/// (12-11) read 0.10 at the first menu open before anything had slowed the game, and putting that back left the world at
/// 10 % speed after the menu closed (player could not move). The read does not reliably give the game's own scale.
pub fn restore_scale(_saved: Option<f32>) -> f32 {
    1.0
}

/// Case-insensitive ASCII Jenkins one-at-a-time (VISE natives-abi-1.1.md: `joaat("player") == 0x6F0783F5`).
pub fn joaat(s: &str) -> u32 {
    let mut h: u32 = 0;
    for b in s.bytes() {
        h = h.wrapping_add(u32::from(b.to_ascii_lowercase()));
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

#[cfg(test)]
mod tests {
    #[test]
    fn scale_written_only_when_it_differs() {
        use super::scale_needs_write as w;
        assert!(!w(Some(0.05), 0.05));
        assert!(!w(Some(0.0504), 0.05));
        assert!(w(Some(1.0), 0.05));
        assert!(w(None, 0.05));
        assert!(w(Some(f32::NAN), 0.05));
    }

    use super::*;

    #[test]
    fn slow_scale_applies_only_when_asked_and_never_raises_the_scale() {
        assert_eq!(held_scale(1.0, None), 1.0);
        assert_eq!(held_scale(1.0, Some(0.2)), 0.2);
        assert_eq!(held_scale(0.05, Some(0.2)), 0.05);
        assert_eq!(held_scale(1.0, Some(0.0)), MIN_SCALE);
    }

    #[test]
    fn config_defaults_and_keys() {
        assert_eq!(Config::parse("").0, Config::default());
        assert_eq!(Config::default().mode, Mode::Off);
        let (c, w) = Config::parse("world_freeze = Menu\nworld_freeze_time_scale = 0.2\nhold_exposure = on # x\n");
        assert_eq!((c, w.len()), (Config { mode: Mode::Menu, time_scale: 0.2, hold_exposure: true }, 0));
        let (c, w) = Config::parse("world_freeze = off\nworld_freeze_time_scale = 0\n");
        assert_eq!((c.mode, c.time_scale, w.len()), (Mode::Off, MIN_SCALE, 1));
        let (c, w) = Config::parse("world_freeze = yes\nworld_freeze_time_scale = fast\nhold_exposure = 2\n");
        assert_eq!((c, w.len()), (Config::default(), 3));
    }

    #[test]
    fn wanted_by_mode() {
        for (open, cap) in [(false, false), (false, true), (true, false), (true, true)] {
            for anim in [false, true] {
                assert!(!wanted(Mode::Off, open, cap, anim));
                assert_eq!(wanted(Mode::Capture, open, cap, anim), open && cap);
            }
            assert_eq!(wanted(Mode::Menu, open, cap, false), open);
        }
        // An animation preview plays at full speed: the menu hold lets go, except while the capture runs.
        assert!(!wanted(Mode::Menu, true, false, true));
        assert!(wanted(Mode::Menu, true, true, true));
    }

    #[test]
    fn restore_scale_falls_back_to_one() {
        assert_eq!(restore_scale(Some(1.0)), 1.0);
        assert_eq!(restore_scale(Some(0.35)), 1.0);
        assert_eq!(restore_scale(Some(0.10)), 1.0);
        assert_eq!(restore_scale(None), 1.0);
        assert_eq!(restore_scale(Some(f32::NAN)), 1.0);
        assert_eq!(restore_scale(Some(0.0)), 1.0);
    }

    #[test]
    fn joaat_matches_vise() {
        assert_eq!(joaat("player"), 0x6F07_83F5);
        assert_eq!(joaat("PLAYER"), 0x6F07_83F5);
        assert_eq!(joaat("chassis"), 0xD418_625E);
    }
}
