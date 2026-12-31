//! Any colour for hair, beard and eyebrows, the pure part: the choice, its file line, and the 4 x 16 colour ramps the
//! game's strand hair reads.
//!
//! Ported from Modmee haircol.inc (KLVS, Z-ROX), GPL-3.0-or-later (Modmee Character Editor v0.30.1, checked against
//! 0.31.0). Credit "KLVS and Z-ROX". The game side (entering a colour set and four ramps of ours in the game's tables
//! and naming it on the character's hair objects, Modmee haircol_game.inc) is `dll/src/hair_colour.rs`; the record
//! images, the per-lead storage, the shared UI / DLL state and the flicker guard below are its pure part
//! (findings/DY-hair-colour.md).
//!
//! The game colours strand hair from a "colour set": four ramps, one for each kind of strand a groom mixes, each a row
//! of 16 colours from the root to the tip. Target 0 is the hair of the head; target 1 beard, eyebrows and chest hair.

pub const TARGETS: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HairCol {
    pub on: bool,
    /// Hue 0..359, strength 0..100, brightness 0..100.
    pub h: i32,
    pub s: i32,
    pub v: i32,
    /// The tips have a colour of their own.
    pub tip: bool,
    pub th: i32,
    pub ts: i32,
    pub tv: i32,
    /// 0..100: how far strands are lighter/darker (or highlight/lowlight blend strength when active).
    pub streak: i32,
    /// Coloured lowlight strands (ramp 2 blends toward this RGB instead of plain darkening).
    pub lo: bool,
    pub loh: i32,
    pub los: i32,
    pub lov: i32,
    /// Coloured highlight strands (ramps 1 & 3 blend toward this RGB instead of plain brightness lift).
    pub hl: bool,
    pub hlh: i32,
    pub hls: i32,
    pub hlv: i32,
}

impl Default for HairCol {
    fn default() -> HairCol {
        DEFAULT_COL
    }
}

pub type Spec = [HairCol; TARGETS];

pub fn clamp(c: &mut HairCol) {
    c.h = c.h.rem_euclid(360);
    c.th = c.th.rem_euclid(360);
    c.loh = c.loh.rem_euclid(360);
    c.hlh = c.hlh.rem_euclid(360);
    c.s = c.s.clamp(0, 100);
    c.v = c.v.clamp(0, 100);
    c.ts = c.ts.clamp(0, 100);
    c.tv = c.tv.clamp(0, 100);
    c.los = c.los.clamp(0, 100);
    c.lov = c.lov.clamp(0, 100);
    c.hls = c.hls.clamp(0, 100);
    c.hlv = c.hlv.clamp(0, 100);
    c.streak = c.streak.clamp(0, 100);
}

/// Hue, strength, brightness to screen red, green, blue (0..1).
pub fn rgb(h: i32, s: i32, v: i32) -> [f32; 3] {
    let s = s.clamp(0, 100) as f32 / 100.0;
    let v = v.clamp(0, 100) as f32 / 100.0;
    let hh = h.rem_euclid(360) as f32 / 60.0;
    let i = hh as usize % 6;
    let f = hh - hh.floor();
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    [[v, t, p], [q, v, p], [p, v, t], [p, q, v], [t, p, v], [v, p, q]][i]
}

/// Red, green, blue (0..255) to hue, strength, brightness.
pub fn hsv(r: u8, g: u8, b: u8) -> (i32, i32, i32) {
    let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    let d = mx - mn;
    let hh = if d <= 1e-6 {
        0.0
    } else if mx == r {
        ((g - b) / d + 6.0) % 6.0
    } else if mx == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    ((hh * 60.0).round() as i32 % 360, if mx > 1e-6 { (d / mx * 100.0).round() as i32 } else { 0 }, (mx * 100.0).round() as i32)
}

pub fn hue_name(h: i32) -> &'static str {
    match h.rem_euclid(360) {
        0..=14 => "red",
        15..=39 => "orange",
        40..=69 => "yellow",
        70..=159 => "green",
        160..=199 => "turquoise",
        200..=254 => "blue",
        255..=289 => "purple",
        290..=344 => "pink",
        _ => "red",
    }
}

/// What a colour is called ("red, strong, dark" style; greys by brightness alone).
pub fn words(h: i32, s: i32, v: i32) -> String {
    let light = match v {
        i32::MIN..=11 => "black",
        12..=34 => "dark",
        35..=69 => "medium",
        70..=91 => "light",
        _ => "very light",
    };
    if s < 8 {
        return if v < 12 {
            "black".into()
        } else if v > 92 {
            "white".into()
        } else {
            format!("grey, {light}")
        };
    }
    if v < 12 {
        return "black".into();
    }
    format!("{}{}{light}", hue_name(h), if s < 40 { ", soft, " } else { ", " })
}

/// `haircol <t> <on> <h> <s> <v> <tip> <th> <ts> <tv> <streak> [<lo> <loh> <los> <lov> <hl> <hlh> <hls> <hlv>]`
pub fn to_lines(spec: &Spec) -> String {
    let mut out = String::new();
    for (t, c) in spec.iter().enumerate() {
        if *c != HairCol::default() {
            if c.lo || c.hl {
                out.push_str(&format!(
                    "haircol {t} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {}\n",
                    c.on as i32, c.h, c.s, c.v, c.tip as i32, c.th, c.ts, c.tv, c.streak,
                    c.lo as i32, c.loh, c.los, c.lov, c.hl as i32, c.hlh, c.hls, c.hlv
                ));
            } else {
                out.push_str(&format!("haircol {t} {} {} {} {} {} {} {} {} {}\n", c.on as i32, c.h, c.s, c.v, c.tip as i32, c.th, c.ts, c.tv, c.streak));
            }
        }
    }
    out
}

/// Reads one `haircol` line into `spec`. None: not a haircol line; Some(false): ours but unreadable.
pub fn read_line(line: &str, spec: &mut Spec) -> Option<bool> {
    let rest = line.trim().strip_prefix("haircol ")?;
    let n: Vec<i32> = rest.split_whitespace().map_while(|x| x.parse().ok()).collect();
    if n.len() < 5 || !(0..TARGETS as i32).contains(&n[0]) {
        return Some(false);
    }
    let d = HairCol::default();
    let mut c = HairCol { on: n[1] == 1, h: n[2], s: n[3], v: n[4], ..d };
    if n.len() >= 9 {
        c.tip = n[5] == 1;
        c.th = n[6];
        c.ts = n[7];
        c.tv = n[8];
    }
    if n.len() >= 10 {
        c.streak = n[9];
    }
    if n.len() >= 14 {
        c.lo = n[10] == 1;
        c.loh = n[11];
        c.los = n[12];
        c.lov = n[13];
    }
    if n.len() >= 18 {
        c.hl = n[14] == 1;
        c.hlh = n[15];
        c.hls = n[16];
        c.hlv = n[17];
    }
    clamp(&mut c);
    spec[n[0] as usize] = c;
    Some(true)
}

/// The 4 x 4 stops of a set as the screen shows them (0..1): [strand kind][root .. tip][r g b].
/// Supports 4 zones: Root, Tips (gradient along each strand), Highlight (ramps 1 & 3), Lowlight (ramp 2).
pub fn stops(c: &HairCol) -> [[[f32; 3]; 4]; 4] {
    let root = rgb(c.h, c.s, c.v);
    let tip = if c.tip { rgb(c.th, c.ts, c.tv) } else { root };
    const LIFT: [f32; 4] = [0.0, 0.55, -0.45, 0.25];
    let k = c.streak.clamp(0, 100) as f32 / 100.0;
    let hl_col = rgb(c.hlh, c.hls, c.hlv);
    let lo_col = rgb(c.loh, c.los, c.lov);
    let blend = (0.45 + 0.55 * k).clamp(0.0, 1.0);
    let mut out = [[[0.0; 3]; 4]; 4];
    for (r, row) in out.iter_mut().enumerate() {
        for (st, px) in row.iter_mut().enumerate() {
            let w = st as f32 / 3.0;
            for ch in 0..3 {
                let x = root[ch] + (tip[ch] - root[ch]) * w;
                let x = match r {
                    1 if c.hl => x + (hl_col[ch] - x) * blend,
                    3 if c.hl => x + (hl_col[ch] - x) * (blend * 0.65),
                    2 if c.lo => x + (lo_col[ch] - x) * blend,
                    _ => {
                        let a = LIFT[r] * k;
                        if a >= 0.0 { x + (1.0 - x) * a * 0.6 } else { x * (1.0 + a) }
                    }
                };
                px[ch] = x.clamp(0.0, 1.0);
            }
        }
    }
    out
}

/// R, G, B, 255 packed little end first.
pub fn pack(c: [f32; 3]) -> u32 {
    let mut px = 0xFF00_0000u32;
    for (ch, v) in c.iter().enumerate() {
        px |= ((v * 255.0 + 0.5).clamp(0.0, 255.0) as u32) << (ch * 8);
    }
    px
}

/// The game's own mixing for the 16 colours of a ramp (Modmee: game routine 0x1E74CB0 with a straight curve): stops
/// mixed in linear light (power 2.4), back to screen values, rounded to a byte. Returns the 16 colours and their mean.
pub fn bake_ramp(stops: &[[f32; 3]; 4]) -> ([u32; 16], u32) {
    let lin: Vec<[f32; 3]> = stops.iter().map(|s| s.map(|x| x.clamp(0.0, 1.0).powf(2.4))).collect();
    let mut px = [0u32; 16];
    let mut sum = [0.0f32; 3];
    for (i, p) in px.iter_mut().enumerate() {
        let v = i as f32 / 15.0;
        let (w0, w1, w2) = ((3.0 * v).clamp(0.0, 1.0), (3.0 * v - 1.0).clamp(0.0, 1.0), (3.0 * v - 2.0).clamp(0.0, 1.0));
        let mut out = [0.0; 3];
        for ch in 0..3 {
            let mut x = lin[0][ch] + (lin[1][ch] - lin[0][ch]) * w0;
            x += (lin[2][ch] - x) * w1;
            x += (lin[3][ch] - x) * w2;
            sum[ch] += x;
            out[ch] = x.powf(1.0 / 2.4);
        }
        *p = pack(out);
    }
    (px, pack(sum.map(|s| (s / 16.0).powf(1.0 / 2.4))))
}

// ------------------------------------------------------------------------------------------ config

/// Config `hair_colour = on|off` (default on).
pub fn parse_config(text: &str) -> bool {
    let mut on = true;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("");
        if let Some((k, v)) = line.split_once('=') {
            if k.trim().eq_ignore_ascii_case("hair_colour") {
                on = !matches!(v.trim().to_ascii_lowercase().as_str(), "off" | "0" | "no" | "false");
            }
        }
    }
    on
}

// ------------------------------------------------------------------------------------------ per lead

/// The two leads: 0 Jason, 1 Lucia.
pub const LEADS: usize = 2;
pub const JASON: usize = 0;
pub const LUCIA: usize = 1;
/// Jason's and Lucia's model keys (the same as `dll/src/target_logic.rs`).
pub const JASON_MODEL: u64 = 0xfbf1_dae4_1545_b75d;
pub const LUCIA_MODEL: u64 = 0x6b13_b6b4_3f95_9856;

pub fn lead_of_model(model: u64) -> Option<usize> {
    match model {
        JASON_MODEL => Some(JASON),
        LUCIA_MODEL => Some(LUCIA),
        _ => None,
    }
}

pub fn lead_name(lead: usize) -> &'static str {
    if lead == JASON {
        "Jason"
    } else {
        "Lucia"
    }
}

pub fn empty_spec() -> Spec {
    [HairCol::default(); TARGETS]
}

/// A spec that colours nothing (every target off) shows the game's own colours.
pub fn spec_any(spec: &Spec) -> bool {
    spec.iter().any(|c| c.on)
}

/// One lead's colours: `kept` is the look the menu edits (shown on the preview copy), `worn` what the lead's own ped
/// wears in the world (set by Wear).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LeadLook {
    pub kept: Spec,
    pub worn: Spec,
}

impl Default for LeadLook {
    fn default() -> LeadLook {
        LeadLook { kept: empty_spec(), worn: empty_spec() }
    }
}

pub fn file_name(lead: usize) -> String {
    format!("villain-wear-haircol-{}.txt", lead_name(lead).to_ascii_lowercase())
}

/// The lead's file: `kept haircol ...` and `worn haircol ...` lines (only targets off the default).
pub fn lead_to_text(l: &LeadLook) -> String {
    let mut s = String::from("# Villain Wear hair colour (method: Modmee, KLVS and Z-ROX)\n");
    for (word, spec) in [("kept", &l.kept), ("worn", &l.worn)] {
        for line in to_lines(spec).lines() {
            s.push_str(&format!("{word} {line}\n"));
        }
    }
    s
}

/// Reads a lead's file; returns the look and how many lines were refused.
pub fn lead_from_text(text: &str) -> (LeadLook, usize) {
    let mut l = LeadLook::default();
    let mut bad = 0;
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let r = if let Some(rest) = t.strip_prefix("kept ") {
            read_line(rest, &mut l.kept)
        } else if let Some(rest) = t.strip_prefix("worn ") {
            read_line(rest, &mut l.worn)
        } else {
            None
        };
        if r != Some(true) {
            bad += 1;
        }
    }
    (l, bad)
}

// ------------------------------------------------------------------------------------------ shared UI / DLL state

pub struct HairShared {
    /// Config on and every game site matched (the DLL says so); false: the UI shows why (`reason`).
    pub enabled: bool,
    /// The game's colour tables are ready and checked.
    pub ready: bool,
    pub reason: String,
    /// The lead the preview copy is (published by the DLL); None: no copy of a lead stands.
    pub edit_lead: Option<usize>,
    pub leads: [LeadLook; LEADS],
    /// A colour tried on the preview copy and not kept yet: (lead, spec).
    pub trial: Option<(usize, Spec)>,
    /// Bumped by every change of `leads` (the DLL saves the files).
    pub rev: u64,
    /// The files were read (the UI redraws).
    pub loaded: bool,
}

static HAIR: std::sync::Mutex<HairShared> = std::sync::Mutex::new(HairShared {
    enabled: false,
    ready: false,
    reason: String::new(),
    edit_lead: None,
    leads: [LeadLook { kept: [DEFAULT_COL; TARGETS], worn: [DEFAULT_COL; TARGETS] }; LEADS],
    trial: None,
    rev: 0,
    loaded: false,
});

const DEFAULT_COL: HairCol = HairCol {
    on: false,
    h: 0,
    s: 85,
    v: 65,
    tip: false,
    th: 45,
    ts: 70,
    tv: 85,
    streak: 0,
    lo: false,
    loh: 270,
    los: 75,
    lov: 28,
    hl: false,
    hlh: 190,
    hls: 90,
    hlv: 95,
};

pub fn lock() -> std::sync::MutexGuard<'static, HairShared> {
    HAIR.lock().unwrap_or_else(|e| e.into_inner())
}

impl HairShared {
    /// What the panel shows for the edited lead: the trial, else the kept look.
    pub fn shown(&self) -> Option<Spec> {
        let l = self.edit_lead?;
        Some(match self.trial {
            Some((tl, s)) if tl == l => s,
            _ => self.leads[l].kept,
        })
    }

    /// The trial differs from the kept look (the panel's Keep button is live).
    pub fn has_trial(&self) -> bool {
        matches!((self.trial, self.edit_lead), (Some((tl, s)), Some(l)) if tl == l && s != self.leads[l].kept)
    }

    /// What a ped wears: the preview copy of a lead shows the trial (else the kept look); the lead's own ped in the
    /// world wears what Wear gave it.
    pub fn wanted(&self, copy: bool, lead: usize) -> Spec {
        if lead >= LEADS {
            return empty_spec();
        }
        if copy {
            match self.trial {
                Some((tl, s)) if tl == lead => s,
                _ => self.leads[lead].kept,
            }
        } else {
            self.leads[lead].worn
        }
    }
}

/// UI: target `t` of the edited lead tried in colour `c` (turned on). False: nothing to edit now.
pub fn ui_try(t: usize, mut c: HairCol) -> bool {
    let mut g = lock();
    let Some(l) = g.edit_lead.filter(|_| g.enabled && t < TARGETS) else { return false };
    let mut s = g.shown().unwrap_or_else(empty_spec);
    c.on = true;
    clamp(&mut c);
    s[t] = c;
    g.trial = Some((l, s));
    true
}

/// UI (Home, the Game colour chip): target `t` of the edited lead back to the game's own colour (tried, then kept
/// with Keep like any other choice).
pub fn ui_game_colour(t: usize) -> bool {
    let mut g = lock();
    let Some(l) = g.edit_lead.filter(|_| g.enabled && t < TARGETS) else { return false };
    let mut s = g.shown().unwrap_or_else(empty_spec);
    s[t].on = false;
    g.trial = Some((l, s));
    true
}

/// UI: the trial becomes the lead's kept look. False: nothing to keep.
pub fn ui_keep() -> bool {
    let mut g = lock();
    let Some((l, s)) = g.trial.take() else { return false };
    if l >= LEADS || g.leads[l].kept == s {
        return false;
    }
    g.leads[l].kept = s;
    g.rev += 1;
    true
}

/// The trial is dropped (the panel closed, Wear asked): the copy shows the kept look again.
pub fn ui_drop_trial() -> bool {
    lock().trial.take().is_some()
}

/// Wear: the lead's kept look becomes what their own ped wears. True when that changed anything.
pub fn commit_wear(lead: usize) -> bool {
    let mut g = lock();
    g.trial = None;
    if lead >= LEADS || g.leads[lead].worn == g.leads[lead].kept {
        return false;
    }
    g.leads[lead].worn = g.leads[lead].kept;
    g.rev += 1;
    true
}

// ------------------------------------------------------------------------------------------ the game's tables

/// The title gave the lead another hair colour (a salon, a mirror): the menu's hair colour no longer covers it. True
/// when there was one.
pub fn title_coloured(lead: usize) -> bool {
    let mut g = lock();
    if lead >= LEADS || !g.leads[lead].worn[0].on {
        return false;
    }
    g.leads[lead].worn[0].on = false;
    g.leads[lead].kept[0].on = false;
    g.rev += 1;
    true
}

/// Ramp table node (Modmee haircol_game.inc, read from the game's look-up 0x76A8F0 and its node allocation
/// 0x1E46C53): 0x110 bytes, key at +0, record at +0x10, next at +0x100.
pub const RAMP_NODE: usize = 0x110;
pub const RAMP_NEXT: usize = 0x100;
pub const RAMP_REC: usize = 0x10;
/// Set table node (look-up 0x874610, allocation 0x1E28B2E): 0x28 bytes, key at +0, record at +4, next at +0x20.
pub const SET_NODE: usize = 0x28;
pub const SET_NEXT: usize = 0x20;
pub const SET_REC: usize = 0x04;
/// Ramp record (0xF0): +0 name, +0x10 four stops (16 bytes each: r g b floats), +0x50 its curve (0x50 bytes), +0xA0
/// its average, +0xA4 the 16 baked colours (R G B 255).
pub const R_STOPS: usize = 0x10;
pub const R_CURVE: usize = 0x50;
pub const CURVE_LEN: usize = 0x50;
pub const R_AVG: usize = 0xA0;
pub const R_PX: usize = 0xA4;
/// Set record (0x18): +0 name, +4 four ramp names, +0x14 its average.
pub const S_RAMPS: usize = 0x04;
pub const S_AVG: usize = 0x14;
/// joaat("black_jet_000"): the game's own ramp the lay-out check bakes (four stops of 18, 18, 18).
pub const STOCK_RAMP: u32 = 0x2F94_D443;
/// The hair object's colour set name.
pub const HAIR_SET_NAME: usize = 0x1F0;

/// Our sets: 0 the preview copy, 1 Jason's own ped, 2 Lucia's own ped; per slot one set per target.
pub const SLOTS: usize = 3;
pub const SLOT_COPY: usize = 0;

pub fn slot_of(copy: bool, lead: usize) -> usize {
    if copy {
        SLOT_COPY
    } else {
        1 + lead.min(LEADS - 1)
    }
}

/// The names of one set of ours and its four ramps (fixed: entered once, never taken out, recoloured in place).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Names {
    pub ramps: [u32; 4],
    pub set: u32,
}

pub fn names(slot: usize, t: usize) -> Names {
    let j = crate::face::joaat;
    Names {
        ramps: [0, 1, 2, 3].map(|r| j(&format!("villainwear_haircol_{slot}_{t}_r{r}"))),
        set: j(&format!("villainwear_haircol_{slot}_{t}")),
    }
}

/// Every name of ours (a set name read on a hair object is ours when it is one of these).
pub fn all_set_names() -> Vec<u32> {
    (0..SLOTS).flat_map(|s| (0..TARGETS).map(move |t| names(s, t).set)).collect()
}

/// The game's look-up: bucket `key % n` (unsigned, n read at table+8).
pub fn bucket(key: u32, n: u32) -> usize {
    if n == 0 {
        0
    } else {
        (key % n) as usize
    }
}

/// A bucket array the game's look-up could be using: an aligned pointer and a sane bucket count.
pub fn table_ok(buckets: usize, n: u32) -> bool {
    buckets >= 0x10000 && buckets & 7 == 0 && (16..=0x10_0000).contains(&n)
}

/// Capacity check before a node of ours goes in (INFERRED: the u32 at table+0x10 is the entry count). Chains are
/// walked by the game's look-up every frame, so we never add to a table whose chains are already long, and we never
/// resize it (the game's own loader is the only one that lays a table out anew).
pub fn capacity_ok(count: u32, n: u32, ours_to_add: u32) -> bool {
    n >= 16 && u64::from(count) + u64::from(ours_to_add) <= u64::from(n) * 4
}

fn put(img: &mut [u8], at: usize, v: u32) {
    img[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

/// The ramp node of ours for these four stops (`next` left 0: written before the node goes in) and its average.
pub fn ramp_node_image(name: u32, stops: &[[f32; 3]; 4], curve: &[u8; CURVE_LEN]) -> ([u8; RAMP_NODE], u32) {
    let mut img = [0u8; RAMP_NODE];
    put(&mut img, 0, name);
    let rec = RAMP_REC;
    put(&mut img, rec, name);
    for (s, st) in stops.iter().enumerate() {
        for (ch, v) in st.iter().enumerate() {
            put(&mut img, rec + R_STOPS + s * 0x10 + ch * 4, v.to_bits());
        }
    }
    img[rec + R_CURVE..rec + R_CURVE + CURVE_LEN].copy_from_slice(curve);
    let (px, avg) = bake_ramp(stops);
    put(&mut img, rec + R_AVG, avg);
    for (i, p) in px.iter().enumerate() {
        put(&mut img, rec + R_PX + i * 4, *p);
    }
    (img, avg)
}

/// The four ramps' averages as one colour (mixed in linear light).
pub fn set_avg(avg: &[u32; 4]) -> u32 {
    let mut a = [0.0f32; 3];
    for (ch, out) in a.iter_mut().enumerate() {
        let sum: f32 = avg.iter().map(|x| (((x >> (ch * 8)) & 0xFF) as f32 / 255.0).powf(2.4)).sum();
        *out = (sum / 4.0).powf(1.0 / 2.4);
    }
    pack(a)
}

pub fn set_node_image(n: &Names, avg: u32) -> [u8; SET_NODE] {
    let mut img = [0u8; SET_NODE];
    put(&mut img, 0, n.set);
    put(&mut img, SET_REC, n.set);
    for (r, name) in n.ramps.iter().enumerate() {
        put(&mut img, SET_REC + S_RAMPS + r * 4, *name);
    }
    put(&mut img, SET_REC + S_AVG, avg);
    img
}

/// Everything one colour writes: the four ramp nodes and the set node.
pub fn colour_images(n: &Names, c: &HairCol, curve: &[u8; CURVE_LEN]) -> ([[u8; RAMP_NODE]; 4], [u8; SET_NODE]) {
    let st = stops(c);
    let mut ramps = [[0u8; RAMP_NODE]; 4];
    let mut avg = [0u32; 4];
    for r in 0..4 {
        let (img, a) = ramp_node_image(n.ramps[r], &st[r], curve);
        ramps[r] = img;
        avg[r] = a;
    }
    (ramps, set_node_image(n, set_avg(&avg)))
}

/// The lay-out check (Modmee hc_init): the game's own black ramp, baked our way, gives the game's own 16 colours
/// (within one step per channel). `stops` as read (r g b w per stop), `px` its baked colours.
pub fn stock_matches(stops: &[[f32; 4]; 4], px: &[u32; 16]) -> bool {
    let s3: [[f32; 3]; 4] = stops.map(|s| [s[0], s[1], s[2]]);
    if !(s3[0][0].is_finite() && s3[0][0] > 0.02 && s3[0][0] < 0.2) {
        return false;
    }
    let (mine, _) = bake_ramp(&s3);
    px.iter().zip(mine.iter()).all(|(a, b)| a >> 24 == 0xFF && (0..3).all(|ch| (((a >> (ch * 8)) & 0xFF) as i32 - ((b >> (ch * 8)) & 0xFF) as i32).abs() <= 1))
}

/// The places (slots of a look, the piece's +0x1C) whose strand hair a target colours (Modmee hc_target_of):
/// 0 the hair of the head, 1 beard, eyebrows and chest hair. Fur and eyelashes keep the game's colours.
pub fn target_of_place(place: u32) -> Option<usize> {
    match place {
        0x864B_03AE | 0x5438_003C | 0x83BC_550A => Some(0),
        0x44D2_709F | 0x129C_4311 | 0x1A19_EE85 | 0x5A0F_0F72 | 0xF693_CF81 | 0x670E_0AE9 | 0x435C_1AA9 | 0x9B1A_6338 | 0x01FE_84EE | 0xBD42_380E | 0xC946_9A2B
        | 0x7751_84B7 => Some(1),
        _ => None,
    }
}

// ------------------------------------------------------------------------------------------ flicker guard

/// The game's name back on ONE hair that had ours more than this many times within `FIGHT_MS` is a fight, not a new
/// look (Modmee: 24 in 2 s); the colour rests then.
pub const FIGHT: u32 = 24;
pub const FIGHT_MS: u64 = 2_000;
/// Over all hair: more than this many writes of ours within `FIGHT_MS` is a fight too.
pub const FIGHT_WRITES: u32 = 400;
/// A fight rests the colours this long; the third fight turns them off for the game's run.
pub const REST_MS: u64 = 30_000;
pub const FIGHTS_MAX: u32 = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Back {
    pub count: u32,
    pub since: u64,
}

impl Back {
    /// The game's own name came back on this hair at `now`. True: a fight.
    pub fn again(&mut self, now: u64) -> bool {
        if self.count == 0 || now.saturating_sub(self.since) > FIGHT_MS {
            self.count = 0;
            self.since = now;
        }
        self.count += 1;
        self.count > FIGHT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_conversions() {
        assert_eq!(rgb(0, 100, 100), [1.0, 0.0, 0.0]);
        assert_eq!(rgb(120, 100, 100), [0.0, 1.0, 0.0]);
        assert_eq!(rgb(-120, 100, 100), [0.0, 0.0, 1.0]);
        assert_eq!(rgb(77, 0, 50), [0.5, 0.5, 0.5]);
        assert_eq!(hsv(255, 0, 0), (0, 100, 100));
        assert_eq!(hsv(0, 0, 255), (240, 100, 100));
        assert_eq!(hsv(128, 128, 128), (0, 0, 50));
        assert_eq!(words(0, 90, 50), "red, medium");
        assert_eq!(words(30, 20, 80), "orange, soft, light");
        assert_eq!(words(0, 0, 50), "grey, medium");
        assert_eq!(words(200, 90, 5), "black");
        assert_eq!(words(0, 0, 99), "white");
    }

    #[test]
    fn lines_round_trip_and_old_lines() {
        let mut spec: Spec = [HairCol::default(); 2];
        assert_eq!(to_lines(&spec), "");
        spec[1] = HairCol { on: true, h: 400, s: 120, v: 30, tip: true, th: 10, ts: 20, tv: 30, streak: 40, ..HairCol::default() };
        clamp(&mut spec[1]);
        let t = to_lines(&spec);
        assert_eq!(t, "haircol 1 1 40 100 30 1 10 20 30 40\n");
        let mut back: Spec = [HairCol::default(); 2];
        assert_eq!(read_line(&t, &mut back), Some(true));
        assert_eq!(back, spec);
        // a five-number line (an older file): tip and streak take their defaults
        let mut old: Spec = [HairCol::default(); 2];
        assert_eq!(read_line("haircol 0 1 200 50 50", &mut old), Some(true));
        assert_eq!((old[0].on, old[0].h, old[0].tip, old[0].th, old[0].streak), (true, 200, false, 45, 0));
        assert_eq!(read_line("haircol 5 1 1 1 1", &mut old), Some(false));
        assert_eq!(read_line("face eye_s 0.1", &mut old), None);
    }

    #[test]
    fn stops_and_ramps() {
        let c = HairCol { on: true, h: 0, s: 100, v: 100, ..HairCol::default() };
        let s = stops(&c);
        assert_eq!(s[0][0], [1.0, 0.0, 0.0]);
        assert_eq!(s[1][0], s[0][0], "no streaks: every strand kind the same");
        let streaky = stops(&HairCol { streak: 100, ..c });
        assert!(streaky[1][0][1] > 0.0 && streaky[2][0][0] < 1.0, "lighter and darker strands");
        let (px, avg) = bake_ramp(&s[0]);
        assert!(px.iter().all(|p| *p == 0xFF00_00FF), "{px:08x?}");
        assert_eq!(avg, 0xFF00_00FF);
        // a root-to-tip ramp runs from the root colour to the tip colour
        let two = stops(&HairCol { on: true, h: 0, s: 0, v: 0, tip: true, th: 0, ts: 0, tv: 100, streak: 0, ..HairCol::default() });
        let (px, _) = bake_ramp(&two[0]);
        assert_eq!((px[0], px[15]), (0xFF00_0000, 0xFFFF_FFFF));
        assert!(px.windows(2).all(|w| (w[0] & 0xFF) <= (w[1] & 0xFF)));
        // Highlight (ramp 1) & Lowlight (ramp 2) blend toward independent hues
        let adv = stops(&HairCol {
            on: true,
            h: 0,
            s: 0,
            v: 10,
            hl: true,
            hlh: 180,
            hls: 100,
            hlv: 100,
            lo: true,
            loh: 240,
            los: 100,
            lov: 80,
            streak: 100,
            ..HairCol::default()
        });
        assert!(adv[1][0][1] > 0.8 && adv[1][0][2] > 0.8, "cyan highlight on ramp 1");
        assert!(adv[2][0][2] > 0.6 && adv[2][0][0] < 0.2, "blue lowlight on ramp 2");
    }

    #[test]
    fn config_defaults_on() {
        assert!(parse_config(""));
        assert!(parse_config("hair_colour = on"));
        assert!(!parse_config("hair_colour = off # not now"));
        assert!(parse_config("# hair_colour = off"));
        assert_eq!(HairCol::default(), DEFAULT_COL);
    }

    #[test]
    fn lead_files_round_trip() {
        let mut l = LeadLook::default();
        assert_eq!(lead_from_text(&lead_to_text(&l)), (l, 0));
        l.kept[0] = HairCol { on: true, h: 300, s: 70, v: 60, tip: true, th: 50, ts: 60, tv: 90, streak: 25, ..HairCol::default() };
        l.worn[1] = HairCol { on: true, h: 20, ..HairCol::default() };
        let t = lead_to_text(&l);
        assert!(t.contains("kept haircol 0 1 300 70 60 1 50 60 90 25\n"), "{t}");
        assert!(t.contains("worn haircol 1 1 20 85 65 0 45 70 85 0\n"), "{t}");
        assert_eq!(lead_from_text(&t), (l, 0));
        let (_, bad) = lead_from_text("kept haircol 7 1 1 1 1\nnonsense\nworn face x 1\n");
        assert_eq!(bad, 3);
        assert_eq!(file_name(LUCIA), "villain-wear-haircol-lucia.txt");
        assert_eq!(lead_of_model(LUCIA_MODEL), Some(LUCIA));
        assert_eq!(lead_of_model(1), None);
    }

    #[test]
    fn try_keep_wear_per_lead() {
        // one test drives the shared state (other tests leave it alone)
        {
            let mut g = lock();
            g.enabled = true;
            g.edit_lead = None;
            g.leads = [LeadLook::default(); LEADS];
            g.trial = None;
        }
        let red = HairCol { h: 0, s: 90, v: 50, ..HairCol::default() };
        assert!(!ui_try(0, red), "no copy of a lead: nothing to edit");
        lock().edit_lead = Some(LUCIA);
        assert!(ui_try(0, red));
        {
            let g = lock();
            assert!(g.has_trial());
            assert!(g.wanted(true, LUCIA)[0].on, "the copy shows the trial");
            assert!(!g.wanted(true, JASON)[0].on, "Jason's copy does not");
            assert!(!g.wanted(false, LUCIA)[0].on, "Lucia's own ped keeps hers until Wear");
        }
        let rev = lock().rev;
        assert!(ui_keep());
        assert_eq!(lock().rev, rev + 1);
        assert!(!lock().has_trial());
        assert!(commit_wear(LUCIA));
        assert!(!commit_wear(LUCIA), "nothing new to wear");
        assert!(lock().wanted(false, LUCIA)[0].on);
        assert!(!lock().wanted(false, JASON)[0].on, "per lead");
        // the game colour: tried, kept, worn
        assert!(ui_game_colour(0));
        assert!(lock().has_trial());
        assert!(!lock().wanted(true, LUCIA)[0].on);
        assert!(ui_drop_trial());
        assert!(lock().wanted(true, LUCIA)[0].on, "dropped: the kept colour again");
        assert!(ui_game_colour(0) && ui_keep() && commit_wear(LUCIA));
        assert!(!spec_any(&lock().wanted(false, LUCIA)));
        let mut g = lock();
        g.enabled = false;
        g.edit_lead = None;
        g.leads = [LeadLook::default(); LEADS];
    }

    #[test]
    fn record_images_lay_out_as_the_game_reads_them() {
        let n = names(1, 0);
        assert_ne!(n.set, names(2, 0).set);
        assert_ne!(n.set, names(1, 1).set);
        assert_eq!(all_set_names().len(), SLOTS * TARGETS);
        let mut curve = [0u8; CURVE_LEN];
        curve[0] = 7;
        let c = HairCol { on: true, h: 0, s: 100, v: 100, ..HairCol::default() };
        let (ramps, set) = colour_images(&n, &c, &curve);
        let u = |b: &[u8], o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        for (r, img) in ramps.iter().enumerate() {
            assert_eq!(u(img, 0), n.ramps[r], "key");
            assert_eq!(u(img, RAMP_REC), n.ramps[r], "record name");
            assert_eq!(f32::from_bits(u(img, RAMP_REC + R_STOPS)), 1.0, "stop 0 red");
            assert_eq!(img[RAMP_REC + R_CURVE], 7, "the game's curve");
            assert_eq!(u(img, RAMP_REC + R_PX), 0xFF00_00FF);
            assert_eq!(u(img, RAMP_REC + R_AVG), 0xFF00_00FF);
            assert_eq!(u64::from_le_bytes(img[RAMP_NEXT..RAMP_NEXT + 8].try_into().unwrap()), 0, "next written on entry");
            assert!(RAMP_REC + R_PX + 64 <= RAMP_REC + 0xF0 && RAMP_REC + 0xF0 <= RAMP_NEXT);
        }
        assert_eq!(u(&set, 0), n.set);
        assert_eq!(u(&set, SET_REC), n.set);
        for r in 0..4 {
            assert_eq!(u(&set, SET_REC + S_RAMPS + r * 4), n.ramps[r]);
        }
        assert_eq!(u(&set, SET_REC + S_AVG), 0xFF00_00FF);
        assert!(SET_REC + 0x18 <= SET_NEXT);
        assert_eq!(set_avg(&[0xFF00_0000, 0xFF00_0000, 0xFF00_0000, 0xFF00_0000]), 0xFF00_0000);
    }

    #[test]
    fn tables_capacity_places_and_guard() {
        assert_eq!(bucket(10, 4), 2);
        assert_eq!(bucket(0xFFFF_FFFF, 7), (0xFFFF_FFFFu32 % 7) as usize);
        assert!(table_ok(0x1_0000, 16) && !table_ok(0x1_0004, 16) && !table_ok(0x1_0000, 8) && !table_ok(0x1000, 64));
        assert!(capacity_ok(100, 64, 10) && !capacity_ok(250, 64, 10) && !capacity_ok(0, 8, 1));
        assert_eq!(target_of_place(0x864B_03AE), Some(0));
        assert_eq!(target_of_place(0x7751_84B7), Some(1));
        assert_eq!(target_of_place(0x1234), None);
        assert_eq!(slot_of(true, LUCIA), SLOT_COPY);
        assert_eq!(slot_of(false, JASON), 1);
        assert_eq!(slot_of(false, LUCIA), 2);
        // the stock ramp check: the game's black bakes as ours
        let st = [[18.0 / 255.0, 18.0 / 255.0, 18.0 / 255.0, 0.0]; 4];
        let (px, _) = bake_ramp(&st.map(|s| [s[0], s[1], s[2]]));
        assert!(stock_matches(&st, &px));
        let mut off = px;
        off[3] ^= 0x08;
        assert!(!stock_matches(&st, &off));
        assert!(!stock_matches(&[[0.5, 0.5, 0.5, 0.0]; 4], &px));
        // the flicker guard: changes of clothes never get there, a fight does
        let mut b = Back::default();
        for i in 0..FIGHT {
            assert!(!b.again(u64::from(i) * 300), "one change every 0.3 s");
        }
        let mut f = Back::default();
        let hits = (0..=FIGHT).filter(|i| f.again(1_000 + u64::from(*i) * 50)).count();
        assert_eq!(hits, 1);
    }
}
