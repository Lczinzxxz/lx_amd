//! Minimap zoom override: the radar zoomed out via `HUD::SET_RADAR_ZOOM_TO_DISTANCE`
//! (`0xF55FE44ED5868091`, `void(float)`, verified in `natives.1.0.2.1.json` RVA `0x044C27D0`).
//!
//! The title keeps the zoom: the native's setter (0x022DE0E0) sets bit 0x02 of [manager+0x452] and the distance at
//! [manager+0x45C], and the only code that clears them is `MAP::_RESET_MAP_ZOOM` (0x753BCCE42C0D4080, -> 0x022DE100),
//! a script's call (bytes, 12-20). So it is put on once and read back from memory, never written again on a timer: put
//! on when nothing holds it, and a zoom a mission or scene puts on after ours is left alone until a save-load or a
//! cutscene ends (as Modmee's walking style treats a mission's walk).
//!
//! Config in `villain-wear-render.txt`:
//!   `minimap_zoom = on` (default 250 m), `minimap_zoom = off`, or `minimap_zoom = <meters>` (50..=1500).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering::Relaxed};

use crate::probe_logic::config_value;
use crate::vise_link::invoke;

pub const KEY: &str = "minimap_zoom";
pub const DEFAULT_DIST: f32 = 250.0;
const MIN_DIST: f32 = 50.0;
const MAX_DIST: f32 = 1500.0;
/// The radar manager: [RVA_MANAGER] (the getter 0x0178A960 is `mov rax, [rip+0x5D718F9]; ret`).
const RVA_MANAGER_GETTER: usize = 0x0178_A960;
const MANAGER_GETTER_BYTES: [u8; 8] = [0x48, 0x8b, 0x05, 0xf9, 0x18, 0xd7, 0x05, 0xc3];
const RVA_MANAGER: usize = 0x074F_C260;
/// The setter's bytes prove the two fields below.
const RVA_ZOOM_SETTER: usize = 0x022D_E0E0;
const ZOOM_SETTER_BYTES: [u8; 25] = [
    0x8a, 0x81, 0x52, 0x04, 0x00, 0x00, 0x24, 0xf9, 0x0c, 0x02, 0x88, 0x81, 0x52, 0x04, 0x00, 0x00, 0xc5, 0xfa, 0x11, 0x89, 0x5c, 0x04, 0x00, 0x00, 0xc3,
];
const OFF_FLAGS: usize = 0x452;
const FLAG_DISTANCE: u8 = 0x02;
const OFF_DISTANCE: usize = 0x45C;

/// `HUD::SET_RADAR_ZOOM_TO_DISTANCE(float dist)`
const SET_RADAR_ZOOM_TO_DISTANCE: u64 = 0xF55FE44ED5868091;

/// Target zoom distance bits (`0` = disabled).
static DIST_BITS: AtomicU32 = AtomicU32::new(DEFAULT_DIST.to_bits());
/// What the radar holds: see `Held`.
static STATE: AtomicU8 = AtomicU8::new(Held::Nothing as u8);
/// The fields can be read: 0 not checked, 1 yes, 2 no (then ours goes on once at each event, never read back).
static READABLE: AtomicU8 = AtomicU8::new(0);
static WAS_LOADING: AtomicBool = AtomicBool::new(false);
static WAS_CUT: AtomicBool = AtomicBool::new(false);
static SAID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum Held {
    /// Nothing of ours on: put it on.
    Nothing = 0,
    /// Ours is on.
    Ours = 1,
    /// Another zoom came after ours (or it was reset): left alone until an event.
    Left = 2,
}

/// The step, pure: `seen` is the radar's zoom read back (None: not readable), `event` a save-load or cutscene ended.
fn step(held: Held, seen: Option<Option<f32>>, ours: f32, event: bool) -> (Held, bool) {
    let held = if event && held == Held::Left { Held::Nothing } else { held };
    match (held, seen) {
        // not readable: on once per event
        (Held::Nothing, None) => (Held::Ours, true),
        (Held::Ours, None) => (if event { Held::Nothing } else { Held::Ours }, false),
        (_, Some(Some(d))) if d == ours => (Held::Ours, false),
        (Held::Nothing, Some(_)) => (Held::Ours, true),
        (Held::Ours, Some(_)) => (Held::Left, false),
        (Held::Left, _) => (Held::Left, false),
    }
}

/// The radar's distance zoom as the title holds it: Some(d) when a distance is set, None when none is.
fn read_zoom(base: usize) -> Option<Option<f32>> {
    if READABLE.load(Relaxed) == 0 {
        let mut g = [0u8; 8];
        let mut z = [0u8; 25];
        let ok = crate::mem::bytes(base + RVA_MANAGER_GETTER, &mut g)
            && g == MANAGER_GETTER_BYTES
            && crate::mem::bytes(base + RVA_ZOOM_SETTER, &mut z)
            && z == ZOOM_SETTER_BYTES;
        READABLE.store(if ok { 1 } else { 2 }, Relaxed);
        if !ok {
            crate::log("minimap_zoom: the radar code is not what this build expects; the zoom goes on at loads and cutscene ends without reading it back");
        }
    }
    if READABLE.load(Relaxed) != 1 {
        return None;
    }
    let m = crate::preview_copy::rd(base + RVA_MANAGER)?;
    let flags = crate::mem::u8(m + OFF_FLAGS)?;
    let d = f32::from_bits(crate::mem::u32(m + OFF_DISTANCE)?);
    Some((flags & FLAG_DISTANCE != 0).then_some(d))
}

/// Parses `minimap_zoom = off | on | <meters>`. Returns `Some(dist)` when enabled, `None` when off.
pub fn parse_config(text: &str) -> (Option<f32>, Option<String>) {
    match config_value(text, KEY).map(|v| v.trim().to_ascii_lowercase()) {
        None => (Some(DEFAULT_DIST), None),
        Some(v) if v.is_empty() || v == "on" || v == "true" || v == "yes" => (Some(DEFAULT_DIST), None),
        Some(v) if v == "off" || v == "false" || v == "0" || v == "no" => (None, None),
        Some(v) => match v.parse::<f32>() {
            Ok(f) if f.is_finite() && (MIN_DIST..=MAX_DIST).contains(&f) => (Some(f), None),
            _ => (
                Some(DEFAULT_DIST),
                Some(format!("{KEY} = {v}: not off|on|{MIN_DIST:.0}..{MAX_DIST:.0}; using {DEFAULT_DIST:.0}")),
            ),
        },
    }
}

pub fn configure(cfg_text: &str) {
    let (dist, warn) = parse_config(cfg_text);
    if let Some(w) = warn {
        crate::log(&format!("minimap_zoom: {w}"));
    }
    DIST_BITS.store(dist.map_or(0, f32::to_bits), Relaxed);
    match dist {
        Some(d) => crate::log(&format!("minimap_zoom: on ({d:.0} m)")),
        None => crate::log("minimap_zoom: off"),
    }
}

/// Script thread, every tick: memory reads only; the native runs when ours is not on.
pub fn tick() {
    let bits = DIST_BITS.load(Relaxed);
    let base = crate::preview_copy::base();
    if bits == 0 || base == 0 {
        return;
    }
    let loading = crate::script_host::save_loading(base);
    let cut = crate::script_host::cutscene_playing();
    let event = (WAS_LOADING.swap(loading, Relaxed) && !loading) || (WAS_CUT.swap(cut, Relaxed) && !cut);
    if loading {
        return;
    }
    let held = match STATE.load(Relaxed) {
        1 => Held::Ours,
        2 => Held::Left,
        _ => Held::Nothing,
    };
    let seen = read_zoom(base);
    let (next, put) = step(held, seen, f32::from_bits(bits), event);
    if put {
        let _ = crate::guard::guarded(|| invoke(SET_RADAR_ZOOM_TO_DISTANCE, &[u64::from(bits)]));
    }
    if next != held {
        STATE.store(next as u8, Relaxed);
        if SAID.fetch_add(1, Relaxed) < 16 {
            let what = match next {
                Held::Ours => "ours on",
                Held::Left => "another zoom is on (a mission's or a scene's): left alone until a load or a cutscene ends",
                Held::Nothing => "put on again at the event",
            };
            crate::log(&format!("minimap_zoom: {what}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_parsing() {
        assert_eq!(parse_config(""), (Some(DEFAULT_DIST), None));
        assert_eq!(parse_config("minimap_zoom = on\n"), (Some(DEFAULT_DIST), None));
        assert_eq!(parse_config("minimap_zoom = off\n"), (None, None));
        assert_eq!(parse_config("minimap_zoom = 350\n"), (Some(350.0), None));
        let (d, w) = parse_config("minimap_zoom = bogus\n");
        assert_eq!(d, Some(DEFAULT_DIST));
        assert!(w.is_some());
        let (d, w) = parse_config("minimap_zoom = 5\n");
        assert_eq!(d, Some(DEFAULT_DIST));
        assert!(w.is_some());
    }

    #[test]
    fn the_zoom_goes_on_once_and_a_missions_zoom_is_left_until_an_event() {
        let ours = 250.0;
        assert_eq!(step(Held::Nothing, Some(None), ours, false), (Held::Ours, true), "nothing held: on");
        assert_eq!(step(Held::Ours, Some(Some(ours)), ours, false), (Held::Ours, false), "still ours: no write");
        assert_eq!(step(Held::Ours, Some(Some(80.0)), ours, false), (Held::Left, false), "a mission's zoom: left");
        assert_eq!(step(Held::Ours, Some(None), ours, false), (Held::Left, false), "reset by a script: left");
        assert_eq!(step(Held::Left, Some(Some(80.0)), ours, false), (Held::Left, false));
        assert_eq!(step(Held::Left, Some(None), ours, true), (Held::Ours, true), "a load or cutscene ended: on again");
        assert_eq!(step(Held::Nothing, None, ours, false), (Held::Ours, true), "unreadable: on once");
        assert_eq!(step(Held::Ours, None, ours, false), (Held::Ours, false), "unreadable: never on a timer");
        assert_eq!(step(Held::Ours, None, ours, true), (Held::Nothing, false), "unreadable: again at the next tick after an event");
    }
}
