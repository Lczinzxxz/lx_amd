//! Skin tone, the pure part: the controls, the named presets, the per-character file and the state the Body tab and the
//! game side share. The game side (our preset records, the sorter hook, the rebuild) is `skin_tone.rs` in the DLL.
//!
//! Ported from Modmee skin.inc (KLVS, Z-ROX), GPL-3.0-or-later (Modmee Character Editor 0.38.1): a tone (-100 lighter
//! to 100 darker, the game's melanin shift), a warmth, and three per-zone amounts on top ("Skin match": head, upper body, lower body) for a head and a body that do not share a skin.

#[derive(Clone, Copy, Debug)]
pub struct SkCtl {
    pub key: &'static str,
    pub label: &'static str,
    pub lo: f32,
    pub hi: f32,
    pub def: f32,
}

/// Index 0 tone, 1 warmth, 2..=4 the head, upper body and lower body amounts, 5 wet skin (percent), 6 sweat (percent),
/// 7 match direction (0 both, 1 body to head, 2 head to body), 8 match strength (percent of the amounts, 100 as set).
/// Wet and sweat 0 mean "the title's own": the game side reads what the title had and puts it back at 0.
pub const N: usize = 9;
pub const I_WET: usize = 5;
pub const I_SWEAT: usize = 6;
pub const I_DIR: usize = 7;
pub const I_GAIN: usize = 8;
pub const SK_CTLS: [SkCtl; N] = [
    SkCtl { key: "tone", label: "Skin tone", lo: -100.0, hi: 100.0, def: 0.0 },
    SkCtl { key: "warmth", label: "Warmth", lo: -100.0, hi: 100.0, def: 0.0 },
    SkCtl { key: "head", label: "Head match", lo: -100.0, hi: 100.0, def: 0.0 },
    SkCtl { key: "upper", label: "Upper body match", lo: -100.0, hi: 100.0, def: 0.0 },
    SkCtl { key: "lower", label: "Lower body match", lo: -100.0, hi: 100.0, def: 0.0 },
    SkCtl { key: "wet", label: "Wet skin", lo: 0.0, hi: 100.0, def: 0.0 },
    SkCtl { key: "sweat", label: "Sweat", lo: 0.0, hi: 100.0, def: 0.0 },
    SkCtl { key: "dir", label: "Match direction", lo: 0.0, hi: 2.0, def: 0.0 },
    SkCtl { key: "gain", label: "Match strength", lo: 0.0, hi: 300.0, def: 100.0 },
];

/// The match strength Modmee's `skin_match_gain` caps at, and the cap of one zone amount.
pub const GAIN_MAX: i32 = 300;

/// `skin_match` of Modmee body_presets.inc (1 body to head, 2 head to body), here as the slider's 0 both, 1, 2.
pub fn direction_name(d: i32) -> &'static str {
    match d {
        1 => "body follows head",
        2 => "head follows body",
        _ => "both",
    }
}

/// The text beside a slider.
pub fn value_text(i: usize, v: f32) -> String {
    let n = v.round() as i32;
    match i {
        I_WET | I_SWEAT | I_GAIN => format!("{n} %"),
        I_DIR => direction_name(n).to_string(),
        _ => format!("{n:+}"),
    }
}

/// The text beside wet and sweat: at 0 "Own" and what the title had (`own` percent, -1 not read yet), else `value_text`.
pub fn value_text_own(i: usize, v: f32, own: [i32; 2]) -> String {
    let o = match i {
        I_WET => own[0],
        I_SWEAT => own[1],
        _ => return value_text(i, v),
    };
    if v.round() as i32 != 0 {
        value_text(i, v)
    } else if o > 0 {
        format!("Own ({o} %)")
    } else {
        "Own".to_string()
    }
}

/// What the game side does for one of wet / sweat on a tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    Idle,
    /// Put this amount on the character (0..1 as the title counts wetness).
    Put(f32),
    /// The slider went back to 0: put back what the title had.
    Restore(f32),
}

/// Read-back for wet or sweat: what the title had, read while the slider is at 0 and kept from the moment the slider
/// takes over, so Reset returns that value. The game side feeds `step` the slider percent and the title's reading.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Track {
    pub base: f32,
    pub known: bool,
    pub on: bool,
}

impl Track {
    pub fn step(&mut self, want: i32, read: Option<f32>) -> Act {
        let read = read.filter(|r| r.is_finite());
        if want > 0 {
            if !self.on {
                if let Some(r) = read {
                    self.base = r;
                    self.known = true;
                }
                self.on = true;
            }
            Act::Put(want.clamp(1, 100) as f32 / 100.0)
        } else if self.on {
            self.on = false;
            if self.known { Act::Restore(self.base) } else { Act::Restore(0.0) }
        } else {
            if let Some(r) = read {
                self.base = r;
                self.known = true;
            }
            Act::Idle
        }
    }
    /// The base as a percent for the slider text (-1 unknown).
    pub fn own_pct(&self) -> i32 {
        if self.known { (self.base * 100.0).round().clamp(0.0, 100.0) as i32 } else { -1 }
    }
}

/// A named swatch: its tone and warmth and the colour the chip is drawn with.
#[derive(Clone, Copy, Debug)]
pub struct Preset {
    pub name: &'static str,
    pub tone: i32,
    pub warmth: i32,
    pub rgb: [u8; 3],
}

pub const PRESETS: [Preset; 10] = [
    Preset { name: "Porcelain", tone: -60, warmth: -10, rgb: [0xf3, 0xdc, 0xd2] },
    Preset { name: "Fair", tone: -42, warmth: 0, rgb: [0xec, 0xc9, 0xb4] },
    Preset { name: "Light", tone: -25, warmth: 5, rgb: [0xe0, 0xb5, 0x96] },
    Preset { name: "Beige", tone: -8, warmth: 10, rgb: [0xd4, 0xa2, 0x7e] },
    Preset { name: "Golden", tone: 10, warmth: 30, rgb: [0xc9, 0x93, 0x62] },
    Preset { name: "Olive", tone: 25, warmth: 10, rgb: [0xb0, 0x85, 0x5c] },
    Preset { name: "Tan", tone: 40, warmth: 30, rgb: [0xa1, 0x70, 0x47] },
    Preset { name: "Bronze", tone: 55, warmth: 35, rgb: [0x84, 0x59, 0x37] },
    // owner 12-17: tone 70 + warmth 15 renders darker than tone 85 + warmth 0, so these two were the wrong way round
    Preset { name: "Brown", tone: 85, warmth: 0, rgb: [0x66, 0x42, 0x2d] },
    Preset { name: "Ebony", tone: 70, warmth: 15, rgb: [0x45, 0x2c, 0x20] },
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Values(pub [f32; N]);

impl Default for Values {
    fn default() -> Values {
        Values(std::array::from_fn(|i| SK_CTLS[i].def))
    }
}

impl Values {
    pub fn tone(&self) -> i32 {
        self.0[0].round() as i32
    }
    pub fn warmth(&self) -> i32 {
        self.0[1].round() as i32
    }
    /// The three zone amounts, head first.
    pub fn zones(&self) -> [i32; 3] {
        [self.0[2].round() as i32, self.0[3].round() as i32, self.0[4].round() as i32]
    }
    /// Wet skin, 0 (as the game has it) to 100.
    pub fn wet(&self) -> i32 {
        self.0[I_WET].round() as i32
    }
    /// Sweat, 0 (the title's own) to 100.
    pub fn sweat(&self) -> i32 {
        self.0[I_SWEAT].round() as i32
    }
    /// 0 both zones sets move, 1 the body zones only (body to head), 2 the head only (head to body).
    pub fn direction(&self) -> i32 {
        (self.0[I_DIR].round() as i32).clamp(0, 2)
    }
    /// Match strength in percent (Modmee `skin_match_gain`).
    pub fn gain(&self) -> i32 {
        (self.0[I_GAIN].round() as i32).clamp(0, GAIN_MAX)
    }
    /// The zone amounts the game side gets: the three sliders, the side the direction leaves out set to 0, the rest
    /// scaled by the strength (Modmee `points`: gain/100, each amount capped at 100).
    pub fn effective_zones(&self) -> [i32; 3] {
        let z = self.zones();
        let keep = match self.direction() {
            1 => [false, true, true],
            2 => [true, false, false],
            _ => [true; 3],
        };
        let g = self.gain();
        std::array::from_fn(|i| if keep[i] { (z[i] * g + if z[i] >= 0 { 50 } else { -50 }) / 100 } else { 0 }.clamp(-100, 100))
    }
    /// Nothing asked for: the game's own skin.
    pub fn is_default(&self) -> bool {
        *self == Values::default()
    }
    pub fn set(&mut self, i: usize, v: f32) -> bool {
        let Some(c) = SK_CTLS.get(i) else { return false };
        if !v.is_finite() {
            return false;
        }
        let v = v.clamp(c.lo, c.hi).round();
        let changed = self.0[i] != v;
        self.0[i] = v;
        changed
    }
    /// A named swatch: tone and warmth, the zone amounts stay.
    pub fn set_preset(&mut self, p: usize) -> bool {
        let Some(p) = PRESETS.get(p) else { return false };
        let a = self.set(0, p.tone as f32);
        let b = self.set(1, p.warmth as f32);
        a || b
    }
    /// The swatch the tone and warmth equal, if one.
    pub fn preset_index(&self) -> Option<usize> {
        PRESETS.iter().position(|p| p.tone == self.tone() && p.warmth == self.warmth())
    }
}

pub fn file_name(model: u64) -> String {
    format!("villain-wear-skin-{model:016x}.txt")
}

/// `skin <key> <value>` lines.
pub fn to_text(v: &Values) -> String {
    let mut s = String::from("# Villain Wear skin tone (method: Modmee, KLVS and Z-ROX)\n");
    for (i, c) in SK_CTLS.iter().enumerate() {
        s.push_str(&format!("skin {} {}\n", c.key, v.0[i] as i32));
    }
    s
}

/// The values of a file and how many lines were refused.
pub fn from_text(text: &str) -> (Values, usize) {
    let mut v = Values::default();
    let mut bad = 0;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let p: Vec<&str> = line.split_whitespace().collect();
        let ok = match p.as_slice() {
            ["skin", k, x] => match (SK_CTLS.iter().position(|c| c.key == *k), x.parse::<f32>()) {
                (Some(i), Ok(x)) if x.is_finite() => {
                    v.set(i, x);
                    true
                }
                _ => false,
            },
            _ => false,
        };
        bad += usize::from(!ok);
    }
    (v, bad)
}

/// Parses `skin_tone = on|off` (default on).
pub fn parse_config(text: &str) -> bool {
    let mut on = true;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("");
        if let Some((k, v)) = line.split_once('=') {
            if k.trim().eq_ignore_ascii_case("skin_tone") {
                on = !matches!(v.trim().to_ascii_lowercase().as_str(), "off" | "0" | "no" | "false");
            }
        }
    }
    on
}

pub struct SkinShared {
    pub enabled: bool,
    /// The game side found its routines and a character is in the editor.
    pub ready: bool,
    pub values: Values,
    pub rev: u64,
    pub loaded_rev: u64,
    /// Wet and sweat as the title had them (percent), -1 until the game side has read them (`skin_tone.rs`).
    pub own: [i32; 2],
}

static SKIN: std::sync::Mutex<SkinShared> =
    std::sync::Mutex::new(SkinShared { enabled: false, ready: false, values: Values([0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 100.0]), rev: 0, loaded_rev: 0, own: [-1, -1] });

pub fn lock() -> std::sync::MutexGuard<'static, SkinShared> {
    SKIN.lock().unwrap_or_else(|e| e.into_inner())
}

/// UI: a slider moved.
pub fn ui_set(i: usize, v: f32) -> bool {
    let mut g = lock();
    if !g.enabled {
        return false;
    }
    let ok = g.values.set(i, v);
    if ok {
        g.rev += 1;
    }
    ok
}

/// UI: a swatch picked.
pub fn ui_preset(p: usize) -> bool {
    let mut g = lock();
    if !g.enabled {
        return false;
    }
    let ok = g.values.set_preset(p);
    if ok {
        g.rev += 1;
    }
    ok
}

/// UI: back to the game's own skin.
pub fn ui_reset() -> bool {
    let mut g = lock();
    if !g.enabled || g.values.is_default() {
        return false;
    }
    g.values = Values::default();
    g.rev += 1;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_round_trip_and_bad_lines() {
        let mut v = Values::default();
        v.set(0, 40.0);
        v.set(1, -15.0);
        v.set(3, 12.0);
        let (back, bad) = from_text(&to_text(&v));
        assert_eq!((back, bad), (v, 0));
        let (v2, bad) = from_text("skin tone 500\nskin nope 1\nrubbish\n# c\n");
        assert_eq!(v2.tone(), 100);
        assert_eq!(bad, 2);
    }

    #[test]
    fn presets_set_tone_and_warmth_only() {
        let mut v = Values::default();
        v.set(3, 20.0);
        assert!(v.set_preset(6));
        assert_eq!((v.tone(), v.warmth(), v.zones()), (40, 30, [0, 20, 0]));
        assert_eq!(v.preset_index(), Some(6));
        assert!(!v.set_preset(99));
    }

    #[test]
    fn config_default_on() {
        assert!(parse_config(""));
        assert!(!parse_config("skin_tone = off"));
        assert!(parse_config("skin_tone = on # x"));
    }

    #[test]
    fn presets_are_ordered_light_to_dark() {
        // by the chip colour: warmth darkens too, so tone alone is not the order (owner 12-17: Brown and Ebony)
        let luma = |c: [u8; 3]| 299 * c[0] as u32 + 587 * c[1] as u32 + 114 * c[2] as u32;
        assert!(PRESETS.windows(2).all(|w| luma(w[0].rgb) > luma(w[1].rgb)));
    }

    #[test]
    fn match_direction_and_strength() {
        let mut v = Values::default();
        assert!(v.is_default());
        assert_eq!((v.wet(), v.direction(), v.gain()), (0, 0, 100));
        v.set(2, 20.0);
        v.set(3, -30.0);
        v.set(4, 10.0);
        assert_eq!(v.effective_zones(), [20, -30, 10]);
        v.set(I_DIR, 1.0);
        assert_eq!(v.effective_zones(), [0, -30, 10]);
        v.set(I_DIR, 2.0);
        assert_eq!(v.effective_zones(), [20, 0, 0]);
        v.set(I_DIR, 0.0);
        v.set(I_GAIN, 150.0);
        assert_eq!(v.effective_zones(), [30, -45, 15]);
        v.set(I_GAIN, 300.0);
        assert_eq!(v.effective_zones(), [60, -90, 30]);
        v.set(2, 50.0);
        assert_eq!(v.effective_zones()[0], 100);
        v.set(I_GAIN, 0.0);
        assert_eq!(v.effective_zones(), [0, 0, 0]);
        v.set(I_GAIN, 999.0);
        assert_eq!(v.gain(), GAIN_MAX);
    }

    #[test]
    fn track_reads_while_own_and_restores_what_the_title_had() {
        let mut t = Track::default();
        assert_eq!(t.step(0, Some(0.25)), Act::Idle);
        assert_eq!(t.own_pct(), 25);
        assert_eq!(t.step(0, Some(0.2)), Act::Idle);
        assert_eq!(t.step(40, Some(0.2)), Act::Put(0.4));
        // the reading while the slider holds is ours, not the title's
        assert_eq!(t.step(40, Some(0.4)), Act::Put(0.4));
        assert_eq!(t.own_pct(), 20);
        assert_eq!(t.step(0, Some(0.4)), Act::Restore(0.2));
        assert_eq!(t.step(0, Some(0.2)), Act::Idle);
        assert_eq!(t.step(0, None), Act::Idle);
        let mut u = Track::default();
        assert_eq!(u.step(10, None), Act::Put(0.1));
        assert_eq!(u.own_pct(), -1);
        assert_eq!(u.step(0, None), Act::Restore(0.0));
        assert_eq!(u.step(500, None), Act::Put(1.0));
        assert_eq!(Track::default().step(0, Some(f32::NAN)), Act::Idle);
    }

    #[test]
    fn wet_direction_gain_are_saved_and_texts() {
        let mut v = Values::default();
        v.set(I_WET, 65.0);
        v.set(I_DIR, 2.0);
        v.set(I_GAIN, 140.0);
        assert!(!v.is_default());
        let (b, bad) = from_text(&to_text(&v));
        assert_eq!((b, bad), (v, 0));
        assert_eq!(value_text(I_WET, 65.0), "65 %");
        assert_eq!(value_text(I_DIR, 2.0), "head follows body");
        assert_eq!(value_text_own(I_WET, 0.0, [12, -1]), "Own (12 %)");
        assert_eq!(value_text_own(I_SWEAT, 0.0, [12, -1]), "Own");
        assert_eq!(value_text_own(I_SWEAT, 30.0, [12, 5]), "30 %");
        assert_eq!(value_text_own(2, 0.0, [12, 5]), "+0");
        assert_eq!(value_text(2, 5.0), "+5");
        let mut w = Values::default();
        w.set(I_WET, 120.0);
        assert_eq!(w.wet(), 100);
    }
}
