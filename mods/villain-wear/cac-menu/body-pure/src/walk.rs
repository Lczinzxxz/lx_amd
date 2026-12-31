//! Walking style, the pure part: the styles the game lists, the pick, the per-character file and the state the Body tab
//! and the game side share. The game side (reading the game's table, the native calls) is `walk_style.rs` in the DLL.
//!
//! Ported from Modmee 0.41.1 walkstyle.inc (KLVS, Z-ROX), GPL-3.0-or-later: a walking style is one of the game's speed
//! sets (CPedSpeedData, listed by name hash in the game's own table), set on the played character with
//! `_SET_PED_WALK_STYLE` and taken off with `_CLEAR_PED_WALK_STYLE`. The pick 0 is the character's own walk.

use std::sync::{Mutex, MutexGuard};

pub struct WalkShared {
    pub enabled: bool,
    /// The game's table was read and a character is in the editor.
    pub ready: bool,
    /// The game's walking styles (name hashes), in the game's order.
    pub styles: Vec<u32>,
    /// The pick: a hash from `styles`, 0 = the character's own walk.
    pub pick: u32,
    pub rev: u64,
    pub loaded_rev: u64,
    /// Gait of the preview character: 0 own, 1 walk, 2 run, 3 sprint (the locked move blend ratio; not saved).
    pub gait: u8,
}

static WALK: Mutex<WalkShared> = Mutex::new(WalkShared { enabled: false, ready: false, styles: Vec::new(), pick: 0, rev: 0, loaded_rev: 0, gait: 0 });

pub fn lock() -> MutexGuard<'static, WalkShared> {
    WALK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The pick one step from `pick` (`dir` +1 / -1): own, then the styles in order; stays at either end. A pick the table
/// does not hold counts as own.
pub fn step(styles: &[u32], pick: u32, dir: i32) -> u32 {
    let at = styles.iter().position(|s| *s == pick).map_or(-1, |i| i as i64);
    let to = (at + i64::from(dir.signum())).clamp(-1, styles.len() as i64 - 1);
    usize::try_from(to).ok().map_or(0, |i| styles[i])
}

/// What the row shows: "Own" or "Style 12 of 87".
pub fn label(styles: &[u32], pick: u32) -> String {
    match styles.iter().position(|s| *s == pick) {
        Some(i) if pick != 0 => format!("Style {} of {}", i + 1, styles.len()),
        _ => "Own".to_string(),
    }
}

pub fn file_name(model: u64) -> String {
    format!("villain-wear-walk-{model:016x}.txt")
}

/// `walk <hash8>` (the line is left out for the own walk).
pub fn to_text(pick: u32) -> String {
    let mut s = String::from("# Villain Wear walking style (method: Modmee, KLVS and Z-ROX)\n");
    if pick != 0 {
        s.push_str(&format!("walk {pick:08x}\n"));
    }
    s
}

/// The pick of a file and how many lines were refused.
pub fn from_text(text: &str) -> (u32, usize) {
    let (mut pick, mut bad) = (0, 0);
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let p: Vec<&str> = line.split_whitespace().collect();
        match p.as_slice() {
            ["walk", h] if h.len() <= 8 => match u32::from_str_radix(h, 16) {
                Ok(h) => pick = h,
                Err(_) => bad += 1,
            },
            _ => bad += 1,
        }
    }
    (pick, bad)
}

/// Parses `walk_style = on|off` (default on).
pub fn parse_config(text: &str) -> bool {
    let mut on = true;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("");
        if let Some((k, v)) = line.split_once('=') {
            if k.trim().eq_ignore_ascii_case("walk_style") {
                on = !matches!(v.trim().to_ascii_lowercase().as_str(), "off" | "0" | "no" | "false");
            }
        }
    }
    on
}

/// UI: one step along the styles. False when the feature is not live.
pub fn ui_step(dir: i32) -> bool {
    let mut g = lock();
    if !(g.enabled && g.ready) {
        return false;
    }
    let to = step(&g.styles, g.pick, dir);
    if to == g.pick {
        return false;
    }
    g.pick = to;
    g.rev += 1;
    true
}

/// The most the gait slider goes to (0 own, 1 walk, 2 run, 3 sprint).
pub const GAIT_MAX: u8 = 3;

/// The move blend ratio the game takes for a gait (`SET_PED_DESIRED_MOVE_BLEND_RATIO`: 1 walk, 2 run, 3 sprint), None
/// for own (the lock is cleared).
pub fn gait_blend(gait: u8) -> Option<f32> {
    (1..=GAIT_MAX).contains(&gait).then(|| f32::from(gait))
}

/// What the gait row shows.
pub fn gait_label(gait: u8) -> &'static str {
    match gait {
        1 => "Walk",
        2 => "Run",
        3 => "Sprint",
        _ => "Own",
    }
}

/// UI: the gait of the preview character (a value off the slider is rounded and kept in range).
pub fn ui_gait(v: f32) -> bool {
    let mut g = lock();
    if !g.enabled || !v.is_finite() {
        return false;
    }
    let to = v.round().clamp(0.0, f32::from(GAIT_MAX)) as u8;
    if to == g.gait {
        return false;
    }
    g.gait = to;
    true
}

/// UI: back to the character's own walk.
pub fn ui_own() -> bool {
    let mut g = lock();
    if !g.enabled || g.pick == 0 {
        return false;
    }
    g.pick = 0;
    g.rev += 1;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_runs_own_then_styles_and_stops_at_the_ends() {
        let s = [0xAAAA_0001, 0xBBBB_0002, 0xCCCC_0003];
        assert_eq!(step(&s, 0, -1), 0);
        assert_eq!(step(&s, 0, 1), s[0]);
        assert_eq!(step(&s, s[0], 1), s[1]);
        assert_eq!(step(&s, s[1], -1), s[0]);
        assert_eq!(step(&s, s[0], -1), 0);
        assert_eq!(step(&s, s[2], 1), s[2]);
        assert_eq!(step(&s, 0x1234, 1), s[0], "a pick the table lacks counts as own");
        assert_eq!(step(&[], 0, 1), 0);
    }

    #[test]
    fn gait_maps_to_the_game_blend_and_clamps() {
        assert_eq!(gait_blend(0), None);
        assert_eq!(gait_blend(1), Some(1.0));
        assert_eq!(gait_blend(3), Some(3.0));
        assert_eq!(gait_blend(9), None);
        assert_eq!(gait_label(2), "Run");
        assert_eq!(gait_label(0), "Own");
    }

    #[test]
    fn labels() {
        let s = [7, 8, 9];
        assert_eq!(label(&s, 0), "Own");
        assert_eq!(label(&s, 8), "Style 2 of 3");
        assert_eq!(label(&s, 5), "Own");
    }

    #[test]
    fn file_round_trip_and_bad_lines() {
        assert_eq!(from_text(&to_text(0x1a2b_3c4d)), (0x1a2b_3c4d, 0));
        assert_eq!(from_text(&to_text(0)), (0, 0));
        assert_eq!(from_text("walk zz\nwalk 123456789\nrubbish\n# c\nwalk 00ff # x\n"), (0xff, 3));
    }

    #[test]
    fn config_default_on() {
        assert!(parse_config(""));
        assert!(!parse_config("walk_style = off"));
        assert!(parse_config("walk_style = on # x"));
    }
}
