//! Mask vignette, pure part (host-tested in dll/probe-pure). Owner 12-11: "Those masks aren't easy to see out of in
//! real life, should only apply in my first person mode." Evidence and live checklist: findings/DM-mask-vignette.md.
//!
//! Shown only while ALL of these hold (`decide`):
//! - the Settings page's "Mask vignette" is on (`mask_vignette`, default off) and its strength is above 0;
//! - the Villain Wear menu is closed and the animation wheel is not on screen;
//! - the script thread's facts are fresh (a paused game stops the script tick: stale facts hide it);
//! - the game is in its own first-person view (`_IS_IN_FULL_FIRST_PERSON_MODE`, what the owner's View fourth step
//!   turns on), the rendered camera is the gameplay director's (not a cutscene / scripted camera), no cutscene
//!   plays, the screen is not faded out and no loading screen shows;
//! - the REAL player (the game's player ped, never the menu's preview copy) wears an item of a mask class.
//!
//! Mask classes (`Class`): fur / mascot heads (mask and head lines of villain-wear-furry.tsv), ski masks (eye holes;
//! the one-hole ski mask a slot), full face masks (hockey, character masks; eye holes), gas masks (the full
//! respirator; twin lenses). Per-item override: `villain-wear-mask-vignette.tsv` beside the DLL (`hex class`, class
//! `none` removes an item). Each class has its own look (`render`): a precomputed full-screen alpha image, drawn
//! through the overlay's canvas (one upload when it appears; the GPU blends it every frame, no CPU per frame).

use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Class {
    /// Fur / mascot head: a heavy dark oval with a soft fuzzy edge and a fur fringe; eye mesh strongest.
    Mascot,
    /// Gas mask (full respirator): twin lens circles with a dark rim; no mesh.
    Gas,
    /// Full face mask (hockey, character masks): two eye holes, a crisp edge; no mesh.
    Full,
    /// Ski mask with two (or three) holes: two soft knit eye holes; very faint mesh.
    Ski,
    /// One-hole ski mask: one wide eye slot; very faint mesh.
    SkiSlot,
}

/// Which class wins when several are worn (most covering first).
const PRIORITY: [Class; 5] = [Class::Mascot, Class::Gas, Class::Full, Class::Ski, Class::SkiSlot];

impl Class {
    pub fn as_str(self) -> &'static str {
        match self {
            Class::Mascot => "mascot",
            Class::Gas => "gas",
            Class::Full => "full",
            Class::Ski => "ski",
            Class::SkiSlot => "ski_slot",
        }
    }

    pub fn parse(s: &str) -> Option<Class> {
        Some(match s {
            "mascot" | "fur" | "head" => Class::Mascot,
            "gas" => Class::Gas,
            "full" => Class::Full,
            "ski" => Class::Ski,
            "ski_slot" | "slot" => Class::SkiSlot,
            _ => return None,
        })
    }

    /// How much of the owner's mesh setting this class shows (owner 12-11: strongest for mascot heads, off or very
    /// faint for ski masks, never for gas masks: lenses instead).
    pub fn mesh_weight(self) -> f32 {
        match self {
            Class::Mascot => 0.45,
            Class::Ski | Class::SkiSlot => 0.08,
            Class::Full | Class::Gas => 0.0,
        }
    }
}

/// A regular catalog item by its category and name (catalog-kerosene.tsv names; Menyoo's generic "Mask" names stay
/// unclassified). Glasses, bandanas, gaiters, half masks, surgical masks, diving masks: none.
pub fn classify_name(category: &str, name: &str) -> Option<Class> {
    if category != "Masks" {
        return None;
    }
    let n = name.to_ascii_lowercase();
    const NOT: [&str; 9] = ["bandana", "gaiter", "headscarf", "face wrap", "surgical", "half respirator", "diving", "glasses", "goggles"];
    if NOT.iter().any(|k| n.contains(k)) {
        return None;
    }
    if n.contains("full respirator") || n.contains("gas mask") {
        return Some(Class::Gas);
    }
    if n.contains("ski mask") {
        return Some(if n.contains("1 hole") { Class::SkiSlot } else { Class::Ski });
    }
    const FULL: [&str; 9] = ["hockey mask", "old person mask", "creepy woman mask", "creepy man mask", "bigness mask", "senator mask", "luchador mask", "caricature mask", "full mask"];
    FULL.iter().any(|k| n.contains(k)).then_some(Class::Full)
}

fn hex_item(s: &str) -> Option<u32> {
    let s = s.trim();
    let s = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s);
    (!s.is_empty() && s.len() <= 8).then(|| u32::from_str_radix(s, 16).ok()).flatten()
}

/// The mascot heads of villain-wear-furry.tsv: lines whose comment names a mask or a head (antlers, tails, suits,
/// gloves and shoes are not over the face).
pub fn mascot_from_furry(text: &str) -> Vec<u32> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some((item, comment)) = line.split_once('#') else { continue };
        let Some(id) = hex_item(item) else { continue };
        let c = comment.to_ascii_lowercase();
        if c.contains("mask") || c.contains("head") {
            out.push(id);
        }
    }
    out
}

/// `villain-wear-mask-vignette.tsv`: `hex_item class` per line (tab or spaces), `#` comments; class one of mascot,
/// gas, full, ski, ski_slot, or none (never vignetted). Returns the overrides and warnings.
pub fn parse_overrides(text: &str) -> (Vec<(u32, Option<Class>)>, Vec<String>) {
    let (mut out, mut w) = (Vec::new(), Vec::new());
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut it = line.split_whitespace();
        let (Some(a), Some(b)) = (it.next(), it.next()) else {
            w.push(format!("line {}: want `hex_item class`", n + 1));
            continue;
        };
        let Some(id) = hex_item(a) else {
            w.push(format!("line {}: {a} is not a hex item", n + 1));
            continue;
        };
        let b = b.to_ascii_lowercase();
        match (b.as_str(), Class::parse(&b)) {
            ("none", _) => out.push((id, None)),
            (_, Some(c)) => out.push((id, Some(c))),
            _ => w.push(format!("line {}: class {b} unknown (mascot, gas, full, ski, ski_slot, none)", n + 1)),
        }
    }
    (out, w)
}

/// Item -> class.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    map: HashMap<u32, Class>,
}

impl Table {
    /// Catalog names first, then the furry list's heads (mascot), then the override file (wins; `none` removes).
    pub fn build<'a>(catalog: impl IntoIterator<Item = (u32, &'a str, &'a str)>, furry: &str, overrides: &[(u32, Option<Class>)]) -> Table {
        let mut map = HashMap::new();
        for (id, cat, name) in catalog {
            if let Some(c) = classify_name(cat, name) {
                map.insert(id, c);
            }
        }
        for id in mascot_from_furry(furry) {
            map.insert(id, Class::Mascot);
        }
        for &(id, c) in overrides {
            match c {
                Some(c) => map.insert(id, c),
                None => map.remove(&id),
            };
        }
        Table { map }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn class_of(&self, item: u32) -> Option<Class> {
        self.map.get(&item).copied()
    }

    pub fn count(&self, c: Class) -> usize {
        self.map.values().filter(|&&x| x == c).count()
    }

    /// The class of what the player wears (the most covering one) and the item that gives it.
    pub fn worn(&self, worn: &[u32]) -> Option<(Class, u32)> {
        let found: Vec<(Class, u32)> = worn.iter().filter_map(|&i| self.class_of(i).map(|c| (c, i))).collect();
        PRIORITY.iter().find_map(|p| found.iter().find(|(c, _)| c == p).copied())
    }
}

// ---- when to show

/// What the script thread read this scan (`None` = the read failed or VISE refused).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Facts {
    /// A player ped was readable.
    pub player: bool,
    pub first_person: Option<bool>,
    pub gameplay_cam: Option<bool>,
    pub cutscene: Option<bool>,
    pub faded_out: Option<bool>,
    pub loading: Option<bool>,
    /// The worn mask class and its item.
    pub mask: Option<(Class, u32)>,
}

/// Facts older than this hide the vignette (the script tick stopped: pause, loading, a fault).
pub const STALE_MS: u64 = 600;
/// The script thread scans this often.
pub const SCAN_MS: u64 = 100;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Inputs {
    pub enabled: bool,
    /// 0..=100 (Settings page).
    pub strength: f32,
    pub mesh: f32,
    pub menu_open: bool,
    pub wheel_open: bool,
    pub facts: Option<Facts>,
    pub facts_age_ms: u64,
}

/// What is drawn: class and the two settings, in whole percent (the cache key with the screen size).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Look {
    pub class: Class,
    pub strength: u8,
    pub mesh: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Off,
    ZeroStrength,
    MenuOpen,
    Wheel,
    NoFacts,
    Stale,
    NoPlayer,
    Loading,
    FadedOut,
    Cutscene,
    NotGameplayCam,
    FirstPersonUnknown,
    ThirdPerson,
    NoMask,
}

impl Why {
    pub fn as_str(self) -> &'static str {
        match self {
            Why::Off => "setting_off",
            Why::ZeroStrength => "strength_0",
            Why::MenuOpen => "menu_open",
            Why::Wheel => "anim_wheel",
            Why::NoFacts => "no_facts",
            Why::Stale => "facts_stale",
            Why::NoPlayer => "no_player",
            Why::Loading => "loading_screen",
            Why::FadedOut => "faded_out",
            Why::Cutscene => "cutscene",
            Why::NotGameplayCam => "not_gameplay_cam",
            Why::FirstPersonUnknown => "fp_unknown",
            Why::ThirdPerson => "third_person",
            Why::NoMask => "no_mask",
        }
    }
}

fn pct(v: f32) -> u8 {
    if v.is_finite() {
        v.round().clamp(0.0, 100.0) as u8
    } else {
        0
    }
}

/// Show (and what) or hide (and why). A failed read of a guard that only HIDES (cutscene, fade, loading, camera)
/// does not hide; an unknown first-person state does (never drawn in third person).
pub fn decide(i: &Inputs) -> Result<Look, Why> {
    if !i.enabled {
        return Err(Why::Off);
    }
    let strength = pct(i.strength);
    if strength == 0 {
        return Err(Why::ZeroStrength);
    }
    if i.menu_open {
        return Err(Why::MenuOpen);
    }
    if i.wheel_open {
        return Err(Why::Wheel);
    }
    let Some(f) = i.facts else { return Err(Why::NoFacts) };
    if i.facts_age_ms > STALE_MS {
        return Err(Why::Stale);
    }
    if !f.player {
        return Err(Why::NoPlayer);
    }
    if f.loading == Some(true) {
        return Err(Why::Loading);
    }
    if f.faded_out == Some(true) {
        return Err(Why::FadedOut);
    }
    if f.cutscene == Some(true) {
        return Err(Why::Cutscene);
    }
    if f.gameplay_cam == Some(false) {
        return Err(Why::NotGameplayCam);
    }
    match f.first_person {
        None => return Err(Why::FirstPersonUnknown),
        Some(false) => return Err(Why::ThirdPerson),
        Some(true) => {}
    }
    let Some((class, _)) = f.mask else { return Err(Why::NoMask) };
    Ok(Look { class, strength, mesh: pct(i.mesh) })
}

/// The on / off log: one event per change of shown / hidden (and of the look while shown, or of the reason while
/// hidden: `mask_vignette_off` again with the new why).
#[derive(Debug, Default)]
pub struct Edges {
    last: Option<Result<Look, Why>>,
}

impl Edges {
    /// `Some((event, fields))` when `d` differs from the last decision. The first decision logs only when shown.
    pub fn step(&mut self, d: Result<Look, Why>, item: Option<u32>) -> Option<(&'static str, Vec<(&'static str, String)>)> {
        let prev = self.last.replace(d);
        if prev == Some(d) {
            return None;
        }
        match d {
            Ok(l) => Some((
                "mask_vignette_on",
                vec![("class", l.class.as_str().into()), ("strength", l.strength.to_string()), ("mesh", l.mesh.to_string()), ("item", item.map_or("?".into(), |i| format!("{i:08x}")))],
            )),
            Err(w) if prev.is_some() => Some(("mask_vignette_off", vec![("why", w.as_str().into())])),
            Err(_) => None,
        }
    }
}

// ---- the image

/// Eye-mesh cell size in pixels: about 8 px at 1440p, scaled with the height, whole pixels (no beat pattern).
pub fn mesh_cell_px(h: u32) -> u32 {
    ((8.0 * h as f32 / 1440.0).round() as u32).max(4)
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A fixed per-pixel hash in 0..1 (the fuzz of fabric edges; the image never moves, so no shimmer).
fn hash01(x: u32, y: u32) -> f32 {
    let mut h = x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    (h & 0xFFFF) as f32 / 65535.0
}

/// Ellipse distance (1 on the edge) of (u, v) around (cx, cy).
fn ell(u: f32, v: f32, cx: f32, cy: f32, a: f32, b: f32) -> f32 {
    (((u - cx) / a).powi(2) + ((v - cy) / b).powi(2)).sqrt()
}

/// Darkness (0..1, before strength), openness (1 = see-through, where the mesh goes) and a solid rim (0..1, darker
/// than the rest: the gas mask's lens rings) at a point. `u`, `v` are in
/// screen-height units around the screen centre (v down), so shapes keep their proportions on any aspect: an
/// ultrawide screen only gets more dark mask at the sides.
fn shade(class: Class, u: f32, v: f32, px: u32, py: u32) -> (f32, f32, f32) {
    match class {
        Class::Mascot => {
            let r = ell(u, v, 0.0, -0.03, 0.60, 0.34);
            // the fur fringe: a few tufts round the edge, only computed near it
            let mut edge = 1.0;
            if (0.75..1.25).contains(&r) {
                let t = (v + 0.03).atan2(u * 0.34 / 0.60);
                let f = (t * 37.0).sin() * 0.5 + (t * 71.0 + 1.3).sin() * 0.3 + (t * 113.0 + 2.1).sin() * 0.2;
                edge += 0.026 * f + 0.02 * (hash01(px, py) - 0.5);
            }
            let open = 1.0 - smoothstep(edge - 0.16, edge + 0.05, r);
            // the head's own shading inside the opening (fabric close to the eyes)
            let inner = 0.10 * smoothstep(0.3, 0.9, r);
            (1.0 - open * (1.0 - inner), open, 0.0)
        }
        Class::Ski | Class::Full => {
            let (cx, cy, a, b, e0, e1, fuzz) = if class == Class::Ski { (0.24, -0.04, 0.19, 0.12, 0.84, 1.10, 0.05) } else { (0.24, -0.03, 0.21, 0.13, 0.93, 1.04, 0.0) };
            let r = ell(u, v, -cx, cy, a, b).min(ell(u, v, cx, cy, a, b));
            let r = if fuzz > 0.0 && (0.7..1.3).contains(&r) { r + fuzz * (hash01(px, py) - 0.5) } else { r };
            let open = 1.0 - smoothstep(e0, e1, r);
            (1.0 - open, open, 0.0)
        }
        Class::SkiSlot => {
            let q = ((u / 0.58).powi(4) + ((v + 0.04) / 0.12).powi(4)).powf(0.25);
            let q = if (0.7..1.3).contains(&q) { q + 0.05 * (hash01(px, py) - 0.5) } else { q };
            let open = 1.0 - smoothstep(0.84, 1.10, q);
            (1.0 - open, open, 0.0)
        }
        Class::Gas => {
            const R: f32 = 0.29;
            const RIM: f32 = 0.03;
            let dl = ((u + 0.31).powi(2) + v * v).sqrt();
            let dr = ((u - 0.31).powi(2) + v * v).sqrt();
            let d = dl.min(dr);
            // inside the lens: darker towards its edge (the lens tube); the rim fully dark; outside the mask
            let lens = 0.06 + 0.30 * (d / R).powi(6).min(1.0);
            let open = 1.0 - smoothstep(R - 0.004, R + 0.004, d);
            let rim = smoothstep(R - 0.004, R + 0.004, d) * (1.0 - smoothstep(R + RIM - 0.004, R + RIM + 0.004, d));
            (open * lens + (1.0 - open), open, rim)
        }
    }
}

/// Alpha of the dark parts at full darkness for the strength (0..1).
fn out_alpha(class: Class, strength: u8) -> f32 {
    let s = strength as f32 / 100.0;
    match class {
        Class::Mascot => (s * 1.25).min(1.0),
        Class::Gas => (s * 1.15).min(1.0),
        _ => s,
    }
}

/// The full-screen image, straight RGBA (near-black, alpha = darkness), `w` x `h`. Built once per (size, look).
pub fn render(w: u32, h: u32, look: Look) -> Vec<u8> {
    let (wu, hu) = (w as usize, h as usize);
    let mut px = vec![0u8; wu * hu * 4];
    if w == 0 || h == 0 {
        return px;
    }
    let hf = h as f32;
    let a_out = out_alpha(look.class, look.strength);
    // the eye mesh: whole-pixel horizontal period; hexagonal honeycomb for mascot fursuit buckram, square knit for ski.
    let mesh_a = look.mesh as f32 / 100.0 * look.class.mesh_weight();
    let hex_mesh = look.class == Class::Mascot;
    let cell = mesh_cell_px(h) as f32;
    let scale = (hf / 1440.0).max(0.5);
    let hw = 0.45 * scale;
    let blur = 0.8 * scale.max(1.0);
    let line = |i: u32| -> f32 {
        let f = (i as f32 + 0.5) % cell;
        let d = f.min(cell - f) - 0.5;
        1.0 - smoothstep(hw - blur, hw + blur, d.max(0.0))
    };
    let colx: Vec<f32> = if mesh_a > 0.0 && !hex_mesh { (0..w).map(line).collect() } else { Vec::new() };
    let rowy: Vec<f32> = if mesh_a > 0.0 && !hex_mesh { (0..h).map(line).collect() } else { Vec::new() };
    // Pointy-top hex lattice: horizontal period = `cell`, vertical period = `cell * sqrt(3)`.
    const SQRT3: f32 = 1.732_050_8;
    const HALF_SQRT3: f32 = 0.866_025_4;
    let hex_sx = cell;
    let hex_sy = cell * SQRT3;
    let hex_hx = hex_sx * 0.5;
    let hex_hy = hex_sy * 0.5;
    let hex_grid = |x: u32, y: u32| -> f32 {
        let px = x as f32 + 0.5;
        let py = y as f32 + 0.5;
        let ax = px.rem_euclid(hex_sx) - hex_hx;
        let ay = py.rem_euclid(hex_sy) - hex_hy;
        let bx = (px - hex_hx).rem_euclid(hex_sx) - hex_hx;
        let by = (py - hex_hy).rem_euclid(hex_sy) - hex_hy;
        let (gx, gy) = if ax * ax + ay * ay < bx * bx + by * by {
            (ax.abs(), ay.abs())
        } else {
            (bx.abs(), by.abs())
        };
        let hex_r = gx.max(gx * 0.5 + gy * HALF_SQRT3);
        let d = (hex_hx - hex_r - 0.5).max(0.0);
        1.0 - smoothstep(hw - blur, hw + blur, d)
    };
    for y in 0..h {
        let v = (y as f32 + 0.5 - hf / 2.0) / hf;
        let row = &mut px[y as usize * wu * 4..(y as usize + 1) * wu * 4];
        for x in 0..w {
            let u = (x as f32 + 0.5 - w as f32 / 2.0) / hf;
            let (dark, open, rim) = shade(look.class, u, v, x, y);
            let mut a = (dark * a_out).max(rim * (a_out * 1.5).min(1.0));
            if mesh_a > 0.0 && open > 0.0 {
                let grid = if hex_mesh {
                    hex_grid(x, y)
                } else {
                    let (cx, cy) = (colx[x as usize], rowy[y as usize]);
                    cx + cy - cx * cy
                };
                a += mesh_a * open * grid * (1.0 - a);
            }
            let o = x as usize * 4;
            row[o] = 8;
            row[o + 1] = 7;
            row[o + 2] = 6;
            row[o + 3] = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
    px
}

/// Alpha at a pixel of a rendered image (tests).
#[cfg_attr(not(test), allow(dead_code))]
pub fn alpha_at(px: &[u8], w: u32, x: u32, y: u32) -> u8 {
    px[(y as usize * w as usize + x as usize) * 4 + 3]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(fp: bool, mask: Option<Class>) -> Facts {
        Facts { player: true, first_person: Some(fp), gameplay_cam: Some(true), cutscene: Some(false), faded_out: Some(false), loading: Some(false), mask: mask.map(|c| (c, 0x1234)) }
    }

    fn inputs(f: Facts) -> Inputs {
        Inputs { enabled: true, strength: 60.0, mesh: 50.0, menu_open: false, wheel_open: false, facts: Some(f), facts_age_ms: 50 }
    }

    #[test]
    fn shows_only_in_first_person_with_a_mask() {
        let ok = decide(&inputs(facts(true, Some(Class::Mascot))));
        assert_eq!(ok, Ok(Look { class: Class::Mascot, strength: 60, mesh: 50 }));
        assert_eq!(decide(&inputs(facts(false, Some(Class::Mascot)))), Err(Why::ThirdPerson));
        assert_eq!(decide(&inputs(facts(true, None))), Err(Why::NoMask));
        let mut f = facts(true, Some(Class::Ski));
        f.first_person = None;
        assert_eq!(decide(&inputs(f)), Err(Why::FirstPersonUnknown), "unknown view: never drawn");
    }

    #[test]
    fn every_guard_hides() {
        let base = inputs(facts(true, Some(Class::Gas)));
        assert_eq!(decide(&Inputs { enabled: false, ..base }), Err(Why::Off));
        assert_eq!(decide(&Inputs { strength: 0.2, ..base }), Err(Why::ZeroStrength));
        assert_eq!(decide(&Inputs { menu_open: true, ..base }), Err(Why::MenuOpen));
        assert_eq!(decide(&Inputs { wheel_open: true, ..base }), Err(Why::Wheel));
        assert_eq!(decide(&Inputs { facts: None, ..base }), Err(Why::NoFacts));
        assert_eq!(decide(&Inputs { facts_age_ms: STALE_MS + 1, ..base }), Err(Why::Stale));
        let f = base.facts.unwrap();
        assert_eq!(decide(&inputs(Facts { player: false, ..f })), Err(Why::NoPlayer));
        assert_eq!(decide(&inputs(Facts { loading: Some(true), ..f })), Err(Why::Loading));
        assert_eq!(decide(&inputs(Facts { faded_out: Some(true), ..f })), Err(Why::FadedOut));
        assert_eq!(decide(&inputs(Facts { cutscene: Some(true), ..f })), Err(Why::Cutscene));
        assert_eq!(decide(&inputs(Facts { gameplay_cam: Some(false), ..f })), Err(Why::NotGameplayCam));
        // a guard that could not be read does not hide on its own
        let unknown = Facts { cutscene: None, faded_out: None, loading: None, gameplay_cam: None, ..f };
        assert!(decide(&inputs(unknown)).is_ok());
    }

    #[test]
    fn classes_from_names() {
        assert_eq!(classify_name("Masks", "1 Hole Ski Mask"), Some(Class::SkiSlot));
        assert_eq!(classify_name("Masks", "3 Hole Ski Mask (Black)"), Some(Class::Ski));
        assert_eq!(classify_name("Masks", "Marcus Blake Ski Mask"), Some(Class::Ski));
        assert_eq!(classify_name("Masks", "Full Respirator"), Some(Class::Gas));
        assert_eq!(classify_name("Masks", "Hockey Mask"), Some(Class::Full));
        assert_eq!(classify_name("Masks", "Luchador Mask"), Some(Class::Full));
        for n in ["Bandana", "Neck Gaiter", "Half Respirator", "Surgical Mask", "Diving Mask", "Face Wrap", "Adorn Tied Headscarf", "Mask", "Tactical Mask"] {
            assert_eq!(classify_name("Masks", n), None, "{n}");
        }
        assert_eq!(classify_name("Glasses", "Hockey Mask"), None, "only the Masks category");
    }

    #[test]
    fn furry_heads_overrides_and_priority() {
        let furry = "# x\n7fe398da # Tail (Mascot costume, colour 7)\nf253ef95 # Cat mascot head (costume)\n04912531 # Rabbit mask (costume)\n5275975e # Antlers (costume)\n86d1eaad # Mask #76 (masksnovelty_mr1_060)\n";
        assert_eq!(mascot_from_furry(furry), vec![0xf253ef95, 0x04912531, 0x86d1eaad]);
        let (ov, w) = parse_overrides("# c\n0xAA ski\nf253ef95 none\n5275975e mascot # antlers count\nbad\n12 nope\n");
        assert_eq!(w.len(), 2, "{w:?}");
        let cat = [(0xAAu32, "Masks", "Hockey Mask"), (0xBB, "Masks", "Full Respirator"), (0xCC, "Masks", "Bandana")];
        let t = Table::build(cat.iter().copied(), furry, &ov);
        assert_eq!(t.class_of(0xAA), Some(Class::Ski), "override wins over the name");
        assert_eq!(t.class_of(0xBB), Some(Class::Gas));
        assert_eq!(t.class_of(0xCC), None);
        assert_eq!(t.class_of(0xf253ef95), None, "none removes");
        assert_eq!(t.class_of(0x5275975e), Some(Class::Mascot));
        assert_eq!(t.class_of(0x04912531), Some(Class::Mascot));
        assert_eq!(t.worn(&[0xAA, 0x7fe398da, 0xBB]), Some((Class::Gas, 0xBB)), "gas covers more than a ski mask");
        assert_eq!(t.worn(&[0xBB, 0x04912531]), Some((Class::Mascot, 0x04912531)));
        assert_eq!(t.worn(&[0x7fe398da]), None);
    }

    #[test]
    fn edges_log_on_and_off_with_why() {
        let mut e = Edges::default();
        assert_eq!(e.step(Err(Why::ThirdPerson), None), None, "hidden at start: quiet");
        let look = Look { class: Class::Ski, strength: 60, mesh: 50 };
        assert_eq!(e.step(Ok(look), Some(0xab)).map(|x| x.0), Some("mask_vignette_on"));
        assert_eq!(e.step(Ok(look), Some(0xab)), None);
        let off = e.step(Err(Why::MenuOpen), None).unwrap();
        assert_eq!(off, ("mask_vignette_off", vec![("why", "menu_open".to_string())]));
        assert_eq!(e.step(Err(Why::MenuOpen), None), None);
        assert_eq!(e.step(Err(Why::ThirdPerson), None).unwrap().1, vec![("why", "third_person".to_string())]);
    }

    fn look(c: Class, mesh: u8) -> Look {
        Look { class: c, strength: 60, mesh }
    }

    #[test]
    fn shapes_are_dark_at_the_edges_and_clear_where_you_look() {
        let (w, h) = (256, 144);
        for c in [Class::Mascot, Class::Ski, Class::SkiSlot, Class::Full, Class::Gas] {
            let px = render(w, h, look(c, 0));
            assert_eq!(px.len(), (w * h * 4) as usize);
            let corner = alpha_at(&px, w, 0, 0);
            assert!(corner >= 150, "{c:?} corner {corner}");
            // where the eyes look out: the centre (mascot, slot) or the eye holes / lenses
            let (ex, ey) = match c {
                Class::Mascot | Class::SkiSlot => (w / 2, h / 2 - 5),
                Class::Gas => (w / 2 + (0.31 * h as f32) as u32, h / 2),
                _ => (w / 2 + (0.24 * h as f32) as u32, h / 2 - 5),
            };
            let eye = alpha_at(&px, w, ex, ey);
            assert!(eye < 40, "{c:?} eye {eye}");
        }
        // strength scales the dark parts
        let weak = render(w, h, Look { strength: 20, ..look(Class::Ski, 0) });
        assert!(alpha_at(&weak, w, 0, 0) < alpha_at(&render(w, h, look(Class::Ski, 0)), w, 0, 0));
        // twin lenses: the nose bridge between them is dark
        let gas = render(w, h, look(Class::Gas, 0));
        assert!(alpha_at(&gas, w, w / 2, h / 2) > 100);
    }

    #[test]
    fn ultrawide_keeps_the_shape_and_darkens_the_sides() {
        let px = render(344, 144, look(Class::Full, 0));
        let px16 = render(256, 144, look(Class::Full, 0));
        // the same eye hole point (height units) is equally clear on both
        let dx = (0.24 * 144.0) as u32;
        assert_eq!(alpha_at(&px, 344, 172 + dx, 67), alpha_at(&px16, 256, 128 + dx, 67));
        assert!(alpha_at(&px, 344, 2, 72) >= 150, "the far side of an ultrawide screen is mask");
    }

    /// The mesh's contribution inside the opening: max minus min alpha over one cell near the view centre.
    fn mesh_contrast(c: Class, mesh: u8, w: u32, h: u32, at: (u32, u32)) -> i32 {
        let px = render(w, h, look(c, mesh));
        let cell = mesh_cell_px(h);
        let mut lo = 255i32;
        let mut hi = 0i32;
        for y in at.1..at.1 + cell {
            for x in at.0..at.0 + cell {
                let a = alpha_at(&px, w, x, y) as i32;
                lo = lo.min(a);
                hi = hi.max(a);
            }
        }
        hi - lo
    }

    #[test]
    fn mesh_per_class() {
        let (w, h) = (640, 360);
        let centre = (w / 2, h / 2 - 10);
        let eye = (w / 2 + (0.24 * h as f32) as u32, h / 2 - 15);
        let lens = (w / 2 + (0.31 * h as f32) as u32, h / 2);
        // mascot: a visible, low-contrast screen; none with the setting at 0
        let m = mesh_contrast(Class::Mascot, 50, w, h, centre);
        assert!((15..90).contains(&m), "mascot mesh contrast {m}");
        assert!(mesh_contrast(Class::Mascot, 0, w, h, centre) <= 3);
        assert!(mesh_contrast(Class::Mascot, 100, w, h, centre) > m, "the setting scales it");
        // ski: very faint at most
        let s = mesh_contrast(Class::Ski, 100, w, h, eye);
        assert!(s < m && s <= 25, "ski mesh {s}");
        // gas and full: no mesh at all
        assert!(mesh_contrast(Class::Gas, 100, w, h, lens) <= 3);
        assert!(mesh_contrast(Class::Full, 100, w, h, eye) <= 3);
    }

    #[test]
    fn mesh_cell_scales_with_the_height_in_whole_pixels() {
        assert_eq!(mesh_cell_px(1440), 8);
        assert_eq!(mesh_cell_px(1080), 6);
        assert_eq!(mesh_cell_px(2160), 12);
        assert_eq!(mesh_cell_px(360), 4);
        // whole-pixel period: every cell of a row is the same (no beat pattern / moire)
        let (w, h) = (640, 360);
        let px = render(w, h, look(Class::Mascot, 100));
        let c = mesh_cell_px(h);
        let y = h / 2;
        let x0 = w / 2 - 2 * c;
        for k in 0..c {
            let a = alpha_at(&px, w, x0 + k, y) as i32;
            let b = alpha_at(&px, w, x0 + c + k, y) as i32;
            assert!((a - b).abs() <= 2, "period {c}: {a} vs {b}");
        }
    }
}
