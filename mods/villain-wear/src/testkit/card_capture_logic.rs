//! Pure logic of the game-native card capture (findings/CI-card-capture.md); the game, Direct3D and file side is
//! `card_capture.rs` (driver glue, worker) and `testkit/card_grab.rs` (the frame copy). Std only, host-tested by
//! `card-capture-pure/` (`cargo +1.98.1 test --offline`).
//!
//! * `Config`: `card_capture = on|off` (default off), `card_capture_order = demand|catalog` (default demand),
//!   `card_capture_idle_s` (default 60; the overnight script may set 6).
//! * `crop_box`: the box of the game's frame where the section camera puts the framed body part.
//! * `to_rgba`, `downscale`, `mean_abs_diff`, `changed_frac`, `luma_std`: pixels and checks.
//! * `Queue`: what to capture next: cards on screen, then the open card's other variations and hovered items, then
//!   the rest of the catalog (grouped by camera view so the camera moves rarely); within each of those tiers an item of
//!   the view the camera shows now goes first.
//! * `mean_luma`: the exposure settle after a view change (owner 12-10 run 14: "the lighting seems like it keeps
//!   changing"): consecutive frames are compared until their mean luminance agrees (bounded), then the shot.
//! * Ported from Modmee thumbcap.cpp and thumbs.inc (KLVS, Z-ROX), GPL-3.0-or-later (findings/CZ-modmee-port.md):
//!   `is_black` (a frame whose mean channel value is below 3 is black: no picture is better), the retake of a black
//!   picture twice at most (`MAX_RETAKES`), and the readiness floor after the copy is read back wearing the piece
//!   (`card_capture_settle_ms`, Modmee's `seen_wait` + `floor`). Our own addition in the same spirit: a picture much
//!   darker than its view's base is taken again too (the light had not settled), and the optional texture-streaming
//!   check `card_capture_stream_check` (a pair whose second frame is sharper than the first is not settled: mips are
//!   still streaming in).
//! * `Driver`: the state machine run on the UI thread. It only ever asks for a pick on the preview copy (the takeover
//!   refuses the player), a camera view, a frame copy, or that its own pick be taken off. Any owner input, a closed
//!   menu, a missing copy or camera, or a model change releases everything at once.

use std::collections::{HashMap, HashSet};

/// Stored picture size (4:5, the card plate's picture; ui `capture_cache::CARD_W/H`).
pub const CARD_W: u32 = 96;
pub const CARD_H: u32 = 120;
/// Size a saved card is stored at: twice the checked size, about one picture pixel per screen pixel on a card.
pub const HD_W: u32 = 2 * CARD_W;
pub const HD_H: u32 = 2 * CARD_H;
pub use crate::cam_frame::CROP_H;

/// The owner has not touched the menu for this long before capture starts or resumes (default of
/// `card_capture_idle_s`; owner 12-10 run 14: the 6 s of before cycled items under the owner, "hair keeps flickering").
pub const IDLE_MS: u64 = 60_000;
/// Bounds of `card_capture_idle_s`.
pub const IDLE_MIN_S: u64 = 1;
pub const IDLE_MAX_S: u64 = 3_600;
/// Exposure settle after a view change (or a fresh start): frames this far apart ...
pub const EXPO_GAP_MS: u64 = 200;
/// ... agree when their mean luminance (0..255) differs by at most this ...
pub const EXPO_TOL: f32 = 0.75;
/// ... this many times in a row ...
pub const EXPO_STABLE_N: u8 = 1;
/// ... and after this long the shot goes ahead anyway (logged; the pair check still guards the shot).
pub const EXPO_MAX_MS: u64 = 2_500;
/// The copy shows the asked state (item on, or our item off) and nothing on it changed for this long.
pub const SETTLE_MS: u64 = 2_500;
/// The camera view was changed at least this long ago (the section camera eases about 0.3 per frame).
pub const VIEW_SETTLE_MS: u64 = 500;
/// The section camera's eased framing has not moved for this long (`Inputs::cam_still_since`). Run 12 (12-10
/// 20:38, three "base head failed (unstable)" in a row): the camera followed the head bone, which the copy's idle
/// animation sways by a few cm (probe scene_cam x -20.489..-20.555, y 30.586..30.632 between 1 s samples, rotation
/// fixed), so the whole picture slid by several card pixels between the two frames of every pair. While the driver
/// captures, the camera now holds its framing (`section_cam::hold`) and the shot waits for it to stand still.
pub const CAM_STILL_MS: u64 = 250;
/// Between the two frames of a stability pair.
pub const PAIR_GAP_MS: u64 = 150;
/// Asked state never showed (the takeover skips a refused item itself and says so earlier).
pub const WAIT_TIMEOUT_MS: u64 = 6_000;
/// A frame copy that never came back (overlay not drawing, ring busy).
pub const GRAB_TIMEOUT_MS: u64 = 2_000;
/// Consecutive lost frame copies before capture switches itself off for the session.
pub const MAX_GRAB_TIMEOUTS: u32 = 5;
/// Consecutive base shots that failed before capture switches itself off for the session.
pub const MAX_BASE_FAILS: u32 = 3;
/// Views given up (base never settled) before the whole capture stops: one bad view is the view, more is the scene.
pub const MAX_VIEWS_GIVEN_UP: usize = 3;
/// Failed attempts per item and body before it is left for this session.
pub const MAX_TRIES: u8 = 2;
/// Frame pairs per shot before the shot is given up as unstable.
pub const MAX_PAIRS: u8 = 4;
/// Two frames of a pair agree: mean absolute RGB difference at card size below this (0..255) ...
pub const STABLE_MEAN: f32 = 2.5;
/// ... or, at a quarter of card size (`LOW_W` x `LOW_H`, 4x4 card pixels per cell, which also averages TAA noise
/// and the idle breathing of hair and cloth edges away), the mean difference is below `STABLE_LOW_MEAN` and fewer
/// than `STABLE_LOW_FRAC` of the cells changed by more than `STABLE_LOW_THR`. A camera still moving or the
/// picture sliding changes most cells; an item or texture still loading changes a block of them strongly; both stay
/// refused.
pub const LOW_W: u32 = CARD_W / 4;
pub const LOW_H: u32 = CARD_H / 4;
pub const STABLE_LOW_MEAN: f32 = 3.0;
pub const STABLE_LOW_THR: u8 = 32;
pub const STABLE_LOW_FRAC: f32 = 0.02;
/// ... or a slow, even brightness drift (12-12 overnight: neck base refused 3 times at low 3.1..5.1 with 0.0..0.1% of
/// cells changed, time held at 0.05 while light still shifts): almost no cell changed strongly and the low mean below
/// `DRIFT_LOW_MEAN`. Motion and loading still change many cells strongly (face unfrozen: 6.8..51.5%).
pub const DRIFT_LOW_MEAN: f32 = 6.0;
pub const DRIFT_LOW_FRAC: f32 = 0.005;
/// Item vs base: a pixel changed when a channel differs by more than this ...
pub const CHANGE_THR: u8 = 24;
/// ... and the item counts as not visible when fewer than this share of pixels changed.
pub const VISIBLE_FRAC: f32 = 0.004;
/// A frame whose luma spread is below this is blank (black loading frame, faded screen).
pub const BLANK_STD: f32 = 2.0;
/// Ported from Modmee thumbcap.cpp `shrink` (KLVS, Z-ROX): a picture whose mean channel value (0..255) is below this
/// is black (the copy not drawn in that frame, a loading screen, a refused grab).
pub const BLACK_MEAN: f32 = 3.0;
/// Ported from Modmee thumbs.inc `g_tb_again` (KLVS, Z-ROX): a black picture is taken again, twice at most; after
/// that the item fails (no picture is better than a black one).
pub const MAX_RETAKES: u8 = 2;

/// `card_capture_dir`: a plain folder name beside the DLL (letters, digits, `-_.`, not starting with `.`); anything else
/// (a path, `..`, empty) is ignored and the usual folder is used.
pub fn staging_dir(v: Option<&str>) -> Option<String> {
    let v = v?.trim();
    (!v.is_empty() && !v.starts_with('.') && v.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))).then(|| v.to_string())
}
/// An item picture whose mean luma is below this share of its view's base is taken again (within `MAX_RETAKES`, the
/// exposure settling first): Modmee found the first pictures after a camera move dark (thumbs.inc `cam_first`, "the
/// view had not taken the light yet"). After the retakes it is saved all the same (a black mask is dark by design).
pub const DARK_FRAC: f32 = 0.5;
/// Bounds of `card_capture_settle_ms` (the default is `SETTLE_MS`; Modmee's readiness is 0.5 s seen + 0.15 s floor).
pub const SETTLE_MIN_MS: u64 = 150;
pub const SETTLE_MAX_MS: u64 = 10_000;
/// Texture-streaming check (`card_capture_stream_check = on`): the second frame of a pair is "sharper" when its
/// `detail` exceeds the first's by more than this share plus `DETAIL_ABS`; such a pair is not settled.
pub const DETAIL_RISE: f32 = 0.04;
pub const DETAIL_ABS: f32 = 0.3;
/// `card_capture_fast`: the settle after the item showed (Modmee readiness floor 0.15 s) ...
pub const FAST_SETTLE_MS: u64 = 150;
/// ... and stable pairs in a row (two frames `PAIR_GAP_MS` apart agree, and not still sharpening).
pub const FAST_STABLE_RUN: u8 = 1;

pub use crate::view_code::*;

/// The view code a tattoo job gets from the parlor plan: `LUCIA_BIT` when it is shown on Lucia (`on_lucia`), else
/// without it; codes of other jobs unchanged.
pub fn parlor_code(code: Code, on_lucia: bool) -> Code {
    if code & PARLOR_BIT == 0 {
        return code;
    }
    if on_lucia {
        code | LUCIA_BIT
    } else {
        code & !LUCIA_BIT
    }
}

/// The index's variation column for a card taken on the Mandy parlor copy (owner 12-11: Lucia's tattoo catalog, marked
/// "shown on Mandy"): the catalog's label with the note, cut to the column's 64 bytes keeping the note whole.
pub fn shown_on(variation: Option<String>, model: &str) -> Option<String> {
    let note = format!("shown on {model}");
    let Some(v) = variation.filter(|v| !v.is_empty()) else { return Some(note) };
    let room = 64usize.saturating_sub(note.len() + 3);
    let mut cut = String::new();
    for ch in v.chars() {
        if cut.len() + ch.len_utf8() > room {
            break;
        }
        cut.push(ch);
    }
    Some(format!("{} ({note})", cut.trim_end()))
}

/// The body key the capture files its cards under and picks its gender filter / framing from. Normally the played ped's
/// model. With the partner diagnostic (`card_capture_target = partner`) the copy is the other lead's model while the
/// player stays the played lead, so the copy's own model is the body (12-13 run8b: Jason copy filed under Lucia's key,
/// female items worn on him, gender framing of the wrong body). A parlor copy stays the player's key.
pub fn capture_body(player: Option<u64>, copy_model: u64, copy_is_ours: bool, parlor: bool, partner_diag: bool) -> Option<u64> {
    if partner_diag && copy_is_ours && !parlor && copy_model != 0 {
        Some(copy_model)
    } else {
        player
    }
}

/// The catalog gender filter the capture applies for a body (`probe_logic::body_of_model`). It stays on with the
/// partner diagnostic too: clothing has no cross-body remesh yet, so a female shoe on Jason's copy is the female mesh
/// stretched over his rig (owner 12-17: "gender filter on for clothing, off for hair"). Hair is exempt per job
/// (`cross_body_ok`), since the mesh patch store retargets hair to both bodies.
pub fn capture_gender(body_gender: u8) -> u8 {
    body_gender
}

/// Categories captured on both bodies whatever their catalog gender: hair and facial hair have cross-body mesh
/// patches (`villain-wear-meshpatch`, 12-13 cross-body remesh), hair colour is a tint on whatever hair is worn.
pub fn cross_body_ok(category: &str) -> bool {
    matches!(category, "Hairstyles" | "Facial Hair" | "Hair Color")
}

/// Close-up views (ear, wrist, hand): idle motion fills a bigger share of the picture, so a pair is also settled at
/// the looser `CLOSE_*` measures (owner 12-11: five "unstable" failures at hand, ear and wrist).
pub fn close_up(code: Code) -> bool {
    matches!(code_view(code), V_EAR | V_WRIST | V_HAND | V_FACE)
}
pub const CLOSE_LOW_MEAN: f32 = 5.0;
pub const CLOSE_LOW_FRAC: f32 = 0.06;
pub const CLOSE_MEAN: f32 = 4.0;

impl PairDiff {
    /// The close-up measures (`close_up`).
    pub fn stable_close(&self) -> bool {
        self.full < CLOSE_MEAN || (self.low < CLOSE_LOW_MEAN && self.low_changed < CLOSE_LOW_FRAC)
    }
}


// ------------------------------------------------------------------------------------------------------ config

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// Cards on screen, then strip/hovered variations, then the catalog grouped by view.
    Demand,
    /// The catalog in its own order only.
    Catalog,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub on: bool,
    pub order: Order,
    /// The owner has not touched the menu for this long before capture starts or resumes.
    pub idle_ms: u64,
    /// The copy shows the asked state and its worn list has not changed for this long before the shot
    /// (`card_capture_settle_ms`, default `SETTLE_MS`).
    pub settle_ms: u64,
    /// `card_capture_stream_check = on` (default off): a pair that is still sharpening is not settled.
    pub stream_check: bool,
    /// `card_capture_fast = on` (default off, owner 12-11 "speed up the capture"): the settle counts from the item
    /// showing (not from the worn list's read-back), `FAST_SETTLE_MS` unless `card_capture_settle_ms` says otherwise,
    /// the streaming check on, and `FAST_STABLE_RUN` stable pairs in a row before the picture is kept.
    pub fast: bool,
    /// Stable pairs in a row needed (1 normally, `FAST_STABLE_RUN` with `fast`).
    pub stable_run: u8,
    /// `card_capture_prefetch = on` (default off; on with `fast`): while an item is photographed, the next item's look
    /// is built and loaded ahead on the copy's script (Modmee thumbs.inc prefetch).
    pub prefetch: bool,
    /// `card_capture_slow_time_scale` in percent (default 20 = 0.2; 100 = off): the game's time scale while a view that
    /// needs it is photographed (`needs_slow`). Hair keeps moving on face, neck and ear views at normal speed.
    pub slow_pct: u8,
}

/// Default of `card_capture_slow_time_scale` (percent).
pub const SLOW_PCT: u8 = 20;
/// Lowest accepted (the world freeze never goes below 0.05 either: SET_TIME_SCALE(0) locks the scale).
pub const SLOW_MIN_PCT: u8 = 5;

/// The time scale a view is photographed at, None = normal speed. Face, neck and ear always (hair moves there at normal
/// speed and the base never settles, owner 12-14 log B); any other view only after one of its pictures failed as
/// unstable (`escalated`). `pct` 100 = off. Pure: the host applies it through `Action::TimeScale`.
pub fn needs_slow(code: Code, escalated: bool, pct: u8) -> Option<f32> {
    if pct >= 100 {
        return None;
    }
    let always = matches!(code_view(code), V_FACE | V_NECK | V_EAR);
    (always || escalated).then(|| f32::from(pct.max(SLOW_MIN_PCT)) / 100.0)
}

impl Default for Config {
    fn default() -> Config {
        Config { on: false, order: Order::Demand, idle_ms: IDLE_MS, settle_ms: SETTLE_MS, stream_check: false, fast: false, stable_run: 1, prefetch: false, slow_pct: SLOW_PCT }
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
    /// Reads the three keys from villain-wear-render.txt; anything else is someone else's. Returns warnings.
    pub fn parse(text: &str) -> (Config, Vec<String>) {
        let mut c = Config::default();
        let mut w = Vec::new();
        if let Some(v) = value(text, "card_capture") {
            match v.to_ascii_lowercase().as_str() {
                "on" => c.on = true,
                "off" => {}
                _ => w.push(format!("card_capture = {v:?}: on or off; off used")),
            }
        }
        if let Some(v) = value(text, "card_capture_order") {
            match v.to_ascii_lowercase().as_str() {
                "demand" => {}
                "catalog" => c.order = Order::Catalog,
                _ => w.push(format!("card_capture_order = {v:?}: demand or catalog; demand used")),
            }
        }
        if let Some(v) = value(text, "card_capture_idle_s") {
            match v.parse::<u64>() {
                Ok(n) if (IDLE_MIN_S..=IDLE_MAX_S).contains(&n) => c.idle_ms = n * 1000,
                _ => w.push(format!("card_capture_idle_s = {v:?}: {IDLE_MIN_S} to {IDLE_MAX_S}; {} used", IDLE_MS / 1000)),
            }
        }
        if let Some(v) = value(text, "card_capture_fast") {
            match v.to_ascii_lowercase().as_str() {
                "on" => {
                    c.fast = true;
                    c.settle_ms = FAST_SETTLE_MS;
                    c.stream_check = true;
                    c.stable_run = FAST_STABLE_RUN;
                    c.prefetch = true;
                }
                "off" => {}
                _ => w.push(format!("card_capture_fast = {v:?}: on or off; off used")),
            }
        }
        if let Some(v) = value(text, "card_capture_prefetch") {
            match v.to_ascii_lowercase().as_str() {
                "on" => c.prefetch = true,
                "off" => c.prefetch = false,
                _ => w.push(format!("card_capture_prefetch = {v:?}: on or off; off used")),
            }
        }
        if let Some(v) = value(text, "card_capture_settle_ms") {
            match v.parse::<u64>() {
                Ok(n) if (SETTLE_MIN_MS..=SETTLE_MAX_MS).contains(&n) => c.settle_ms = n,
                _ => w.push(format!("card_capture_settle_ms = {v:?}: {SETTLE_MIN_MS} to {SETTLE_MAX_MS}; {SETTLE_MS} used")),
            }
        }
        if let Some(v) = value(text, "card_capture_stream_check") {
            match v.to_ascii_lowercase().as_str() {
                "on" => c.stream_check = true,
                "off" => c.stream_check = false,
                _ => w.push(format!("card_capture_stream_check = {v:?}: on or off; off used")),
            }
        }
        if let Some(v) = value(text, "card_capture_slow_time_scale") {
            match v.parse::<f32>() {
                Ok(x) if x.is_finite() && (f32::from(SLOW_MIN_PCT) / 100.0..=1.0).contains(&x) => c.slow_pct = (x * 100.0).round() as u8,
                _ => w.push(format!("card_capture_slow_time_scale = {v:?}: {} to 1.0 (1.0 = off); {} used", f32::from(SLOW_MIN_PCT) / 100.0, f32::from(SLOW_PCT) / 100.0)),
            }
        }
        (c, w)
    }
}

/// `card_capture_skip = Tattoos, Nails, Underwear` (owner 12-11: run the other blocks while one is not ready): the
/// listed words, lower-cased; empty = none.
pub fn parse_skip(text: &str) -> Vec<String> {
    value(text, "card_capture_skip").map_or_else(Vec::new, |v| v.split(',').map(|w| w.trim().to_ascii_lowercase()).filter(|w| !w.is_empty()).collect())
}

/// A category is skipped when it equals a listed word or contains it ("tattoos" skips every tattoo category).
pub fn skipped(category: &str, skip: &[String]) -> bool {
    let c = category.to_ascii_lowercase();
    skip.iter().any(|w| c == *w || c.contains(w.as_str()))
}

// ------------------------------------------------------------------------------------------------------ frame

/// The box `[left, top, right, bottom]` of a `w x h` frame where the section camera shows its target, 4:5, `CROP_H` of
/// the height. The camera is shifted sideways by `side * dist` along its right axis (section_cam `write_frame`), so the
/// target sits at `0.5 - side / (2 tan(fov/2) aspect)` of the width (vertical lens, findings/CE item 7), mid height.
pub fn crop_box(w: u32, h: u32, side: f32, fov_deg: f32) -> Option<[u32; 4]> {
    if w < 64 || h < 64 || !side.is_finite() || !fov_deg.is_finite() || !(5.0..=90.0).contains(&fov_deg) {
        return None;
    }
    let aspect = w as f32 / h as f32;
    let t = (fov_deg.to_radians() / 2.0).tan();
    let cx = (0.5 - side / (2.0 * t * aspect)) * w as f32;
    let mut ch = (h as f32 * CROP_H).round() as u32;
    let mut cw = (ch as f32 * 4.0 / 5.0).round() as u32;
    if cw > w {
        cw = w;
        ch = (cw as f32 * 5.0 / 4.0).round().min(h as f32) as u32;
    }
    let left = (cx - cw as f32 / 2.0).round().clamp(0.0, (w - cw) as f32) as u32;
    let top = (h - ch) / 2;
    Some([left, top, left + cw, top + ch])
}

/// Tight 4:5 crop around the curled left hand in the nail salon chair camera (centered on all 5
/// fingernails with clean white cushion and above the bottom-left swatch HUD).
pub fn salon_crop_box(w: u32, h: u32) -> Option<[u32; 4]> {
    if w < 64 || h < 64 {
        return None;
    }
    let ch = (h as f32 * 0.56).round() as u32;
    let cw = (ch as f32 * 4.0 / 5.0).round().min(w as f32) as u32;
    let cx = w as f32 * 0.285;
    let cy = h as f32 * 0.42;
    let left = (cx - cw as f32 * 0.5).round().clamp(0.0, (w - cw) as f32) as u32;
    let top = (cy - ch as f32 * 0.5).round().clamp(0.0, (h - ch) as f32) as u32;
    Some([left, top, left + cw, top + ch])
}

/// DXGI formats the copy understands: RGBA8 (27, 28, 29), BGRA8/BGRX8 (87, 88, 90, 91), R10G10B10A2 (23, 24).
pub fn supported(fmt: u32) -> bool {
    matches!(fmt, 23 | 24 | 27 | 28 | 29 | 87 | 88 | 90 | 91)
}

/// 10-bit backbuffers may be HDR10 (PQ) and cannot be told apart by format: captures from them are marked suspect.
pub fn ten_bit(fmt: u32) -> bool {
    matches!(fmt, 23 | 24)
}

/// Tightly packed backbuffer pixels (4 bytes each) to RGBA8 with alpha 255 (backbuffer alpha is meaningless).
pub fn to_rgba(fmt: u32, w: u32, h: u32, src: &[u8]) -> Option<Vec<u8>> {
    let n = (w as usize).checked_mul(h as usize)?;
    if !supported(fmt) || src.len() != n * 4 {
        return None;
    }
    let mut out = vec![0u8; n * 4];
    for (o, s) in out.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        match fmt {
            23 | 24 => {
                let v = u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
                let c = |sh: u32| (((v >> sh) & 1023) * 255 + 511) / 1023;
                o.copy_from_slice(&[c(0) as u8, c(10) as u8, c(20) as u8, 255]);
            }
            87 | 88 | 90 | 91 => o.copy_from_slice(&[s[2], s[1], s[0], 255]),
            _ => o.copy_from_slice(&[s[0], s[1], s[2], 255]),
        }
    }
    Some(out)
}

/// Area-average resize of RGBA8 (exact box weights, separable).
pub fn downscale(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Option<Vec<u8>> {
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 || src.len() != sw as usize * sh as usize * 4 {
        return None;
    }
    // per destination column/row: (first source index, weights)
    let spans = |s: u32, d: u32| -> Vec<(usize, Vec<f32>)> {
        let k = s as f64 / d as f64;
        (0..d)
            .map(|i| {
                let (a, b) = (i as f64 * k, (i + 1) as f64 * k);
                let first = a.floor() as usize;
                let last = (b.ceil() as usize).min(s as usize);
                let ws: Vec<f32> = (first..last).map(|j| ((b.min(j as f64 + 1.0) - a.max(j as f64)) / k) as f32).collect();
                (first, ws)
            })
            .collect()
    };
    let (xs, ys) = (spans(sw, dw), spans(sh, dh));
    let mut mid = vec![0f32; dw as usize * sh as usize * 4];
    for y in 0..sh as usize {
        for (x, (first, ws)) in xs.iter().enumerate() {
            let mut acc = [0f32; 4];
            for (j, wgt) in ws.iter().enumerate() {
                let at = (y * sw as usize + first + j) * 4;
                for c in 0..4 {
                    acc[c] += src[at + c] as f32 * wgt;
                }
            }
            mid[(y * dw as usize + x) * 4..][..4].copy_from_slice(&acc);
        }
    }
    let mut out = vec![0u8; dw as usize * dh as usize * 4];
    for (y, (first, ws)) in ys.iter().enumerate() {
        for x in 0..dw as usize {
            let mut acc = [0f32; 4];
            for (j, wgt) in ws.iter().enumerate() {
                let at = ((first + j) * dw as usize + x) * 4;
                for c in 0..4 {
                    acc[c] += mid[at + c] * wgt;
                }
            }
            for c in 0..4 {
                out[(y * dw as usize + x) * 4 + c] = acc[c].round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    Some(out)
}

/// A card-size picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Small {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

pub fn mean_abs_diff(a: &Small, b: &Small) -> f32 {
    if (a.w, a.h) != (b.w, b.h) || a.px.len() != b.px.len() || a.px.is_empty() {
        return f32::MAX;
    }
    let s: u64 = a.px.chunks_exact(4).zip(b.px.chunks_exact(4)).map(|(p, q)| (0..3).map(|i| p[i].abs_diff(q[i]) as u64).sum::<u64>()).sum();
    s as f32 / (a.px.len() / 4 * 3) as f32
}

/// Share of pixels where any channel differs by more than `thr`.
pub fn changed_frac(a: &Small, b: &Small, thr: u8) -> f32 {
    if (a.w, a.h) != (b.w, b.h) || a.px.len() != b.px.len() || a.px.is_empty() {
        return 1.0;
    }
    let n = a.px.chunks_exact(4).zip(b.px.chunks_exact(4)).filter(|(p, q)| (0..3).any(|i| p[i].abs_diff(q[i]) > thr)).count();
    n as f32 / (a.px.len() / 4) as f32
}

/// The tattoo's own mark on a card against its base (12-13, owner: "OK means the intended tattoo is demonstrably
/// visible"): the card and its base share the view, aim, pose and light, so ink shows as blocks that differ. Returns
/// (blocks of `INK_BLOCK` px whose mean RGB difference exceeds `INK_THR`, the largest block mean, the block count).
pub const INK_BLOCK: u32 = 4;
pub const INK_THR: f32 = 10.0;
pub fn ink_blocks(img: &Small, base: &Small) -> (u32, f32, u32) {
    if (img.w, img.h) != (base.w, base.h) || img.px.len() != base.px.len() || img.w < INK_BLOCK || img.h < INK_BLOCK {
        return (0, 0.0, 0);
    }
    let (bw, bh) = (img.w / INK_BLOCK, img.h / INK_BLOCK);
    let (mut over, mut max) = (0, 0.0f32);
    for by in 0..bh {
        for bx in 0..bw {
            let mut sum = 0u32;
            for y in by * INK_BLOCK..(by + 1) * INK_BLOCK {
                for x in bx * INK_BLOCK..(bx + 1) * INK_BLOCK {
                    let i = ((y * img.w + x) * 4) as usize;
                    sum += (0..3).map(|c| u32::from(img.px[i + c].abs_diff(base.px[i + c]))).sum::<u32>();
                }
            }
            let mean = sum as f32 / (3 * INK_BLOCK * INK_BLOCK) as f32;
            max = max.max(mean);
            if mean > INK_THR {
                over += 1;
            }
        }
    }
    (over, max, bw * bh)
}

/// How much two frames of a stability pair differ (for the verdict and the log).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PairDiff {
    /// Mean absolute RGB difference at card size.
    pub full: f32,
    /// The same at `LOW_W` x `LOW_H`.
    pub low: f32,
    /// Share of the low-resolution cells where a channel differs by more than `STABLE_LOW_THR`.
    pub low_changed: f32,
}

impl PairDiff {
    pub fn stable(&self) -> bool {
        self.full < STABLE_MEAN || (self.low < STABLE_LOW_MEAN && self.low_changed < STABLE_LOW_FRAC) || (self.low < DRIFT_LOW_MEAN && self.low_changed < DRIFT_LOW_FRAC)
    }

    /// The smaller (closer to stable) of two, by the low-resolution measures first.
    fn better(self, o: PairDiff) -> PairDiff {
        if (self.low_changed, self.low, self.full) <= (o.low_changed, o.low, o.full) {
            self
        } else {
            o
        }
    }
}

fn shrink(a: &Small) -> Option<Small> {
    downscale(&a.px, a.w, a.h, LOW_W, LOW_H).map(|px| Small { w: LOW_W, h: LOW_H, px })
}

pub fn pair_diff(a: &Small, b: &Small) -> PairDiff {
    let full = mean_abs_diff(a, b);
    match (shrink(a), shrink(b)) {
        (Some(la), Some(lb)) if full != f32::MAX => PairDiff { full, low: mean_abs_diff(&la, &lb), low_changed: changed_frac(&la, &lb, STABLE_LOW_THR) },
        _ => PairDiff { full: f32::MAX, low: f32::MAX, low_changed: 1.0 },
    }
}

pub fn luma_std(a: &Small) -> f32 {
    let n = (a.px.len() / 4) as f32;
    if n == 0.0 {
        return 0.0;
    }
    let l: Vec<f32> = a.px.chunks_exact(4).map(|p| 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32).collect();
    let m = l.iter().sum::<f32>() / n;
    (l.iter().map(|v| (v - m) * (v - m)).sum::<f32>() / n).sqrt()
}

/// Mean luminance (Rec. 709 weights, 0..255) of a picture; NaN for an empty one.
pub fn mean_luma(a: &Small) -> f32 {
    let n = a.px.len() / 4;
    if n == 0 {
        return f32::NAN;
    }
    a.px.chunks_exact(4).map(|p| 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32).sum::<f32>() / n as f32
}

/// Ported from Modmee thumbcap.cpp `shrink` (KLVS, Z-ROX): the mean of all colour channels is below `BLACK_MEAN`.
pub fn is_black(a: &Small) -> bool {
    let n = a.px.len() / 4;
    if n == 0 {
        return true;
    }
    let sum: u64 = a.px.chunks_exact(4).map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2])).sum();
    (sum as f32 / (3 * n) as f32) < BLACK_MEAN
}

/// Why a picture is taken again (None: keep it): "black" (Modmee's black frame, or no luma spread at all), "dark"
/// (an item far darker than its view's base).
pub fn retake_reason(img: &Small, base: Option<&Small>) -> Option<&'static str> {
    if is_black(img) || luma_std(img) < BLANK_STD {
        return Some("black");
    }
    match base {
        Some(b) if mean_luma(img) < DARK_FRAC * mean_luma(b) => Some("dark"),
        _ => None,
    }
}

/// Fine detail of a picture: mean absolute luma step to the right and downward neighbour (0..255). A texture whose
/// sharper mips stream in raises it; the camera and the copy holding still leave it alone.
pub fn detail(a: &Small) -> f32 {
    let (w, h) = (a.w as usize, a.h as usize);
    if w < 2 || h < 2 || a.px.len() < w * h * 4 {
        return 0.0;
    }
    let l = |x: usize, y: usize| {
        let p = &a.px[(y * w + x) * 4..];
        0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32
    };
    let mut s = 0.0f64;
    for y in 0..h - 1 {
        for x in 0..w - 1 {
            let c = l(x, y);
            s += f64::from((l(x + 1, y) - c).abs() + (l(x, y + 1) - c).abs());
        }
    }
    (s / (2 * (w - 1) * (h - 1)) as f64) as f32
}

/// The second frame of a pair is sharper than the first by more than `DETAIL_RISE` (texture still streaming in).
pub fn sharpening(first: &Small, second: &Small) -> bool {
    let (a, b) = (detail(first), detail(second));
    b > a * (1.0 + DETAIL_RISE) + DETAIL_ABS
}

/// The exposure check's next step: (`streak` of agreeing frame pairs so far, the last frame's mean luma) and a new
/// frame's luma give the new streak; settled once it reaches `EXPO_STABLE_N`.
pub fn expo_step(streak: u8, last: Option<f32>, luma: f32) -> u8 {
    match last {
        Some(l) if luma.is_finite() && l.is_finite() && (luma - l).abs() <= EXPO_TOL => streak.saturating_add(1),
        _ => 0,
    }
}

/// The quality verdict of an item picture: None = ok, else the suspect reason.
pub fn verdict(img: &Small, base: Option<&Small>, fmt: u32) -> Option<&'static str> {
    if luma_std(img) < BLANK_STD {
        return Some("blank");
    }
    if ten_bit(fmt) {
        return Some("ten_bit");
    }
    match base {
        Some(b) if changed_frac(b, img, CHANGE_THR) < VISIBLE_FRAC => Some("not_visible"),
        Some(_) => None,
        None => Some("no_base"),
    }
}

/// Quality verdict for `item`: synthetic whole-outfit cards (e.g. Outfit 0, which matches the copy's base look)
/// skip `not_visible`.
pub fn item_verdict(item: u32, img: &Small, base: Option<&Small>, fmt: u32) -> Option<&'static str> {
    item_verdict_for(item, 0, img, base, fmt)
}

/// Quality verdict for `item` on `view`: tiny nail tips (`NAILS_BIT`) use a `0.0008` (~10 card pixels) visibility floor.
pub fn item_verdict_for(item: u32, view: Code, img: &Small, base: Option<&Small>, fmt: u32) -> Option<&'static str> {
    if luma_std(img) < BLANK_STD {
        return Some("blank");
    }
    if ten_bit(fmt) {
        return Some("ten_bit");
    }
    let min_vis = if view & NAILS_BIT != 0 { 0.0008 } else { VISIBLE_FRAC };
    match base {
        Some(b) if !cac_core::outfits::is_outfit(item) && changed_frac(b, img, CHANGE_THR) < min_vis => Some("not_visible"),
        Some(_) => None,
        None => Some("no_base"),
    }
}

/// Categories whose item sits on bare skin: the picture changing against the base proves nothing there, because the
/// base's own top or bottom comes off whatever the item does (a bra that does not draw still "changes" the card).
pub fn needs_bare_ref(category: &str) -> bool {
    matches!(category, "Bras & Bikini Tops" | "Underwear" | "Bodysuits & Swimsuits")
}

/// Verdict against the bare reference: the same body and view with the item's slot emptied (and the base's own
/// layer off). A card that matches the reference shows no item. `None` when the card is fine or the reference cannot
/// tell (the base itself matches the reference, so removing nothing changed nothing; a card of another size).
pub fn bare_verdict(category: &str, img: &Small, base: &Small, bare: &Small) -> Option<&'static str> {
    if !needs_bare_ref(category) || (img.w, img.h) != (bare.w, bare.h) || (base.w, base.h) != (bare.w, bare.h) {
        return None;
    }
    if changed_frac(base, bare, CHANGE_THR) < VISIBLE_FRAC {
        return None;
    }
    (changed_frac(bare, img, CHANGE_THR) < VISIBLE_FRAC).then_some("not_visible")
}

/// Share of changed pixels (`CHANGE_THR`) below which two cards of `view` count as `same_as_previous` even when
/// `pair_diff.stable()` is true. Tiny subjects (nails, face piercings, rings, ear/wrist/hand/neck close-ups, small
/// tattoos) legitimately change only ~0.1–0.4% of card pixels, which leaves whole-card `pair_diff.full < 2.5`.
fn same_prev_frac(view: Code) -> f32 {
    if view & NAILS_BIT != 0 || matches!(code_view(view), V_FACE | V_EAR | V_HAND | V_WRIST | V_NECK) || view & PARLOR_BIT != 0 {
        0.0008
    } else {
        VISIBLE_FRAC
    }
}

// ------------------------------------------------------------------------------------------------------ queue

/// One catalog item to capture (pack 0: the only pack the takeover equips from).
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub item: u32,
    pub pack: u32,
    /// `section_cam::view_index` of the item's category.
    pub view: Code,
    pub category: String,
    pub variation: Option<String>,
    /// 0 any, 1 male, 2 female (catalog gender).
    pub gender: u8,
    /// Optional capture key body override (e.g. a Protagonist Swap character's model key for Outfit cards).
    pub body_override: Option<u64>,
}

/// (item, pack, body model key): the capture key (ui `capture_cache::Key`).
pub type Key = (u32, u32, u64);

/// One picture per browser card (owner 12-11: "we're not taking a picture of every single color variant"): only the
/// card's lead variation, the one the card shows by default (`cac_ui::models::Model::items[0]`), keeps its job; the
/// card's other variations are swatches on it and get none. A pattern the browser shows as its own card is that
/// card's lead and keeps its picture. Job order (the catalog's) is kept; `cards` = each card's items, lead first.
pub fn lead_jobs(jobs: Vec<Job>, cards: &[(&[u32], &[String])]) -> Vec<Job> {
    let leads: HashSet<u32> = cards.iter().filter_map(|(items, labels)| card_lead(items, labels)).collect();
    jobs.into_iter().filter(|j| leads.contains(&j.item)).collect()
}

/// The one variation of a card that gets a picture: its lead (`items[0]`), except on a tattoo card that comes as
/// Outline / Shaded / Colored, where the Colored one does (owner 12-11: "only take a picture of the colored variation
/// for the ones that have outline/shaded/colored variations"; the browser falls back to it for the other two).
pub fn card_lead(items: &[u32], labels: &[String]) -> Option<u32> {
    let low: Vec<String> = labels.iter().map(|l| l.to_ascii_lowercase()).collect();
    let coloured = |l: &str| l.contains("colored") || l.contains("coloured") || l.split(|c: char| !c.is_ascii_alphabetic()).any(|w| w == "color" || w == "colour");
    let tiered = low.iter().any(|l| l.contains("outline") || l.contains("shaded"));
    if tiered {
        if let Some(i) = low.iter().position(|l| coloured(l)) {
            return items.get(i).copied();
        }
    }
    items.first().copied()
}

pub struct Queue {
    jobs: Vec<Job>,
    by_item: HashMap<u32, usize>,
    /// Job indices sorted by (view, catalog position): the background fill of `Order::Demand`.
    by_view: Vec<usize>,
    done: HashSet<Key>,
    tries: HashMap<Key, u8>,
    /// (body, view) whose base never settled: its cards are left out for this session (12-14 overnight: a head
    /// tattoo's Face view switched the whole capture off, every batch).
    given_up: HashSet<(u64, Code)>,
}

fn view_sort_key(c: Code) -> (u8, Code) {
    let block = if c & NAILS_BIT != 0 {
        3
    } else if c & PARLOR_BIT != 0 {
        if c & LUCIA_BIT != 0 { 2 } else { 1 }
    } else {
        0
    };
    (block, c)
}

impl Queue {
    /// `jobs` in catalog order; a repeated item keeps its first job.
    pub fn new(jobs: Vec<Job>) -> Queue {
        let mut by_item = HashMap::new();
        let mut kept = Vec::new();
        for j in jobs {
            if let std::collections::hash_map::Entry::Vacant(e) = by_item.entry(j.item) {
                e.insert(kept.len());
                kept.push(j);
            }
        }
        let mut by_view: Vec<usize> = (0..kept.len()).collect();
        by_view.sort_by_key(|&i| (view_sort_key(kept[i].view), i));
        Queue { jobs: kept, by_item, by_view, done: HashSet::new(), tries: HashMap::new(), given_up: HashSet::new() }
    }

    pub fn len(&self) -> usize {
        self.jobs.len()
    }

    /// A job known only after the start (the Outfits cards, read from the game with the model); a repeated item is
    /// left as it was. Returns whether it was added.
    pub fn add(&mut self, j: Job) -> bool {
        if self.by_item.contains_key(&j.item) {
            return false;
        }
        let i = self.jobs.len();
        self.by_item.insert(j.item, i);
        let at = self.by_view.partition_point(|&k| (view_sort_key(self.jobs[k].view), k) < (view_sort_key(j.view), i));
        self.jobs.push(j);
        self.by_view.insert(at, i);
        true
    }

    /// Replaces all queued outfit jobs with `outfits` (e.g. when switching models or Protagonist Swap characters)
    /// so stale outfit IDs and `body_override` keys never linger. Returns the number of outfit jobs now queued.
    pub fn replace_outfits(&mut self, outfits: Vec<Job>) -> usize {
        self.jobs.retain(|j| !cac_core::outfits::is_outfit(j.item) || cac_core::mat_override::preset_of(j.item).is_some());
        let mut seen: HashSet<u32> = self.jobs.iter().map(|j| j.item).collect();
        let mut added = 0usize;
        for j in outfits {
            if seen.insert(j.item) {
                self.jobs.push(j);
                added += 1;
            }
        }
        self.by_item.clear();
        for (i, j) in self.jobs.iter().enumerate() {
            self.by_item.insert(j.item, i);
        }
        self.by_view = (0..self.jobs.len()).collect();
        let jobs = &self.jobs;
        self.by_view.sort_by_key(|&i| (view_sort_key(jobs[i].view), i));
        added
    }

    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }

    pub fn mark_done(&mut self, k: Key) {
        self.done.insert(k);
    }

    pub fn is_done(&self, k: Key) -> bool {
        self.done.contains(&k)
    }

    /// One failed attempt; returns the attempts so far.
    pub fn fail(&mut self, k: Key) -> u8 {
        let n = self.tries.entry(k).or_insert(0);
        *n = n.saturating_add(1);
        *n
    }

    /// Leaves out every card of `view` for `body` (its base never settled); returns the views given up so far.
    pub fn give_up_view(&mut self, body: u64, view: Code) -> usize {
        self.given_up.insert((body, view));
        self.given_up.len()
    }

    fn eligible(&self, i: usize, body: u64, gender: u8, skip: &dyn Fn(u32) -> bool) -> bool {
        let j = &self.jobs[i];
        if self.given_up.contains(&(body, j.view)) {
            return false;
        }
        let key_body = j.body_override.unwrap_or(body);
        let k = (j.item, j.pack, key_body);
        !self.done.contains(&k) && self.tries.get(&k).copied().unwrap_or(0) < MAX_TRIES && (gender == 0 || j.gender == 0 || j.gender == gender || cross_body_ok(&j.category)) && !skip(j.item)
    }

    /// The next job for `body`: with `Order::Demand` the items on screen (in drawing order), then the strip and hovered
    /// items (newest first), then the catalog grouped by view; with `Order::Catalog` the catalog in order. Items not
    /// in the catalog are ignored. `skip` = the game refused the item for this body (fit table).
    ///
    /// `cur_view`: the view the camera shows now. Within each tier (on screen, strip, the fill) an item of that view
    /// goes first, so the camera changes view only when a tier has nothing left for it (owner 12-10 run 14).
    pub fn next(&self, body: u64, gender: u8, order: Order, cur_view: Option<Code>, visible: &[u32], strip: &[u32], skip: &dyn Fn(u32) -> bool) -> Option<Job> {
        let ok = |i: usize| self.eligible(i, body, gender, skip);
        let same = |i: usize| cur_view.is_some_and(|v| self.jobs[i].view == v);
        let pick = |i: usize| Some(self.jobs[i].clone());
        // the first eligible of `it`, one of the current view if there is one
        let first = |it: &mut dyn Iterator<Item = usize>| -> Option<usize> {
            let mut any = None;
            for i in it {
                if ok(i) {
                    if same(i) {
                        return Some(i);
                    }
                    any = any.or(Some(i));
                }
            }
            any
        };
        if order == Order::Demand {
            for tier in [visible, strip] {
                if let Some(i) = first(&mut tier.iter().filter_map(|it| self.by_item.get(it).copied())) {
                    return pick(i);
                }
            }
            return first(&mut self.by_view.iter().copied()).and_then(pick);
        }
        first(&mut (0..self.jobs.len())).and_then(pick)
    }

    /// New view codes from `f` (the parlor plan: `parlor_code`), the view grouping sorted again. Returns how many
    /// changed.
    pub fn retag(&mut self, f: &dyn Fn(&Job) -> Code) -> usize {
        let mut n = 0;
        for j in &mut self.jobs {
            let c = f(j);
            if c != j.view {
                j.view = c;
                n += 1;
            }
        }
        let jobs = &self.jobs;
        self.by_view.sort_by_key(|&i| (view_sort_key(jobs[i].view), i));
        n
    }

    /// Jobs still to do for this body (for the log); `skip` items (unwearable, hidden) are not counted, as `next` does not offer them.
    pub fn remaining(&self, body: u64, gender: u8, skip: &dyn Fn(u32) -> bool) -> usize {
        (0..self.jobs.len()).filter(|&i| self.eligible(i, body, gender, skip)).count()
    }

    /// Some job with `PARLOR_BIT` (a tattoo card) is still to do for this body: the Mandy parlor copy is made only then
    /// (owner 12-11 run 37: Mandy for tattoo card captures only).
    /// `never`: items the capture will not take (the game refused or dropped them): not left, so the parlor copy is let
    /// go once only those remain (12-13: 142 such jobs kept her copy and its holds for the whole session).
    pub fn tattoos_left(&self, body: u64, gender: u8, never: &dyn Fn(u32) -> bool) -> bool {
        (0..self.jobs.len()).any(|i| self.jobs[i].view & PARLOR_BIT != 0 && self.eligible(i, body, gender, never))
    }
}

// ------------------------------------------------------------------------------------------------------ driver

/// What the takeover shows on the preview copy, as published by the game thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TkState {
    /// Nothing of the menu's on the copy (its base outfit), or base pieces being put back.
    Idle,
    Requesting(u32),
    Showing(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tk {
    pub state: TkState,
    /// When the state, the item or the copy's worn list last changed (driver clock, ms).
    pub since: u64,
    /// When the state, the item or the copy last changed, the worn list left out (`card_capture_fast`: the takeover
    /// reads the worn list back one 500 ms tick after it showed the item; the picture does not wait for that).
    pub shown: u64,
    /// The capture guard (owner 12-11: cards saved without the item on the copy): whether the copy's worn list, read
    /// the same tick, holds the shown item (Some(true) also for a whole look, which is no worn item). None = unread.
    pub worn: Option<bool>,
}

/// The capture guard: how long after the item showed the worn list may still lack it (the game's dress job lands a
/// tick later; live 12-10/11: 19 % of first readbacks lacked a good item) before the dress is retried once.
pub const NOT_WORN_GRACE_MS: u64 = 800;

/// A frame copy, converted and shrunk to card size by the worker (None = the copy failed).
#[derive(Clone, Debug, PartialEq)]
pub struct Grab {
    pub seq: u32,
    pub img: Option<Small>,
    /// `[x, y, w, h]` of the box in backbuffer pixels.
    pub crop: [u32; 4],
    pub fmt: u32,
    /// The same picture at `HD_W` x `HD_H`, the size a saved card is stored at (the checks use `img`).
    pub hd: Option<Small>,
    /// The box at full backbuffer size, kept beside the cards until the card pack is approved (owner 12-16).
    pub full: Option<std::sync::Arc<Small>>,
}

pub struct Inputs<'a> {
    pub now: u64,
    pub menu_open: bool,
    /// Input this tick, or a takeover pick the driver did not write (the owner hovered or kept something).
    pub owner_active: bool,
    /// Identity of the preview copy when it stands, is the takeover's target and the takeover runs (no model change).
    pub copy: Option<u64>,
    /// The copy's model key.
    pub body: Option<u64>,
    /// 0 unknown, 1 male, 2 female.
    pub gender: u8,
    pub section_active: bool,
    /// Since when the section camera's framing has stood still (driver clock; None = moving or not drawing).
    pub cam_still_since: Option<u64>,
    pub tk: Tk,
    /// Items the takeover gave up on since the last tick (skip, misfit).
    pub failed: &'a [u32],
    pub grab: Option<Grab>,
    pub visible: &'a [u32],
    pub strip: &'a [u32],
    pub skip: &'a dyn Fn(u32) -> bool,
    /// The copy holds the pose the current view code asks for (the nail pose for `NAILS_BIT`); always true otherwise.
    pub pose_ready: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Capture {
    pub job: Job,
    pub body: u64,
    pub img: Small,
    pub full: Option<std::sync::Arc<Small>>,
    pub crop: [u32; 4],
    pub fmt: u32,
    /// None = ok, else the suspect reason.
    pub qc: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Show this item on the copy (written as a takeover pick).
    Pick(u32),
    /// Take the current pick off the copy. `only_ours`: only when the latest pick is still the driver's.
    Clear { only_ours: bool },
    /// Section camera view override (None = the owner's section again).
    View(Option<Code>),
    /// The owner's camera turn and zoom back to none (canonical framing).
    ResetOrbit,
    /// The held framing is taken again from where the copy stands now (once per card, just before its shot), so an
    /// idle sway between cards does not move the face in the picture (owner 12-16).
    Reaim,
    /// Copy the box of the next presented frame (sequence number).
    Grab(u32),
    /// Load this item's look ahead (the next card), while the current one is photographed (`card_capture_prefetch`).
    Prefetch(u32),
    Save(Capture),
    Log(String),
    /// The game's time scale for the pictures of the current view: Some(x) slow, None = back to the configured one.
    /// Always None again when the view is given back (view change, pause, stop).
    TimeScale(Option<f32>),
    /// The game would not keep this item on the copy for this body (`MAX_TRIES` attempts, each `item_not_worn` or
    /// `takeover_refused`): remembered across runs so later runs skip it (owner 12-13: failed cards left the copy
    /// half dressed on screen every run). The browser still shows the item.
    Unwearable { item: u32, body: u64 },
}

/// A final failure that means the game does not draw the item on this body (dropped, refused, or worn but invisible), not a picture problem.
pub fn means_unwearable(why: &str) -> bool {
    matches!(why, "item_not_worn" | "takeover_refused" | "not_visible")
}

#[derive(Clone, Debug, PartialEq)]
enum Target {
    /// The copy in its base outfit, for this view: what each item is compared with.
    Base(Code),
    Item(Job),
}

#[derive(Clone, Debug, PartialEq)]
enum St {
    Idle,
    Wait { t: Target, at: u64 },
    /// Exposure settle: frames `EXPO_GAP_MS` apart until their mean luminance agrees (`expo_step`), at most
    /// `EXPO_MAX_MS` from `since`. `seq` 0 = waiting for `until` before the next frame.
    Expo { t: Target, at: u64, since: u64, seq: u32, asked: u64, until: u64, last: Option<f32>, streak: u8 },
    Shot { t: Target, seq: u32, at: u64, first: Option<Small>, pairs: u8, best: Option<PairDiff>, run: u8 },
    Gap { t: Target, until: u64, first: Small, pairs: u8, best: Option<PairDiff>, run: u8 },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub saved: u32,
    pub suspect: u32,
    pub failed: u32,
    pub bases: u32,
    /// Pictures taken again (black or dark).
    pub retakes: u32,
}

pub struct Driver {
    pub cfg: Config,
    pub queue: Queue,
    st: St,
    last_active: u64,
    view: Option<Code>,
    view_at: u64,
    seq: u32,
    have_pick: bool,
    bases: HashMap<(u64, Code), Small>,
    ident: (Option<u64>, Option<u64>),
    gate: Option<&'static str>,
    grab_timeouts: u32,
    base_fails: u32,
    stopped: Option<&'static str>,
    empty_logged: bool,
    /// The view whose exposure settled since the last view change or release.
    expo_view: Option<Code>,
    /// A last gate set from outside: the photo session (photo_spot.rs) is not at its spot yet.
    hold: Option<&'static str>,
    /// Every gate but `hold` is open and something is left to capture for this body.
    held_work: bool,
    /// Retakes of the current target (black or dark picture), Modmee thumbs.inc `g_tb_again`.
    retake: Option<(Target, u8)>,
    /// The item whose next item was last handed out for prefetch.
    prefetch_for: Option<u32>,
    /// The capture guard: the item whose dress was asked again because the copy did not wear it.
    worn_retry: Option<u32>,
    /// The target the held framing was last taken again for (`Action::Reaim`).
    aimed: Option<Target>,
    /// The last saved card per view (item, picture), and the target retaken once for looking the same as it.
    last_card: HashMap<Code, (u32, Small)>,
    dup_retaken: Option<u32>,
    /// The time scale last asked for (`Action::TimeScale`).
    slow: Option<f32>,
    /// (body, view) pairs where a picture failed as unstable once: slowed from then on (`needs_slow`).
    escalated: HashSet<(u64, Code)>,
    pub stats: Stats,
}

impl Driver {
    pub fn new(cfg: Config, queue: Queue) -> Driver {
        Driver {
            cfg,
            queue,
            st: St::Idle,
            last_active: 0,
            view: None,
            view_at: 0,
            seq: 0,
            have_pick: false,
            bases: HashMap::new(),
            ident: (None, None),
            gate: Some("starting"),
            grab_timeouts: 0,
            base_fails: 0,
            stopped: None,
            empty_logged: false,
            expo_view: None,
            hold: None,
            held_work: false,
            retake: None,
            prefetch_for: None,
            worn_retry: None,
            aimed: None,
            last_card: HashMap::new(),
            dup_retaken: None,
            slow: None,
            escalated: HashSet::new(),
            stats: Stats::default(),
        }
    }

    /// The section view the driver wants now (None = the owner's).
    pub fn view_override(&self) -> Option<Code> {
        self.view
    }

    pub fn busy(&self) -> bool {
        self.st != St::Idle
    }

    pub fn stopped(&self) -> Option<&'static str> {
        self.stopped
    }

    /// Holds the driver behind one more gate (None: open). The photo session sets it until the player and the copy
    /// stand at the photo spot.
    pub fn set_hold(&mut self, why: Option<&'static str>) {
        self.hold = why;
    }

    /// The driver would capture now but for `hold` (and something is left to capture for this body).
    pub fn waits_for_hold(&self) -> bool {
        self.hold.is_some() && self.gate == self.hold && self.held_work
    }

    /// The driver is capturing: every gate open and something left to capture (the world freeze holds the world
    /// while this is true).
    pub fn capturing(&self) -> bool {
        self.gate.is_none() && !self.empty_logged
    }

    /// Everything back to the owner: no state, no camera override, our pick off the copy.
    fn release(&mut self, out: &mut Vec<Action>) {
        self.st = St::Idle;
        self.expo_view = None;
        self.aimed = None;
        if self.view.take().is_some() {
            out.push(Action::View(None));
        }
        if self.have_pick {
            self.have_pick = false;
            out.push(Action::Clear { only_ours: true });
        }
        // nothing is loaded ahead for the owner (Prefetch 0 clears it)
        if self.prefetch_for.take().is_some() {
            out.push(Action::Prefetch(0));
        }
        // the owner may have kept something: every base is taken again
        self.bases.clear();
    }

    fn shows(t: &Target, tk: &Tk) -> bool {
        match t {
            Target::Base(_) => tk.state == TkState::Idle,
            Target::Item(j) => tk.state == TkState::Showing(j.item) || cac_core::fur::twin(j.item).is_some_and(|twin| tk.state == TkState::Showing(twin)),
        }
    }

    /// Shown AND (for an item) worn: the capture guard; a picture is only ever taken of an item the copy wears.
    fn ready(t: &Target, tk: &Tk) -> bool {
        Self::shows(t, tk) && (matches!(t, Target::Base(_)) || tk.worn == Some(true))
    }

    fn fail(&mut self, t: Target, body: u64, why: &str, out: &mut Vec<Action>) {
        self.st = St::Idle;
        if why.starts_with("unstable") {
            let v = match &t {
                Target::Base(v) => *v,
                Target::Item(j) => j.view,
            };
            if self.escalated.insert((body, v)) && needs_slow(v, true, self.cfg.slow_pct).is_some() {
                out.push(Action::Log(format!("card_capture: view {} unstable, its pictures are taken in slow time from now on", view_token(v))));
            }
        }
        match t {
            Target::Base(v) => {
                self.base_fails += 1;
                out.push(Action::Log(format!("card_capture: base {} failed ({why}), {} in a row", view_token(v), self.base_fails)));
                if self.base_fails >= MAX_BASE_FAILS {
                    self.base_fails = 0;
                    let n = self.queue.give_up_view(body, v);
                    out.push(Action::Log(format!("card_capture: view {} given up for this body (base never settles), {n} of {MAX_VIEWS_GIVEN_UP}", view_token(v))));
                    if n >= MAX_VIEWS_GIVEN_UP {
                        self.stop("base_never_settles", out);
                    }
                }
            }
            Target::Item(j) => {
                let key_body = j.body_override.unwrap_or(body);
                let n = self.queue.fail((j.item, j.pack, key_body));
                self.stats.failed += 1;
                out.push(Action::Log(format!("card_capture: {:08x} failed ({why}), attempt {n} of {MAX_TRIES}", j.item)));
                if n >= MAX_TRIES && means_unwearable(why) {
                    out.push(Action::Unwearable { item: j.item, body });
                }
            }
        }
    }

    fn name(t: &Target) -> String {
        match t {
            Target::Base(v) => format!("base {}", view_token(*v)),
            Target::Item(j) => format!("{:08x}", j.item),
        }
    }

    fn stop(&mut self, why: &'static str, out: &mut Vec<Action>) {
        self.stopped = Some(why);
        out.push(Action::Log(format!("card_capture: switched off for this session ({why})")));
        self.release(out);
    }

    fn finish(&mut self, t: Target, body: u64, now: u64, img: Small, g: &Grab, out: &mut Vec<Action>) {
        let base = match &t {
            Target::Item(j) => self.bases.get(&(body, j.view)),
            Target::Base(_) => None,
        };
        if let Some(why) = retake_reason(&img, base) {
            let n = match &self.retake {
                Some((rt, n)) if *rt == t => *n,
                _ => 0,
            };
            if n < MAX_RETAKES {
                self.retake = Some((t.clone(), n + 1));
                self.stats.retakes += 1;
                // the light settles again before the next picture (Modmee: the view had not taken the light yet)
                self.expo_view = None;
                out.push(Action::Log(format!("card_capture: {} picture {why}, taken again ({} of {MAX_RETAKES})", Self::name(&t), n + 1)));
                self.st = St::Wait { t, at: now };
                return;
            }
            if why == "black" {
                self.retake = None;
                self.fail(t, body, "black after retakes", out);
                return;
            }
        }
        self.retake = None;
        self.st = St::Idle;
        match t {
            Target::Base(v) => {
                self.base_fails = 0;
                self.stats.bases += 1;
                self.bases.insert((body, v), img);
            }
            Target::Item(job) => {
                // the capture guard's after-check: the same picture as the last card of this view, for another item,
                // means the item most likely did not show (owner 12-11: tops saved showing the base top): taken once
                // more, then saved as suspect
                let same_as_last = self.last_card.get(&job.view).is_some_and(|(it, prev)| {
                    *it != job.item
                        && pair_diff(prev, &img).stable()
                        && changed_frac(prev, &img, CHANGE_THR) < same_prev_frac(job.view)
                });
                if same_as_last && self.dup_retaken != Some(job.item) {
                    self.dup_retaken = Some(job.item);
                    self.stats.retakes += 1;
                    out.push(Action::Log(format!("card_capture: {:08x} picture same as the previous card of view {}, taken again", job.item, view_token(job.view))));
                    out.push(Action::Pick(job.item));
                    self.st = St::Wait { t: Target::Item(job), at: now };
                    return;
                }
                self.last_card.insert(job.view, (job.item, img.clone()));
                let qc = item_verdict_for(job.item, job.view, &img, self.bases.get(&(body, job.view)), g.fmt).or(same_as_last.then_some("same_as_previous"));
                if job.view & PARLOR_BIT != 0 {
                    // 12-13 calibration: the tattoo's mark against this aim's base (no base: none)
                    let line = match self.bases.get(&(body, job.view)) {
                        Some(b) => {
                            let (over, max, n) = ink_blocks(&img, b);
                            format!("over {over} of {n} max {max:.1} changed {:.2}%", changed_frac(b, &img, CHANGE_THR) * 100.0)
                        }
                        None => "no base".into(),
                    };
                    out.push(Action::Log(format!("card_capture: {:08x} ink {line} view {} code {:#x}", job.item, view_token(job.view), job.view)));
                }
                let key_body = job.body_override.unwrap_or(body);
                self.queue.mark_done((job.item, job.pack, key_body));
                self.stats.saved += 1;
                if qc.is_some() {
                    self.stats.suspect += 1;
                }
                out.push(Action::Log(format!("card_capture: {:08x} {} view {} saved{}", job.item, job.category, view_token(job.view), qc.map_or(String::new(), |q| format!(" as suspect ({q})")))));
                out.push(Action::Save(Capture { job, body: key_body, img: g.hd.clone().unwrap_or(img), full: g.full.clone(), crop: g.crop, fmt: g.fmt, qc }));
            }
        }
    }

    /// One driver step, then the time scale the open view needs (`needs_slow`), asked only when it changed. Every
    /// release (view change, gate, stop) clears the view first, so the scale always goes back with it.
    pub fn step(&mut self, i: &Inputs) -> Vec<Action> {
        let mut out = self.step_inner(i);
        let want = match (self.view, self.gate.is_none() && self.stopped.is_none()) {
            (Some(v), true) => needs_slow(v, self.escalated.contains(&(i.body.unwrap_or(0), v)), self.cfg.slow_pct),
            _ => None,
        };
        if want != self.slow {
            self.slow = want;
            out.push(Action::TimeScale(want));
        }
        out
    }

    fn step_inner(&mut self, i: &Inputs) -> Vec<Action> {
        let mut out = Vec::new();
        if i.owner_active {
            self.last_active = i.now;
        }
        // another copy (respawned) or another body: whatever was under way is void, never counted as a failure
        if (i.copy, i.body) != self.ident {
            self.ident = (i.copy, i.body);
            self.st = St::Idle;
            self.bases.clear();
            self.last_card.clear();
            self.expo_view = None;
            self.dup_retaken = None;
        }
        let gate = if self.stopped.is_some() {
            self.stopped
        } else if !self.cfg.on {
            Some("off")
        } else if !i.menu_open {
            Some("menu_closed")
        } else if i.owner_active || i.now < self.last_active + self.cfg.idle_ms {
            Some("owner_active")
        } else if i.copy.is_none() {
            Some("no_preview_copy")
        } else if i.body.is_none() {
            Some("body_unknown")
        } else if !i.section_active {
            Some("no_section_camera")
        } else {
            self.hold
        };
        let has_next = self.queue.next(i.body.unwrap_or(0), i.gender, self.cfg.order, self.view, i.visible, i.strip, i.skip).is_some();
        self.held_work = gate.is_some() && gate == self.hold && has_next;
        if gate != self.gate {
            self.empty_logged = false;
            out.push(Action::Log(match gate {
                Some(g) => format!("card_capture: paused ({g})"),
                None => format!("card_capture: running ({} of {} items left for this body)", self.queue.remaining(i.body.unwrap_or(0), i.gender, i.skip), self.queue.len()),
            }));
            self.gate = gate;
        }
        if gate.is_some() && gate == self.hold && !self.held_work && !self.empty_logged {
            // every other gate is open and the hold waits on a session nobody asks for (it starts only for work)
            self.empty_logged = true;
            out.push(Action::Log(format!("card_capture: nothing to capture for this body, so the hold ({}) is not waited on ({:?})", gate.unwrap_or(""), self.stats)));
        }
        if gate.is_some() {
            self.release(&mut out);
            return out;
        }
        let body = i.body.unwrap_or(0);
        let now = i.now;
        let grab = i.grab.as_ref();
        match std::mem::replace(&mut self.st, St::Idle) {
            St::Idle => {
                let Some(job) = self.queue.next(body, i.gender, self.cfg.order, self.view, i.visible, i.strip, i.skip) else {
                    if !self.empty_logged {
                        self.empty_logged = true;
                        out.push(Action::Log(format!("card_capture: nothing left to capture for this body ({:?})", self.stats)));
                    }
                    self.release(&mut out);
                    return out;
                };
                // work again after "nothing left" (a block that waited, e.g. the tattoos while the parlor copy came)
                self.empty_logged = false;
                if self.view != Some(job.view) {
                    if self.view.is_none() {
                        out.push(Action::ResetOrbit);
                    }
                    self.view = Some(job.view);
                    self.expo_view = None;
                    self.view_at = now;
                    out.push(Action::View(Some(job.view)));
                }
                if self.bases.contains_key(&(body, job.view)) {
                    self.have_pick = true;
                    out.push(Action::Pick(job.item));
                    if self.cfg.prefetch && self.prefetch_for != Some(job.item) {
                        self.prefetch_for = Some(job.item);
                        let cur = job.item;
                        let skip = |x: u32| x == cur || (i.skip)(x);
                        if let Some(n) = self.queue.next(body, i.gender, self.cfg.order, self.view, i.visible, i.strip, &skip) {
                            out.push(Action::Prefetch(n.item));
                        }
                    }
                    self.st = St::Wait { t: Target::Item(job), at: now };
                } else {
                    // the base first: our pick (or the owner's last preview) off, the copy in its own outfit
                    self.have_pick = false;
                    out.push(Action::Clear { only_ours: false });
                    self.st = St::Wait { t: Target::Base(job.view), at: now };
                }
            }
            St::Wait { t, at } => {
                if let Target::Item(j) = &t {
                    if i.failed.contains(&j.item) {
                        self.fail(t, body, "takeover_refused", &mut out);
                        return out;
                    }
                }
                let shown = Self::shows(&t, &i.tk);
                if let (Target::Item(j), true, true) = (&t, shown, self.cfg.prefetch) {
                    if self.prefetch_for != Some(j.item) {
                        self.prefetch_for = Some(j.item);
                        let cur = j.item;
                        let skip = |x: u32| x == cur || (i.skip)(x);
                        if let Some(n) = self.queue.next(body, i.gender, self.cfg.order, self.view, i.visible, i.strip, &skip) {
                            out.push(Action::Prefetch(n.item));
                        }
                    }
                }
                let cam_still = i.cam_still_since.is_some_and(|s| now >= s + CAM_STILL_MS);
                if now > at + WAIT_TIMEOUT_MS {
                    self.fail(t, body, if shown && !cam_still { "camera_never_still" } else { "not_shown" }, &mut out);
                    return out;
                }
                // a posed view (Nails) waits for the pose to hold before anything settles
                if self.view.is_some_and(|v| v & NAILS_BIT != 0) && !i.pose_ready {
                    self.st = St::Wait { t, at };
                    return out;
                }
                let from = if self.cfg.fast { i.tk.shown } else { i.tk.since };
                let settled = now >= from.max(at) + self.cfg.settle_ms && now >= self.view_at + VIEW_SETTLE_MS && cam_still;
                // the capture guard: shown but not worn (yet): wait the grace, then dress it once more, then fail it
                if let (Target::Item(j), true, false) = (&t, shown, Self::ready(&t, &i.tk)) {
                    if now >= i.tk.shown.max(at) + NOT_WORN_GRACE_MS {
                        if self.worn_retry != Some(j.item) {
                            self.worn_retry = Some(j.item);
                            out.push(Action::Log(format!("card_capture: {:08x} shown but not worn ({}); dressed again", j.item, if i.tk.worn.is_none() { "worn list unread" } else { "not in the worn list" })));
                            out.push(Action::Pick(j.item));
                            self.st = St::Wait { t, at: now };
                        } else {
                            self.worn_retry = None;
                            // only a read worn list without the item counts towards `Unwearable` (an unread list is no proof)
                            let why = if i.tk.worn.is_none() { "worn_list_unread" } else { "item_not_worn" };
                            self.fail(t, body, why, &mut out);
                        }
                        return out;
                    }
                    self.st = St::Wait { t, at };
                    return out;
                }
                // once per card, the framing is taken again on the copy as it stands now; the shot waits for the
                // camera to stand still again (view settle + `CAM_STILL_MS`). Not for the parlor or nails cameras.
                let reaims = self.view.is_some_and(|v| v & (PARLOR_BIT | NAILS_BIT) == 0);
                if shown && settled && reaims && self.aimed.as_ref() != Some(&t) {
                    self.aimed = Some(t.clone());
                    self.view_at = now;
                    out.push(Action::Reaim);
                    self.st = St::Wait { t, at };
                    return out;
                }
                if shown && settled && self.expo_view != self.view {
                    // a new view (or a fresh start, the world just held): the exposure settles first
                    self.st = St::Expo { t, at, since: now, seq: 0, asked: 0, until: now, last: None, streak: 0 };
                } else if shown && settled {
                    self.seq = self.seq.wrapping_add(1).max(1);
                    out.push(Action::Grab(self.seq));
                    self.st = St::Shot { t, seq: self.seq, at: now, first: None, pairs: 0, best: None, run: 0 };
                } else {
                    self.st = St::Wait { t, at };
                }
            }
            St::Shot { t, seq, at, first, pairs, best, run } => {
                if !Self::ready(&t, &i.tk) {
                    self.st = St::Wait { t, at: now }; // the copy changed under the shot: wait and settle again
                    return out;
                }
                match grab.filter(|g| g.seq == seq) {
                    None if now > at + GRAB_TIMEOUT_MS => {
                        self.grab_timeouts += 1;
                        if self.grab_timeouts >= MAX_GRAB_TIMEOUTS {
                            self.stop("frame_copies_never_complete", &mut out);
                        } else {
                            self.st = St::Wait { t, at: now };
                        }
                    }
                    None => self.st = St::Shot { t, seq, at, first, pairs, best, run },
                    Some(g) => {
                        self.grab_timeouts = 0;
                        match (g.img.clone(), first) {
                            (None, _) => self.fail(t, body, "frame_copy_failed", &mut out),
                            (Some(img), None) => self.st = St::Gap { t, until: now + PAIR_GAP_MS, first: img, pairs, best, run },
                            (Some(img), Some(a)) => {
                                let d = pair_diff(&a, &img);
                                let best = Some(best.map_or(d, |b| b.better(d)));
                                let settled = d.stable() || (self.view.is_some_and(close_up) && d.stable_close());
                                let sharp = self.cfg.stream_check && sharpening(&a, &img);
                                let ok = settled && !sharp;
                                // 12-13: five tattoo cards failed "unstable" with a settled best pair; each pair logged to see why
                                out.push(Action::Log(format!(
                                    "card_capture: {} pair {} full {:.1} low {:.1} low_changed {:.1}% settled {settled} sharpening {sharp} run {}",
                                    Self::name(&t), pairs + 1, d.full, d.low, d.low_changed * 100.0, if ok { run + 1 } else { 0 }
                                )));
                                let run = if ok { run + 1 } else { 0 };
                                if ok && run >= self.cfg.stable_run.max(1) {
                                    self.finish(t, body, now, img, g, &mut out);
                                } else if pairs + 1 < MAX_PAIRS + self.cfg.stable_run.max(1) - 1 {
                                    // the next pair starts from this frame: a picture still easing in settles later
                                    self.st = St::Gap { t, until: now + PAIR_GAP_MS, first: img, pairs: pairs + 1, best, run };
                                } else {
                                    let b = best.unwrap_or(d);
                                    let why = format!("unstable: best of {MAX_PAIRS} pairs full {:.1} low {:.1} low_changed {:.1}%", b.full, b.low, b.low_changed * 100.0);
                                    self.fail(t, body, &why, &mut out);
                                }
                            }
                        }
                    }
                }
            }
            St::Expo { t, at, since, seq, asked, until, last, streak } => {
                if !Self::ready(&t, &i.tk) {
                    self.st = St::Wait { t, at: now };
                    return out;
                }
                let timed_out = now >= since + EXPO_MAX_MS;
                if streak >= EXPO_STABLE_N || timed_out {
                    let v = self.view.unwrap_or(0);
                    if timed_out && streak < EXPO_STABLE_N {
                        out.push(Action::Log(format!("card_capture: exposure of view {} not settled after {} ms (last luma {}); shooting anyway", view_token(v), EXPO_MAX_MS, last.map_or("none".into(), |l| format!("{l:.1}")))));
                    } else {
                        out.push(Action::Log(format!("card_capture: exposure of view {} settled after {} ms (luma {:.1})", view_token(v), now - since, last.unwrap_or(f32::NAN))));
                    }
                    self.expo_view = self.view;
                    self.seq = self.seq.wrapping_add(1).max(1);
                    out.push(Action::Grab(self.seq));
                    self.st = St::Shot { t, seq: self.seq, at: now, first: None, pairs: 0, best: None, run: 0 };
                    return out;
                }
                if seq == 0 {
                    if now >= until {
                        self.seq = self.seq.wrapping_add(1).max(1);
                        out.push(Action::Grab(self.seq));
                        self.st = St::Expo { t, at, since, seq: self.seq, asked: now, until, last, streak };
                    } else {
                        self.st = St::Expo { t, at, since, seq, asked, until, last, streak };
                    }
                    return out;
                }
                match grab.filter(|g| g.seq == seq) {
                    None if now > asked + GRAB_TIMEOUT_MS => {
                        self.grab_timeouts += 1;
                        if self.grab_timeouts >= MAX_GRAB_TIMEOUTS {
                            self.stop("frame_copies_never_complete", &mut out);
                        } else {
                            self.st = St::Expo { t, at, since, seq: 0, asked, until: now, last, streak };
                        }
                    }
                    None => self.st = St::Expo { t, at, since, seq, asked, until, last, streak },
                    Some(g) => {
                        self.grab_timeouts = 0;
                        let luma = g.img.as_ref().map_or(f32::NAN, mean_luma);
                        let streak = expo_step(streak, last, luma);
                        let last = luma.is_finite().then_some(luma).or(last);
                        self.st = St::Expo { t, at, since, seq: 0, asked, until: now + EXPO_GAP_MS, last, streak };
                    }
                }
            }
            St::Gap { t, until, first, pairs, best, run } => {
                if !Self::ready(&t, &i.tk) {
                    self.st = St::Wait { t, at: now };
                } else if now >= until {
                    self.seq = self.seq.wrapping_add(1).max(1);
                    out.push(Action::Grab(self.seq));
                    self.st = St::Shot { t, seq: self.seq, at: now, first: Some(first), pairs, best, run };
                } else {
                    self.st = St::Gap { t, until, first, pairs, best, run };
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
    fn only_wear_failures_mark_an_item_unwearable() {
        assert!(means_unwearable("item_not_worn"));
        assert!(means_unwearable("takeover_refused"));
        assert!(!means_unwearable("picture_black"));
        assert!(means_unwearable("not_visible"), "worn but drawing nothing is what the menu hides");
        assert!(!means_unwearable("worn_list_unread"));
        assert!(!means_unwearable("no_section_camera"));
    }

    #[test]
    fn config_defaults_and_keys() {
        assert_eq!(Config::parse("").0, Config { on: false, order: Order::Demand, idle_ms: IDLE_MS, settle_ms: SETTLE_MS, stream_check: false, fast: false, stable_run: 1, prefetch: false, slow_pct: SLOW_PCT });
        let (c, w) = Config::parse("card_capture = on # yes\ncard_capture_order = Catalog\nprobe_takeover = on\n");
        assert_eq!((c, w.len()), (Config { on: true, order: Order::Catalog, ..Config::default() }, 0));
        let (c, w) = Config::parse("card_capture = maybe\ncard_capture_order = random\n");
        assert_eq!((c, w.len()), (Config::default(), 2));
        assert_eq!(Config::default().idle_ms, 60_000);
        let (c, w) = Config::parse("card_capture_idle_s = 6\n");
        assert_eq!((c.idle_ms, w.len()), (6_000, 0));
        for bad in ["0", "-1", "soon", "99999"] {
            let (c, w) = Config::parse(&format!("card_capture_idle_s = {bad}\n"));
            assert_eq!((c.idle_ms, w.len()), (IDLE_MS, 1), "{bad}");
        }
    }

    #[test]
    fn idle_threshold_comes_from_the_config() {
        let tk = Tk { state: TkState::Idle, since: 0, shown: 0, worn: None };
        for (idle_s, at, runs) in [(60u64, 59_000u64, false), (60, 60_000, true), (6, 6_000, true), (6, 5_900, false)] {
            let cfg = Config { on: true, order: Order::Demand, idle_ms: idle_s * 1000, ..Config::default() };
            let mut d = Driver::new(cfg, queue());
            let i = |now: u64, owner: bool| Inputs { now, menu_open: true, owner_active: owner, copy: Some(1), body: Some(7), gender: 0, section_active: true, cam_still_since: Some(0), tk, failed: &[], grab: None, visible: &[], strip: &[], skip: &|_| false, pose_ready: true };
            d.step(&i(1_000, true));
            d.step(&i(1_000 + at, false));
            assert_eq!(d.capturing(), runs, "idle {idle_s} s, {at} ms after input");
        }
    }

    #[test]
    fn hold_gate_waits_for_the_photo_session() {
        let tk = Tk { state: TkState::Idle, since: 0, shown: 0, worn: None };
        let cfg = Config { on: true, order: Order::Demand, idle_ms: 1_000, ..Config::default() };
        let mut d = Driver::new(cfg, queue());
        let i = |now: u64, owner: bool| Inputs { now, menu_open: true, owner_active: owner, copy: Some(1), body: Some(7), gender: 0, section_active: true, cam_still_since: Some(0), tk, failed: &[], grab: None, visible: &[], strip: &[], skip: &|_| false, pose_ready: true };
        d.set_hold(Some("photo_session"));
        d.step(&i(0, true));
        assert!(!d.waits_for_hold(), "owner active: not yet");
        d.step(&i(2_000, false));
        assert!(d.waits_for_hold() && !d.capturing());
        d.set_hold(None);
        let a = d.step(&i(2_050, false));
        assert!(d.capturing() && !d.waits_for_hold());
        assert!(a.iter().any(|x| matches!(x, Action::View(Some(_)))));
    }

    #[test]
    fn hold_gate_without_work_says_so_once() {
        let tk = Tk { state: TkState::Idle, since: 0, shown: 0, worn: None };
        let cfg = Config { on: true, order: Order::Demand, idle_ms: 1_000, ..Config::default() };
        // only female items, male body (gender 1): nothing eligible
        let mut d = Driver::new(cfg, Queue::new(vec![job(1, aim_code(0, 0), "Bags", 2)]));
        let i = |now: u64, gender: u8| Inputs { now, menu_open: true, owner_active: false, copy: Some(1), body: Some(7), gender, section_active: true, cam_still_since: Some(0), tk, failed: &[], grab: None, visible: &[], strip: &[], skip: &|_| false, pose_ready: true };
        d.set_hold(Some("photo_session"));
        let logs = |a: &[Action]| a.iter().filter(|x| matches!(x, Action::Log(m) if m.contains("nothing to capture"))).count();
        d.step(&i(0, 1));
        let a = d.step(&i(2_000, 1));
        assert_eq!(logs(&a), 1);
        assert!(!d.waits_for_hold());
        assert_eq!(logs(&d.step(&i(2_100, 1))), 0, "once");
        // no gender filter (0): the female-only job is wanted
        d.step(&i(2_200, 0));
        assert!(d.waits_for_hold());
        assert_eq!(capture_gender(1), 1);
    }

    #[test]
    fn queue_keeps_the_current_view_within_each_tier() {
        let q = queue();
        let none = |_: u32| false;
        // on screen: shoes (view 3) first in drawing order, but the camera shows view 1 and a shirt is on screen too
        assert_eq!(q.next(7, 0, Order::Demand, Some(1), &[5, 1, 4], &[], &none).unwrap().item, 1);
        // no on-screen item of the current view: drawing order
        assert_eq!(q.next(7, 0, Order::Demand, Some(9), &[5, 1, 4], &[], &none).unwrap().item, 5);
        // the tiers still come first: an on-screen item of another view before a strip item of this view
        assert_eq!(q.next(7, 0, Order::Demand, Some(1), &[4], &[1], &none).unwrap().item, 4);
        // the fill continues the current view before going back to the view order
        assert_eq!(q.next(7, 0, Order::Demand, Some(3), &[], &[], &none).unwrap().item, 2);
        assert_eq!(q.next(7, 0, Order::Catalog, Some(4), &[], &[], &none).unwrap().item, 4);
        // a whole mixed run changes view once per view
        let mut q = queue();
        let (mut views, mut cur) = (Vec::new(), None);
        while let Some(j) = q.next(7, 0, Order::Demand, cur, &[4, 2, 1, 5, 3], &[], &none) {
            if cur != Some(j.view) {
                views.push(j.view);
            }
            cur = Some(j.view);
            q.mark_done((j.item, 0, 7));
        }
        assert_eq!(views, vec![4, 3, 1]);
    }

    #[test]
    fn exposure_check() {
        assert!((mean_luma(&Small { w: 2, h: 1, px: vec![100, 100, 100, 255, 100, 100, 100, 0] }) - 100.0).abs() < 1e-3);
        assert!(mean_luma(&Small { w: 0, h: 0, px: vec![] }).is_nan());
        assert_eq!(expo_step(0, None, 50.0), 0);
        assert_eq!(expo_step(0, Some(50.0), 50.5), 1);
        assert_eq!(expo_step(1, Some(50.5), 50.9), 2);
        assert_eq!(expo_step(2, Some(50.9), 53.0), 0, "a jump starts over");
        assert_eq!(expo_step(1, Some(50.0), f32::NAN), 0);
    }

    /// Frames brighten as the eye adaptation catches up: the first shot waits until consecutive frames agree.
    fn expo_run(luma_of: &dyn Fn(u64) -> u8) -> (Vec<String>, Option<u64>) {
        let mut d = Driver::new(Config { on: true, order: Order::Catalog, ..Config::default() }, Queue::new(vec![job(1, 4, "Hats & Caps", 0)]));
        let tk = Tk { state: TkState::Idle, since: 0, shown: 0, worn: None };
        let (mut now, mut pending, mut logs, mut shot_at) = (100_000u64, None::<u32>, Vec::new(), None);
        while now < 140_000 && shot_at.is_none() {
            now += 50;
            let grab = pending.take().map(|seq| Grab { seq, img: Some(small(luma_of(now))), crop: [0, 0, 968, 1210], fmt: 28, hd: None, full: None });
            let i = Inputs { now, menu_open: true, owner_active: false, copy: Some(1), body: Some(7), gender: 0, section_active: true, cam_still_since: Some(0), tk, failed: &[], grab, visible: &[], strip: &[], skip: &|_| false, pose_ready: true };
            for a in d.step(&i) {
                match a {
                    Action::Grab(s) => pending = Some(s),
                    Action::Log(l) => {
                        if l.contains("card_capture: exposure") {
                            shot_at = Some(now);
                        }
                        logs.push(l)
                    }
                    _ => {}
                }
            }
        }
        (logs, shot_at)
    }

    #[test]
    fn shot_waits_for_the_exposure_to_settle_and_the_wait_is_bounded() {
        // ramps by 5 per EXPO_GAP_MS until 104 s (within EXPO_MAX_MS after SETTLE_MS), then flat
        let (logs, at) = expo_run(&|now| (40 + (now.min(104_000) - 100_000) / 40) as u8);
        let at = at.unwrap();
        assert!((104_000..104_000 + 3 * EXPO_GAP_MS + 500).contains(&at), "{at} {logs:?}");
        assert!(logs.iter().any(|l| l.contains("settled after")), "{logs:?}");
        // already steady: settles after about two gaps past the camera settle
        let (_, at) = expo_run(&|_| 80);
        assert!(at.unwrap() < 100_000 + SETTLE_MS + 3 * EXPO_GAP_MS + 500);
        // flickers forever on every exposure grab: shoots anyway after EXPO_MAX_MS, and says so
        let flip = std::cell::Cell::new(false);
        let (logs, at) = expo_run(&|_| {
            let f = !flip.get();
            flip.set(f);
            if f { 60 } else { 90 }
        });
        assert!(at.unwrap() >= 100_000 + SETTLE_MS + EXPO_MAX_MS);
        assert!(logs.iter().any(|l| l.contains("not settled after")), "{logs:?}");
    }

    #[test]
    fn crop_box_follows_the_side_shift() {
        // 2560x1440, lens 32, side 0.22 (upper body): target at 0.5 - 0.22/(2*0.2867*1.778) = 0.284 of the width
        let b = crop_box(2560, 1440, 0.22, 32.0).unwrap();
        let (cw, ch) = (b[2] - b[0], b[3] - b[1]);
        assert_eq!((cw, ch), (968, 1210));
        assert_eq!(b[1], (1440 - 1210) / 2);
        let cx = (b[0] + b[2]) as f32 / 2.0 / 2560.0;
        assert!((cx - 0.284).abs() < 0.01, "{cx}");
        // no side: centred; a huge side is clamped inside the frame
        let c = crop_box(2560, 1440, 0.0, 32.0).unwrap();
        assert_eq!((c[0] + c[2]) / 2, 1280);
        let d = crop_box(2560, 1440, 5.0, 32.0).unwrap();
        assert_eq!(d[0], 0);
        // a portrait frame narrower than 4:5 of 84%: width-bound
        let e = crop_box(600, 1400, 0.0, 32.0).unwrap();
        assert!(e[2] - e[0] <= 600 && e[3] - e[1] <= 1400);
        assert!(crop_box(2560, 1440, f32::NAN, 32.0).is_none());
        assert!(crop_box(2560, 1440, 0.2, 120.0).is_none());
        assert!(crop_box(32, 1440, 0.2, 32.0).is_none());
    }

    #[test]
    fn pixel_formats() {
        let px = [10u8, 20, 30, 0];
        assert_eq!(to_rgba(28, 1, 1, &px).unwrap(), vec![10, 20, 30, 255]);
        assert_eq!(to_rgba(87, 1, 1, &px).unwrap(), vec![30, 20, 10, 255]);
        let v: u32 = 1023 | (512 << 10) | (0 << 20) | (3 << 30);
        assert_eq!(to_rgba(24, 1, 1, &v.to_le_bytes()).unwrap(), vec![255, 128, 0, 255]);
        assert!(to_rgba(10, 1, 1, &[0; 8]).is_none(), "float refused");
        assert!(to_rgba(28, 2, 1, &px).is_none());
        assert!(ten_bit(24) && !ten_bit(28));
    }

    #[test]
    fn downscale_is_an_area_average() {
        // 2x2 blocks of 0 and 200 average to 100; a flat image stays flat at any ratio
        let src: Vec<u8> = (0..4 * 4).flat_map(|i| if (i % 4 + i / 4) % 2 == 0 { [0, 0, 0, 255] } else { [200, 200, 200, 255] }).collect();
        let d = downscale(&src, 4, 4, 2, 2).unwrap();
        assert!(d.chunks_exact(4).all(|p| p == [100, 100, 100, 255]));
        let flat = vec![77u8; 968 * 1210 * 4];
        let d = downscale(&flat, 968, 1210, CARD_W, CARD_H).unwrap();
        assert_eq!(d.len(), (CARD_W * CARD_H * 4) as usize);
        assert!(d.iter().all(|&v| v == 77));
        assert!(downscale(&flat, 0, 1210, 96, 120).is_none());
    }

    fn small(v: u8) -> Small {
        Small { w: CARD_W, h: CARD_H, px: (0..CARD_W * CARD_H).flat_map(|i| [v.wrapping_add((i % 7) as u8 * 9), v, v, 255]).collect() }
    }

    #[test]
    fn checks() {
        let a = small(100);
        assert_eq!(mean_abs_diff(&a, &a), 0.0);
        assert!(luma_std(&a) > BLANK_STD);
        let flat = Small { w: CARD_W, h: CARD_H, px: vec![0; (CARD_W * CARD_H * 4) as usize] };
        assert_eq!(verdict(&flat, Some(&a), 28), Some("blank"));
        assert_eq!(verdict(&a, Some(&a), 28), Some("not_visible"));
        assert_eq!(verdict(&a, None, 28), Some("no_base"));
        assert_eq!(verdict(&a, Some(&a), 24), Some("ten_bit"));
        let mut b = a.clone();
        for p in b.px.chunks_exact_mut(4).take((CARD_W * 30) as usize) {
            p[1] = 250;
        }
        assert!(changed_frac(&a, &b, CHANGE_THR) > 0.2);
        assert_eq!(verdict(&b, Some(&a), 28), None);
    }

    #[test]
    fn the_items_left_count_leaves_out_skipped_items() {
        let q = Queue::new(vec![job(1, 0, "Shirts", 0), job(2, 0, "Shirts", 0)]);
        assert_eq!(q.remaining(5, 0, &|_| false), 2);
        assert_eq!(q.remaining(5, 0, &|i| i == 2), 1);
    }

    #[test]
    fn a_bra_card_equal_to_the_bare_reference_is_not_visible() {
        let base = small(100);
        let bare = small(160);
        let mut bra = bare.clone();
        for p in bra.px.chunks_exact_mut(4).take((CARD_W * 30) as usize) {
            p[1] = 250;
        }
        // the base's top came off (card != base), but nothing was drawn (card == bare)
        assert_eq!(bare_verdict("Bras & Bikini Tops", &bare, &base, &bare), Some("not_visible"));
        assert_eq!(bare_verdict("Underwear", &bare, &base, &bare), Some("not_visible"));
        assert_eq!(bare_verdict("Bodysuits & Swimsuits", &bare, &base, &bare), Some("not_visible"));
        assert_eq!(bare_verdict("Bras & Bikini Tops", &bra, &base, &bare), None);
        // other categories and a reference the base already matches are left alone
        assert_eq!(bare_verdict("Shirts", &bare, &base, &bare), None);
        assert_eq!(bare_verdict("Bras & Bikini Tops", &bare, &bare, &bare), None);
    }

    fn hash(x: i32, y: i32, seed: u32) -> u32 {
        let mut h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77) ^ seed.wrapping_mul(0xC2B2_AE3D);
        h ^= h >> 15;
        h = h.wrapping_mul(0x2C1B_3C6D);
        h ^ (h >> 13)
    }

    /// A head shot at card size: a background of 8 px blocks (scenery) seen through a camera panned by `pan` px, a
    /// head (disc, hair-dark with a lighter face half) at `head_dx` px from the middle, plus per-pixel noise of up to
    /// `noise` (TAA shimmer) and an optional bright patch (an item still streaming in).
    fn scene(pan: i32, head_dx: i32, noise: u8, seed: u32, patch: bool) -> Small {
        let mut px = Vec::with_capacity((CARD_W * CARD_H * 4) as usize);
        for y in 0..CARD_H as i32 {
            for x in 0..CARD_W as i32 {
                let bx = (x + pan).div_euclid(8);
                let by = y.div_euclid(8);
                let v = 40 + (hash(bx, by, 1) % 160) as i32;
                let mut c = [v, (v * 3 / 4) + 20, 200 - v / 2];
                let (dx, dy) = (x - (48 + head_dx), y - 50);
                if dx * dx + dy * dy < 26 * 26 {
                    c = if dy > 0 { [205, 160, 130] } else { [35, 25, 20] };
                }
                if patch && (60..76).contains(&x) && (70..86).contains(&y) {
                    c = [250, 250, 250];
                }
                let n = if noise == 0 { 0 } else { (hash(x, y, seed) % (2 * noise as u32 + 1)) as i32 - noise as i32 };
                px.extend(c.iter().map(|&k| (k + n).clamp(0, 255) as u8));
                px.push(255);
            }
        }
        Small { w: CARD_W, h: CARD_H, px }
    }

    #[test]
    fn settle_check_takes_a_breathing_subject_and_noise_but_not_a_moving_picture() {
        let a = scene(0, 0, 0, 0, false);
        assert!(pair_diff(&a, &a).stable());
        // TAA shimmer: every pixel off by up to 8 between frames; the card-size mean alone would refuse it
        let n = pair_diff(&scene(0, 0, 8, 1, false), &scene(0, 0, 8, 2, false));
        assert!(n.full >= STABLE_MEAN && n.stable(), "{n:?}");
        // the copy breathes: the head moves 1 card px with the camera held still (plus shimmer)
        let b = pair_diff(&scene(0, 0, 6, 3, false), &scene(0, 1, 6, 4, false));
        assert!(b.stable(), "{b:?}");
        // run 12: the camera followed the head bone, the whole picture slid by several card px
        for pan in [3, 6] {
            let m = pair_diff(&scene(0, 0, 0, 0, false), &scene(pan, pan, 0, 0, false));
            assert!(!m.stable(), "pan {pan}: {m:?}");
        }
        // a camera still easing in by a little each frame, picture and head with it
        let e = pair_diff(&scene(0, 0, 4, 5, false), &scene(2, 2, 4, 6, false));
        assert!(!e.stable(), "{e:?}");
        // an item or texture still streaming in (a 16 x 16 card px patch)
        let s = pair_diff(&a, &scene(0, 0, 0, 0, true));
        assert!(!s.stable(), "{s:?}");
        // pictures that do not match in size are never stable
        let tiny = Small { w: 2, h: 2, px: vec![0; 16] };
        assert!(!pair_diff(&a, &tiny).stable());
    }

    /// Runs one base shot with the given frames (one per grab) and camera; returns the log lines and whether a base
    /// was taken.
    fn base_shot(frames: &dyn Fn(u32) -> Small, still: &dyn Fn(u64) -> Option<u64>) -> (Vec<String>, u32, u32) {
        let mut d = Driver::new(Config { on: true, order: Order::Catalog, ..Config::default() }, Queue::new(vec![job(1, 4, "Hats & Caps", 0)]));
        let mut now = 100_000;
        let tk = Tk { state: TkState::Idle, since: 0, shown: 0, worn: None };
        let (mut pending, mut grabs, mut logs, mut expo_grabs) = (None::<u32>, 0u32, Vec::new(), 0u32);
        while now < 100_000 + 40_000 && d.stats.bases == 0 && d.base_fails == 0 {
            now += 50;
            let grab = pending.take().map(|seq| {
                grabs += 1;
                Grab { seq, img: Some(frames(grabs)), crop: [0, 0, 968, 1210], fmt: 28, hd: None, full: None }
            });
            let i = Inputs { now, menu_open: true, owner_active: false, copy: Some(1), body: Some(7), gender: 0, section_active: true, cam_still_since: still(now), tk, failed: &[], grab, visible: &[], strip: &[], skip: &|_| false, pose_ready: true };
            for a in d.step(&i) {
                match a {
                    Action::Grab(s) => pending = Some(s),
                    Action::Log(l) => {
                        if l.contains("card_capture: exposure") {
                            expo_grabs = grabs; // the frames so far were the exposure settle's
                        }
                        logs.push(l)
                    }
                    _ => {}
                }
            }
        }
        (logs, d.stats.bases, grabs - expo_grabs)
    }

    #[test]
    fn base_settles_on_a_held_camera_and_logs_why_when_it_does_not() {
        let always = |_: u64| Some(0);
        // camera held, the head sways a pixel either way and the picture shimmers: the base is taken
        let (_, bases, _) = base_shot(&|n| scene(0, (n % 3) as i32 - 1, 6, n, false), &always);
        assert_eq!(bases, 1);
        // run 12 replayed: the picture slides with the head every frame: all pairs refused, the measures logged
        let (logs, bases, grabs) = base_shot(&|n| scene((n as i32 % 4) * 2, (n as i32 % 4) * 2, 2, n, false), &always);
        assert_eq!((bases, grabs), (0, MAX_PAIRS as u32 + 1), "{logs:?}");
        assert!(logs.iter().any(|l| l.contains("base head failed (unstable: best of") && l.contains("low_changed")), "{logs:?}");
        // the camera never stands still: no frame is even copied, the base fails as such after the wait
        let (logs, bases, grabs) = base_shot(&|_| scene(0, 0, 0, 0, false), &|_| None);
        assert_eq!((bases, grabs), (0, 0));
        assert!(logs.iter().any(|l| l.contains("camera_never_still")), "{logs:?}");
        // the camera stood still only lately: the shot waits CAM_STILL_MS after it
        let from = 100_000 + SETTLE_MS + 2_000;
        let (_, bases, _) = base_shot(&|_| scene(0, 0, 0, 0, false), &|now| (now >= from).then_some(from));
        assert_eq!(bases, 1);
    }

    fn job(item: u32, view: Code, cat: &str, gender: u8) -> Job {
        Job { item, pack: 0, view, category: cat.into(), variation: None, gender, body_override: None }
    }

    #[test]
    fn female_clothing_skips_jason_but_female_hair_does_not() {
        let q = Queue::new(vec![job(1, 3, "Shoes", 2), job(2, 5, "Hairstyles", 2), job(3, 5, "Facial Hair", 1), job(4, 3, "Shoes", 0), job(5, 5, "Hair Color", 2)]);
        let none = |_: u32| false;
        let mut got: Vec<u32> = (0..q.jobs.len()).filter(|&i| q.eligible(i, 7, 1, &none)).map(|i| q.jobs[i].item).collect();
        got.sort();
        assert_eq!(got, vec![2, 3, 4, 5], "Jason (1): female shoe out, female hair and hair colour in");
        assert_eq!(q.remaining(8, 2, &none), 5, "Lucia (2): male beard still in (hair), the rest hers or unisex");
    }

    fn queue() -> Queue {
        Queue::new(vec![job(1, 1, "Shirts", 0), job(2, 3, "Shoes", 1), job(3, 1, "Shirts", 2), job(4, 4, "Hats", 0), job(5, 3, "Shoes", 0), job(1, 9, "dup", 0)])
    }

    #[test]
    fn a_late_job_joins_the_fill_in_view_order_and_a_repeat_is_refused() {
        let mut q = queue();
        let none = |_: u32| false;
        let b = 7u64;
        assert!(q.add(job(0xfffd_0003, 0, "Outfits", 0)), "an outfit card joins");
        assert!(!q.add(job(0xfffd_0003, 5, "Outfits", 0)), "the same card twice is refused");
        assert!(!q.add(job(1, 0, "Shirts", 0)), "a catalog item already queued is refused");
        assert_eq!(q.len(), 6);
        // view 0 sorts before every other view in the fill
        assert_eq!(q.next(b, 0, Order::Demand, None, &[], &[], &none).unwrap().item, 0xfffd_0003);
        q.mark_done((0xfffd_0003, 0, b));
        assert_eq!(q.next(b, 0, Order::Demand, None, &[], &[], &none).unwrap().item, 1);
    }

    #[test]
    fn queue_order_demand_then_strip_then_fill_by_view() {
        let mut q = queue();
        assert_eq!(q.len(), 5, "repeated item kept once");
        let none = |_: u32| false;
        let b = 7u64;
        // visible first (drawing order), skipping what does not fit the body
        assert_eq!(q.next(b, 1, Order::Demand, None, &[3, 4, 2], &[5], &none).unwrap().item, 4, "3 is female-only on a male body");
        // strip after visible
        q.mark_done((4, 0, b));
        q.mark_done((2, 0, b));
        assert_eq!(q.next(b, 1, Order::Demand, None, &[4, 2], &[5, 1], &none).unwrap().item, 5);
        // fill grouped by view: view 1 (item 1) before view 3 (item 5) before view 4
        let q2 = queue();
        let fill: Vec<u32> = {
            let mut q = queue();
            let mut v = Vec::new();
            while let Some(j) = q.next(b, 0, Order::Demand, None, &[], &[], &none) {
                v.push(j.item);
                q.mark_done((j.item, 0, b));
            }
            v
        };
        assert_eq!(fill, vec![1, 3, 2, 5, 4]);
        // catalog order ignores demand
        assert_eq!(q2.next(b, 0, Order::Catalog, None, &[4], &[5], &none).unwrap().item, 1);
        // refused by the game, failed twice, done for this body only
        let refused = |i: u32| i == 1;
        assert_eq!(q2.next(b, 0, Order::Catalog, None, &[], &[], &refused).unwrap().item, 2);
        let mut q3 = queue();
        q3.fail((1, 0, b));
        assert_eq!(q3.next(b, 0, Order::Catalog, None, &[], &[], &none).unwrap().item, 1, "one failure: tried again");
        q3.fail((1, 0, b));
        assert_eq!(q3.next(b, 0, Order::Catalog, None, &[], &[], &none).unwrap().item, 2);
        q3.mark_done((2, 0, b));
        assert_eq!(q3.next(99, 0, Order::Catalog, None, &[], &[], &none).unwrap().item, 1, "another body has its own keys");
        assert_eq!(q3.next(b, 0, Order::Catalog, None, &[], &[], &none).unwrap().item, 3);
        assert!(q3.next(b, 0, Order::Demand, None, &[0xdead], &[], &none).is_some(), "unknown items ignored");
    }

    /// A little world: the takeover follows picks with a delay, the overlay answers grabs the next tick.
    struct World {
        now: u64,
        tk: Tk,
        pick: Option<u32>,
        pending_grab: Option<u32>,
        log: Vec<Action>,
        frame: Small,
        /// Items the copy never wears (the capture guard's tests).
        not_worn: Vec<u32>,
        /// Every item draws the same picture.
        flat: bool,
    }

    impl World {
        fn new() -> World {
            World { now: 100_000, tk: Tk { state: TkState::Idle, since: 0, shown: 0, worn: None }, pick: None, pending_grab: None, log: Vec::new(), frame: small(60), not_worn: Vec::new(), flat: false }
        }
        fn run(&mut self, d: &mut Driver, ms: u64, owner: bool, copy: Option<u64>) {
            let end = self.now + ms;
            while self.now < end {
                self.now += 100;
                let grab = self.pending_grab.take().map(|seq| Grab { seq, img: Some(self.frame.clone()), crop: [1, 2, 968, 1210], fmt: 28, hd: None, full: None });
                let i = Inputs { now: self.now, menu_open: true, owner_active: owner, copy, body: Some(7), gender: 1, section_active: true, cam_still_since: Some(0), tk: self.tk, failed: &[], grab, visible: &[], strip: &[], skip: &|_| false, pose_ready: true };
                for a in d.step(&i) {
                    match &a {
                        Action::Pick(it) => self.pick = Some(*it),
                        Action::Clear { .. } => self.pick = None,
                        Action::Grab(s) => self.pending_grab = Some(*s),
                        _ => {}
                    }
                    self.log.push(a);
                }
                // the takeover: the asked state shows 600 ms later; the frame shows the item
                let want = match self.pick {
                    Some(it) => TkState::Showing(it),
                    None => TkState::Idle,
                };
                if self.tk.state != want && self.now % 600 == 0 {
                    self.tk = Tk { state: want, since: self.now, shown: self.now, worn: Some(!matches!(want, TkState::Showing(it) if self.not_worn.contains(&it))) };
                    self.frame = match want {
                        TkState::Showing(_) if self.flat => small(120),
                        TkState::Showing(it) => small(60 + it as u8 * 40),
                        _ => small(60),
                    };
                }
            }
        }
        fn saves(&self) -> Vec<(u32, Option<&'static str>)> {
            self.log.iter().filter_map(|a| if let Action::Save(c) = a { Some((c.job.item, c.qc)) } else { None }).collect()
        }
    }

    #[test]
    fn the_capture_guard_never_saves_an_item_the_copy_does_not_wear() {
        let mut d = driver();
        let mut w = World::new();
        w.not_worn = vec![2];
        w.run(&mut d, 60_000, false, Some(9));
        let saved: Vec<u32> = w.saves().iter().map(|s| s.0).collect();
        assert!(!saved.contains(&2), "item 2 was never on the copy: {saved:?}");
        assert!(saved.contains(&1) && saved.contains(&3), "the others are saved: {saved:?}");
        let logs: Vec<String> = w.log.iter().filter_map(|a| if let Action::Log(s) = a { Some(s.clone()) } else { None }).collect();
        assert!(logs.iter().any(|l| l.contains("00000002 shown but not worn")), "{logs:?}");
        assert!(logs.iter().any(|l| l.contains("00000002 failed (item_not_worn)")), "{logs:?}");
    }

    #[test]
    fn a_card_the_same_as_the_previous_one_is_retaken_once_then_suspect() {
        let mut d = driver();
        let mut w = World::new();
        // every item draws the same picture (the item never showed): item 2's card equals item 1's (same view)
        w.flat = true;
        w.run(&mut d, 60_000, false, Some(9));
        let saves = w.saves();
        assert!(saves.contains(&(1, None)), "{saves:?}");
        assert!(saves.contains(&(2, Some("same_as_previous"))), "{saves:?}");
        let logs: Vec<String> = w.log.iter().filter_map(|a| if let Action::Log(s) = a { Some(s.clone()) } else { None }).collect();
        assert_eq!(logs.iter().filter(|l| l.contains("00000002 picture same as the previous card")).count(), 1, "{logs:?}");
    }

    fn driver() -> Driver {
        Driver::new(Config { on: true, order: Order::Demand, ..Config::default() }, Queue::new(vec![job(1, 1, "Shirts", 0), job(2, 1, "Shirts", 0), job(3, 3, "Shoes", 0)]))
    }

    #[test]
    fn driver_takes_a_base_per_view_then_each_item_and_gives_everything_back() {
        let mut d = driver();
        let mut w = World::new();
        w.run(&mut d, 2_000, true, Some(1));
        assert!(w.log.iter().all(|a| !matches!(a, Action::Pick(_) | Action::Grab(_))), "nothing while the owner is active");
        w.run(&mut d, IDLE_MS + 60_000, false, Some(1));
        assert_eq!(w.saves(), vec![(1, None), (2, None), (3, None)]);
        assert_eq!(d.stats.bases, 2, "one base for view 1, one for view 3");
        // order of the first actions: orbit reset, view, base clear before any pick
        let first: Vec<&Action> = w.log.iter().filter(|a| !matches!(a, Action::Log(_))).take(3).collect();
        assert_eq!(first, vec![&Action::ResetOrbit, &Action::View(Some(1)), &Action::Clear { only_ours: false }]);
        // done: the camera and the copy are the owner's again
        assert_eq!(d.view_override(), None);
        assert!(w.pick.is_none());
        assert!(w.log.iter().any(|a| matches!(a, Action::Log(l) if l.contains("nothing left"))));
    }

    #[test]
    fn owner_input_releases_at_once_and_capture_resumes_after_idle() {
        let mut d = driver();
        let mut w = World::new();
        w.run(&mut d, 12_000, false, Some(1));
        assert!(d.busy() || !w.saves().is_empty());
        let before = w.log.len();
        w.run(&mut d, 100, true, Some(1));
        let rel: Vec<&Action> = w.log[before..].iter().filter(|a| !matches!(a, Action::Log(_))).collect();
        assert!(rel.contains(&&Action::View(None)), "{rel:?}");
        assert!(!d.busy() && d.view_override().is_none());
        // nothing for IDLE_MS, then it carries on and finishes
        let before = w.log.len();
        w.run(&mut d, IDLE_MS - 200, false, Some(1));
        assert!(w.log[before..].iter().all(|a| matches!(a, Action::Log(_))));
        w.run(&mut d, 60_000, false, Some(1));
        let items: HashSet<u32> = w.saves().iter().map(|s| s.0).collect();
        assert_eq!(items, HashSet::from([1, 2, 3]));
    }

    #[test]
    fn a_respawned_copy_voids_the_shot_without_failing_it() {
        let mut d = driver();
        let mut w = World::new();
        w.run(&mut d, 14_000, false, Some(1));
        w.run(&mut d, 500, false, None);
        assert!(!d.busy() && d.view_override().is_none());
        w.run(&mut d, 60_000, false, Some(2));
        assert_eq!(d.stats.failed, 0);
        assert_eq!(w.saves().len(), 3);
    }

    #[test]
    fn invisible_item_is_saved_as_suspect_and_refused_item_fails() {
        let mut d = Driver::new(Config { on: true, order: Order::Catalog, ..Config::default() }, Queue::new(vec![job(1, 1, "Shirts", 0)]));
        let mut w = World::new();
        // the item shows but the frame never changes (occluded): suspect not_visible
        let mut steps = 0;
        while w.saves().is_empty() && steps < 600 {
            w.run(&mut d, 100, false, Some(1));
            if matches!(w.tk.state, TkState::Showing(_)) {
                w.frame = small(60);
            }
            steps += 1;
        }
        assert_eq!(w.saves(), vec![(1, Some("not_visible"))]);
        // a refused item: failed at once, retried once, then left
        let mut d = Driver::new(Config { on: true, order: Order::Catalog, ..Config::default() }, Queue::new(vec![job(9, 1, "Shirts", 0)]));
        let mut now = 100_000;
        let mut fails = 0;
        let mut tk = Tk { state: TkState::Idle, since: 0, shown: 0, worn: None };
        for _ in 0..2000 {
            now += 100;
            let i = Inputs { now, menu_open: true, owner_active: false, copy: Some(1), body: Some(7), gender: 0, section_active: true, cam_still_since: Some(0), tk, failed: &[9], grab: Some(Grab { seq: d.seq, img: Some(small(1)), crop: [0, 0, 1, 1], fmt: 28, hd: None, full: None }), visible: &[], strip: &[], skip: &|_| false, pose_ready: true };
            for a in d.step(&i) {
                if let Action::Log(l) = a {
                    fails += l.contains("takeover_refused") as u32;
                }
            }
            tk.since = 0;
            tk.state = TkState::Idle;
        }
        assert_eq!(fails, MAX_TRIES as u32);
    }

    #[test]
    fn lost_frame_copies_switch_capture_off() {
        let mut d = driver();
        let mut now = 100_000;
        let tk = Tk { state: TkState::Idle, since: 0, shown: 0, worn: None };
        let mut stopped = false;
        for _ in 0..5000 {
            now += 100;
            let i = Inputs { now, menu_open: true, owner_active: false, copy: Some(1), body: Some(7), gender: 0, section_active: true, cam_still_since: Some(0), tk, failed: &[], grab: None, visible: &[], strip: &[], skip: &|_| false, pose_ready: true };
            let out = d.step(&i);
            stopped |= out.iter().any(|a| matches!(a, Action::Log(l) if l.contains("switched off")));
        }
        assert!(stopped && d.stopped() == Some("frame_copies_never_complete"));
        assert!(d.view_override().is_none());
    }

    #[test]
    fn closed_menu_and_missing_camera_pause() {
        let mut d = driver();
        let tk = Tk { state: TkState::Idle, since: 0, shown: 0, worn: None };
        for (open, cam, body, want) in [(false, true, Some(7), "menu_closed"), (true, false, Some(7), "no_section_camera"), (true, true, None, "body_unknown")] {
            let i = Inputs { now: 100_000, menu_open: open, owner_active: false, copy: Some(1), body, gender: 0, section_active: cam, cam_still_since: Some(0), tk, failed: &[], grab: None, visible: &[], strip: &[], skip: &|_| false, pose_ready: true };
            let out = d.step(&i);
            assert!(out.iter().any(|a| matches!(a, Action::Log(l) if l.contains(want))), "{want}: {out:?}");
            assert!(!out.iter().any(|a| matches!(a, Action::Pick(_) | Action::Grab(_))));
        }
        let mut off = Driver::new(Config::default(), queue());
        let i = Inputs { now: 100_000, menu_open: true, owner_active: false, copy: Some(1), body: Some(7), gender: 0, section_active: true, cam_still_since: Some(0), tk, failed: &[], grab: None, visible: &[], strip: &[], skip: &|_| false, pose_ready: true };
        assert!(!off.step(&i).iter().any(|a| matches!(a, Action::Pick(_) | Action::Clear { .. } | Action::Grab(_))));
    }

    // ---- ported from Modmee (KLVS, Z-ROX): black retake, readiness floor; our dark retake and streaming check

    fn flat(v: u8) -> Small {
        Small { w: CARD_W, h: CARD_H, px: (0..CARD_W * CARD_H).flat_map(|_| [v, v, v, 255]).collect() }
    }

    #[test]
    fn black_dark_and_sharpening_checks() {
        assert!(is_black(&flat(0)) && is_black(&flat(2)));
        assert!(!is_black(&flat(3)) && !is_black(&small(60)));
        assert_eq!(retake_reason(&flat(0), None), Some("black"));
        assert_eq!(retake_reason(&flat(80), None), Some("black"), "no luma spread at all is a blank frame");
        assert_eq!(retake_reason(&small(60), None), None);
        assert_eq!(retake_reason(&small(20), Some(&small(160))), Some("dark"));
        assert_eq!(retake_reason(&small(140), Some(&small(160))), None);
        // a blurred picture then the same picture sharp: still streaming; the same frame twice: settled
        let sharp = Small { w: CARD_W, h: CARD_H, px: (0..CARD_W * CARD_H).flat_map(|i| { let v = if (i % CARD_W / 2 + i / CARD_W / 2) % 2 == 0 { 40 } else { 200 }; [v, v, v, 255] }).collect() };
        let soft = Small { w: CARD_W, h: CARD_H, px: sharp.px.chunks_exact(4).map(|p| (p[0] as u32 + 3 * 120) / 4).flat_map(|v| [v as u8, v as u8, v as u8, 255]).collect() };
        assert!(detail(&sharp) > detail(&soft) * 2.0);
        assert!(sharpening(&soft, &sharp));
        assert!(!sharpening(&sharp, &sharp) && !sharpening(&sharp, &soft));
        assert_eq!(detail(&Small { w: 1, h: 1, px: vec![0; 4] }), 0.0);
    }

    #[test]
    fn settle_and_stream_check_keys() {
        let (c, w) = Config::parse("card_capture_settle_ms = 650\ncard_capture_stream_check = on\n");
        assert_eq!((c.settle_ms, c.stream_check, w.len()), (650, true, 0));
        for bad in ["card_capture_settle_ms = 10", "card_capture_settle_ms = 99999", "card_capture_settle_ms = x"] {
            let (c, w) = Config::parse(bad);
            assert_eq!((c.settle_ms, w.len()), (SETTLE_MS, 1), "{bad}");
        }
        let (c, w) = Config::parse("card_capture_stream_check = maybe");
        assert_eq!((c.stream_check, w.len()), (false, 1));
    }

    /// Runs one item (view 1) to its end; `frame_of(n)` is the frame after the item showed, for the n-th time it
    /// showed (the copy may be re-dressed by a retake? no: it stays; n counts grabs of item frames).
    fn run_one(cfg: Config, item_frame: &dyn Fn(u32) -> Small) -> (Driver, World, u64) {
        let mut d = Driver::new(cfg, Queue::new(vec![job(1, 1, "Shirts", 0)]));
        let mut w = World::new();
        let start = w.now;
        let mut grabs = 0u32;
        let mut done_at = 0;
        for _ in 0..3000 {
            let asked = w.pending_grab;
            w.run(&mut d, 100, false, Some(1));
            if asked.is_some() && matches!(w.tk.state, TkState::Showing(_)) {
                grabs += 1;
            }
            if matches!(w.tk.state, TkState::Showing(_)) {
                w.frame = item_frame(grabs);
                // the takeover reads the worn list back one tick (about 1 s, run r17w 12-11) after it showed the item
                if w.now == w.tk.shown + 1_000 {
                    w.tk.since = w.now;
                }
            }
            if done_at == 0 && (!w.saves().is_empty() || d.stats.failed > 0) {
                done_at = w.now - start;
            }
        }
        (d, w, done_at)
    }

    fn cfg_on() -> Config {
        Config { on: true, order: Order::Catalog, idle_ms: 1_000, ..Config::default() }
    }

    #[test]
    fn a_black_picture_is_taken_again_then_kept() {
        // black for the first 3 item frames (one stability pair and a bit), then the real picture
        let (d, w, _) = run_one(cfg_on(), &|n| if n < 3 { flat(0) } else { small(140) });
        assert_eq!(w.saves(), vec![(1, None)]);
        assert!(d.stats.retakes >= 1 && d.stats.failed == 0, "{:?}", d.stats);
        assert!(w.log.iter().any(|a| matches!(a, Action::Log(l) if l.contains("picture black, taken again (1 of 2)"))));
    }

    #[test]
    fn a_picture_black_every_time_fails_after_two_retakes() {
        let (d, w, _) = run_one(cfg_on(), &|_| flat(0));
        assert!(w.saves().is_empty());
        assert_eq!(d.stats.retakes, u32::from(MAX_RETAKES) * u32::from(MAX_TRIES), "{:?}", d.stats);
        assert_eq!(d.stats.failed, u32::from(MAX_TRIES));
        assert!(w.log.iter().any(|a| matches!(a, Action::Log(l) if l.contains("black after retakes"))));
    }

    #[test]
    fn a_dark_picture_is_retaken_and_then_saved_all_the_same() {
        // a black mask: far darker than the base (luma 60 +) every time; kept after the retakes
        let (d, w, _) = run_one(cfg_on(), &|_| small(8));
        assert_eq!(w.saves().len(), 1);
        assert_eq!(d.stats.retakes, u32::from(MAX_RETAKES));
        assert_eq!(d.stats.failed, 0);
    }

    #[test]
    fn a_shorter_settle_takes_the_picture_sooner() {
        let (_, w1, slow) = run_one(cfg_on(), &|_| small(140));
        let (_, w2, fast) = run_one(Config { settle_ms: 650, ..cfg_on() }, &|_| small(140));
        assert_eq!((w1.saves(), w2.saves()), (vec![(1, None)], vec![(1, None)]));
        assert!(fast + 1_500 <= slow, "fast {fast} ms, slow {slow} ms");
    }

    #[test]
    fn fast_mode_keys() {
        let (c, w) = Config::parse("card_capture_fast = on\n");
        assert_eq!((c.fast, c.settle_ms, c.stream_check, c.stable_run, w.len()), (true, FAST_SETTLE_MS, true, FAST_STABLE_RUN, 0));
        // an explicit settle after it still wins; the stream check can be switched back off
        let (c, _) = Config::parse("card_capture_fast = on\ncard_capture_settle_ms = 500\ncard_capture_stream_check = off\n");
        assert_eq!((c.settle_ms, c.stream_check), (500, false));
        let (c, w) = Config::parse("card_capture_fast = sometimes");
        assert_eq!((c.fast, w.len()), (false, 1));
    }

    #[test]
    fn fast_mode_does_not_wait_for_the_worn_readback() {
        let fast_cfg = Config::parse("card_capture = on\ncard_capture_order = catalog\ncard_capture_idle_s = 1\ncard_capture_fast = on\n").0;
        let (_, w1, slow) = run_one(cfg_on(), &|_| small(140));
        let (d2, w2, fast) = run_one(fast_cfg, &|_| small(140));
        assert_eq!((w1.saves(), w2.saves()), (vec![(1, None)], vec![(1, None)]));
        // the item frame per item: default waits readback + 2.5 s; fast takes 0.3 s after showing plus two pairs
        eprintln!("one item incl. base: fast {fast} ms, default {slow} ms");
        assert!(fast + 2_500 <= slow, "fast {fast} ms, slow {slow} ms");
        assert_eq!(d2.stats.failed, 0);
    }

    #[test]
    fn fast_mode_waits_while_the_picture_still_sharpens() {
        let fast_cfg = Config { slow_pct: SLOW_PCT, on: true, order: Order::Catalog, idle_ms: 1_000, fast: true, settle_ms: FAST_SETTLE_MS, stream_check: true, stable_run: FAST_STABLE_RUN, prefetch: false };
        // the item's texture sharpens over its first three frames (mips streaming in), then holds
        let pic = |n: u32| {
            let k = n.min(3) as u16;
            Small { w: CARD_W, h: CARD_H, px: (0..CARD_W * CARD_H).flat_map(|i| { let hi = (i % CARD_W / 2 + i / CARD_W / 2) % 2 == 0; let v = (120 + if hi { k * 15 } else { 0 }) as u8; let v = if hi { v } else { 120 - (k * 15) as u8 }; [v, v, v, 255] }).collect() }
        };
        let (_, w, _) = run_one(fast_cfg, &pic);
        let saved: Vec<&Capture> = w.log.iter().filter_map(|a| if let Action::Save(c) = a { Some(c) } else { None }).collect();
        assert_eq!(saved.len(), 1);
        assert_eq!(detail(&saved[0].img), detail(&pic(9)), "kept only once fully sharp");
    }

    #[test]
    fn prefetch_names_the_next_item_once_per_item() {
        let (c, _) = Config::parse("card_capture_fast = on\n");
        assert!(c.prefetch);
        let (c, _) = Config::parse("card_capture_fast = on\ncard_capture_prefetch = off\n");
        assert!(!c.prefetch);
        let mut d = Driver::new(Config { prefetch: true, ..cfg_on() }, Queue::new(vec![job(1, 1, "Shirts", 0), job(2, 1, "Shirts", 0), job(3, 1, "Shirts", 0)]));
        let mut w = World::new();
        w.run(&mut d, 60_000, false, Some(1));
        let pre: Vec<u32> = w.log.iter().filter_map(|a| if let Action::Prefetch(x) = a { Some(*x) } else { None }).collect();
        assert_eq!(pre, vec![2, 3, 0], "item 1 shows: 2 loads ahead; item 2: 3; item 3: nothing left; then cleared at the end");
        assert_eq!(w.saves().len(), 3);
        // off: none
        let mut d = Driver::new(cfg_on(), Queue::new(vec![job(1, 1, "Shirts", 0), job(2, 1, "Shirts", 0)]));
        let mut w = World::new();
        w.run(&mut d, 60_000, false, Some(1));
        assert!(!w.log.iter().any(|a| matches!(a, Action::Prefetch(_))));
    }

    #[test]
    fn one_job_per_card_lead_only() {
        let jobs: Vec<Job> = (1..=7).map(|i| job(i, 1, "Shirts", 0)).collect();
        // card A: plain 1 with colour swatches 2, 3; card B: 4 alone; card C: print 6 shown as its own card lead, 5 a
        // swatch on it; item 7 is on no card (folded away by the browser)
        let e: Vec<String> = Vec::new();
        let l3 = vec![String::new(), "Red".to_string(), "Blue".to_string()];
        let l1 = vec![String::new()];
        let l2 = vec!["Print".to_string(), "Red".to_string()];
        let cards: [(&[u32], &[String]); 3] = [(&[1, 2, 3], &l3), (&[4], &l1), (&[6, 5], &l2)];
        let _ = &e;
        let kept: Vec<u32> = lead_jobs(jobs, &cards).iter().map(|j| j.item).collect();
        assert_eq!(kept, vec![1, 4, 6]);
        // demand order still works on the kept jobs: an on-screen card goes first
        let q = Queue::new(lead_jobs((1..=7).map(|i| job(i, 1, "Shirts", 0)).collect(), &cards));
        // a tattoo card in outline / shaded / colored: the colored one is its picture, whatever the lead
        let lab = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<String>>();
        assert_eq!(card_lead(&[10, 11, 12], &lab(&["Outline", "Shaded", "Colored"])), Some(12));
        assert_eq!(card_lead(&[10, 11, 12], &lab(&["Black Outline", "Shaded", "Full Colour"])), Some(12));
        assert_eq!(card_lead(&[10, 11], &lab(&["Color", "Outline"])), Some(10));
        assert_eq!(card_lead(&[10, 11], &lab(&["Red", "Blue"])), Some(10), "no outline / shaded: the lead");
        assert_eq!(card_lead(&[10, 11], &lab(&["Outline", "Shaded"])), Some(10), "no colored one: the lead");
        assert_eq!(card_lead(&[], &[]), None);
        assert_eq!(q.len(), 3);
        assert_eq!(q.next(7, 0, Order::Demand, None, &[6], &[], &|_| false).map(|j| j.item), Some(6));
        assert_eq!(q.next(7, 0, Order::Demand, None, &[], &[2, 3], &|_| false).map(|j| j.item), Some(1), "swatches are no jobs");
    }

    #[test]
    fn tattoos_of_one_place_are_taken_together() {
        // catalog order mixes the sides; the queue's view grouping keeps each aim's tattoos in a row
        let c = |v: u8, q: u8| aim_code(v, q) | PARLOR_BIT;
        // a shirt (upper view, no parlor) between them in the catalog: all tattoos still come as one block after it
        let jobs = vec![job(1, c(6, 1), "Neck Tattoos", 0), job(9, 1, "Shirts", 0), job(2, c(6, 3), "Neck Tattoos", 0), job(3, c(6, 1), "Neck Tattoos", 0), job(4, c(6, 3), "Neck Tattoos", 0)];
        let mut q = Queue::new(jobs);
        let mut order = Vec::new();
        let mut cur = None;
        while let Some(j) = q.next(7, 0, Order::Demand, cur, &[], &[], &|_| false) {
            cur = Some(j.view);
            order.push(j.item);
            q.mark_done((j.item, 0, 7));
        }
        assert_eq!(order, vec![9, 1, 3, 2, 4]);
    }

    #[test]
    fn nails_are_one_posed_block_and_close_ups_settle_looser() {
        let n = nails_code();
        assert_eq!((view_token(n), code_quadrant(n)), ("hand", 0));
        assert!(n & NAILS_BIT != 0 && n != 255);
        assert!(close_up(n) && close_up(aim_code(7, 1)) && close_up(8) && !close_up(1) && !close_up(aim_code(6, 1)));
        // nails come after tattoos and everything else, together
        let jobs = vec![job(1, n, "Nails", 2), job(2, 9, "Rings", 0), job(3, tattoo_aim(None, "Back Tattoos"), "Back Tattoos", 0), job(4, n, "Nails", 2)];
        let mut q = Queue::new(jobs);
        let mut order = Vec::new();
        let mut cur = None;
        while let Some(j) = q.next(7, 0, Order::Demand, cur, &[], &[], &|_| false) {
            cur = Some(j.view);
            order.push(j.item);
            q.mark_done((j.item, 0, 7));
        }
        assert_eq!(order, vec![2, 3, 1, 4]);
        // a pair a close-up accepts but a normal view does not
        let d = PairDiff { full: 6.0, low: 4.0, low_changed: 0.04 };
        assert!(!d.stable() && d.stable_close());
        // an even brightness drift (the overnight neck refusals) is still; real motion is not
        assert!(PairDiff { full: 8.9, low: 4.8, low_changed: 0.0 }.stable());
        assert!(PairDiff { full: 10.9, low: 5.1, low_changed: 0.001 }.stable());
        assert!(!PairDiff { full: 10.8, low: 8.1, low_changed: 0.068 }.stable());
        assert!(!PairDiff { full: 10.0, low: 5.0, low_changed: 0.03 }.stable());
        assert!(!PairDiff { full: 9.0, low: 7.0, low_changed: 0.2 }.stable_close());
    }

    #[test]
    fn staging_dir_is_a_plain_folder_name() {
        assert_eq!(staging_dir(Some(" villain-wear-captures-staging ")).as_deref(), Some("villain-wear-captures-staging"));
        for bad in [None, Some(""), Some(".."), Some("../x"), Some("/tmp/x"), Some("a/b"), Some(".hidden"), Some("a b")] {
            assert_eq!(staging_dir(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn partner_diag_files_cards_under_the_copys_own_body() {
        let (lucia, jason) = (0x6b13_b6b4_3f95_9856u64, 0xfbf1_dae4_1545_b75du64);
        assert_eq!(capture_body(Some(lucia), jason, true, false, true), Some(jason));
        assert_eq!(capture_body(Some(lucia), jason, true, false, false), Some(lucia), "no diagnostic: unchanged");
        assert_eq!(capture_body(Some(lucia), jason, true, true, true), Some(lucia), "parlor copy keeps the player's key");
        assert_eq!(capture_body(Some(lucia), 0, true, false, true), Some(lucia));
        assert_eq!(capture_body(Some(lucia), jason, false, false, true), Some(lucia), "no copy of ours");
        assert_eq!(capture_body(None, jason, true, false, true), Some(jason));
    }

    #[test]
    fn skip_list() {
        let s = parse_skip("card_capture = on\ncard_capture_skip = Tattoos, Nails ,,Bras & Bikini Tops\n");
        assert_eq!(s, vec!["tattoos", "nails", "bras & bikini tops"]);
        assert!(skipped("Back of Left Leg Tattoos", &s) && skipped("Tattoos", &s) && skipped("Nails", &s) && skipped("Bras & Bikini Tops", &s));
        assert!(!skipped("Shirts", &s) && !skipped("Underwear", &s));
        assert!(parse_skip("").is_empty() && !skipped("Nails", &[]));
    }

    #[test]
    fn parlor_plan_retags_tattoo_jobs_into_a_lucia_group() {
        let c = |v: u8, q: u8| aim_code(v, q) | PARLOR_BIT;
        let jobs = vec![job(1, c(6, 1), "Neck Tattoos", 0), job(9, 1, "Shirts", 0), job(2, c(6, 1), "Neck Tattoos", 0), job(3, c(1, 0), "Torso Tattoos", 0)];
        let mut q = Queue::new(jobs);
        // Mandy refused item 1: it goes on Lucia, in its own group after the Mandy ones
        let refused = [1u32];
        assert_eq!(q.retag(&|j| parlor_code(j.view, refused.contains(&j.item))), 1);
        assert_eq!(q.retag(&|j| parlor_code(j.view, refused.contains(&j.item))), 0, "the same plan again changes nothing");
        let mut order = Vec::new();
        let mut cur = None;
        while let Some(j) = q.next(7, 0, Order::Demand, cur, &[], &[], &|_| false) {
            cur = Some(j.view);
            order.push((j.item, j.view & LUCIA_BIT != 0));
            q.mark_done((j.item, 0, 7));
        }
        assert_eq!(order, vec![(9, false), (3, false), (2, false), (1, true)]);
        assert_eq!(parlor_code(1, true), 1, "not a tattoo job: unchanged");
        assert_eq!(parlor_code(c(6, 1) | LUCIA_BIT, false), c(6, 1));
        // the view, side and aim survive the bit
        let a = tattoo_aim(Some("tattooleglwrrtbck"), "Back of Right Leg Tattoos");
        let l = parlor_code(a, true);
        assert_eq!((code_view(l), code_quadrant(l), code_aim(l)), (code_view(a), code_quadrant(a), code_aim(a)));
    }

    #[test]
    fn cards_shown_on_mandy_are_marked_in_the_variation_column() {
        assert_eq!(shown_on(None, "Mandy").as_deref(), Some("shown on Mandy"));
        assert_eq!(shown_on(Some("Colored".into()), "Mandy").as_deref(), Some("Colored (shown on Mandy)"));
        let long = shown_on(Some("x".repeat(80)), "Mandy").unwrap();
        assert!(long.len() <= 64 && long.ends_with("(shown on Mandy)"), "{long}");
        let e = shown_on(Some("é".repeat(40)), "Mandy").unwrap();
        assert!(e.len() <= 64 && e.ends_with("(shown on Mandy)"));
    }

    #[test]
    fn a_block_that_waited_is_captured_after_nothing_was_left() {
        let cfg = Config { on: true, ..Config::default() };
        let mut d = Driver::new(cfg, Queue::new(vec![job(1, aim_code(6, 1) | PARLOR_BIT, "Neck Tattoos", 0)]));
        let tk = Tk { state: TkState::Idle, since: 0, shown: 0, worn: None };
        fn wait(_: u32) -> bool {
            true
        }
        fn go(_: u32) -> bool {
            false
        }
        let i = |skip: &'static dyn Fn(u32) -> bool| Inputs { now: 100_000, menu_open: true, owner_active: false, copy: Some(1), body: Some(7), gender: 0, section_active: true, cam_still_since: Some(0), tk, failed: &[], grab: None, visible: &[], strip: &[], skip, pose_ready: true };
        let out = d.step(&i(&wait));
        assert!(out.iter().any(|a| matches!(a, Action::Log(l) if l.contains("nothing left"))));
        assert!(!d.capturing());
        let out = d.step(&i(&go));
        assert!(d.capturing(), "the waiting block runs as a capture (world held, camera centred)");
        assert!(out.contains(&Action::View(Some(aim_code(6, 1) | PARLOR_BIT))));
    }

    #[test]
    fn parlor_copy_wanted_only_while_tattoo_cards_are_left() {
        // owner 12-11 run 37: Mandy only for tattoo card captures; no tattoo card left, no parlor copy
        let none = |_: u32| false;
        let mut q = Queue::new(vec![job(1, 1, "Shirts", 0), job(2, 6 | PARLOR_BIT, "Left Arm Tattoos", 0), job(3, 6 | PARLOR_BIT, "Back Tattoos", 1)]);
        assert!(q.tattoos_left(7, 2, &none));
        q.mark_done((2, 0, 7));
        assert!(!q.tattoos_left(7, 2, &none), "the man's tattoo is not for her body");
        assert!(q.tattoos_left(7, 1, &none));
        q.mark_done((3, 0, 7));
        assert!(!q.tattoos_left(7, 0, &none), "only the shirt left");
        assert!(q.tattoos_left(8, 0, &none), "another body's cards are its own");
        assert!(!Queue::new(vec![job(1, 1, "Shirts", 0)]).tattoos_left(7, 2, &none));
        // only tattoos the capture will never take (refused / dropped by the game) left: not wanted any more
        let q = Queue::new(vec![job(2, 6 | PARLOR_BIT, "Left Arm Tattoos", 0), job(3, 6 | PARLOR_BIT, "Back Tattoos", 0)]);
        assert!(q.tattoos_left(7, 2, &|i| i == 2), "item 3 still to take");
        assert!(!q.tattoos_left(7, 2, &|i| i == 2 || i == 3), "both never taken");
    }

    /// 12-14 overnight: a head tattoo's Face base never settled and switched the whole capture off, every batch.
    #[test]
    fn a_view_whose_base_never_settles_is_given_up_and_the_rest_goes_on() {
        let mut d = Driver::new(Config { on: true, order: Order::Catalog, ..Config::default() }, Queue::new(vec![job(1, 5, "Tattoos", 0), job(2, 1, "T-Shirts & Tops", 0)]));
        let mut out = Vec::new();
        for _ in 0..MAX_BASE_FAILS {
            d.fail(Target::Base(5), 7, "unstable", &mut out);
        }
        assert!(d.stopped.is_none(), "{out:?}");
        assert!(out.iter().any(|a| matches!(a, Action::Log(l) if l.contains("view face given up"))), "{out:?}");
        assert_eq!(d.queue.next(7, 0, Order::Catalog, None, &[], &[], &|_| false).map(|j| j.item), Some(2));
        // another body still gets the view
        assert_eq!(d.queue.next(8, 0, Order::Catalog, None, &[], &[], &|_| false).map(|j| j.item), Some(1));
        // a scene where view after view fails: the capture stops as before
        for v in [1, 2] {
            for _ in 0..MAX_BASE_FAILS {
                d.fail(Target::Base(v), 7, "unstable", &mut out);
            }
        }
        assert_eq!(d.stopped, Some("base_never_settles"));
    }

    fn scales(w: &World) -> Vec<Option<f32>> {
        w.log.iter().filter_map(|a| if let Action::TimeScale(x) = a { Some(*x) } else { None }).collect()
    }

    #[test]
    fn slow_time_is_for_face_neck_ear_and_escalated_views_only() {
        for v in [5u8, 6, 7] {
            assert_eq!(needs_slow(aim_code(v, 1), false, SLOW_PCT), Some(0.2), "view {v}");
        }
        for v in [0u8, 1, 2, 3, 4, 8, 9, 10] {
            assert_eq!(needs_slow(aim_code(v, 0), false, SLOW_PCT), None, "view {v}");
            assert_eq!(needs_slow(aim_code(v, 0), true, SLOW_PCT), Some(0.2), "escalated view {v}");
        }
        assert_eq!(needs_slow(aim_code(5, 0), true, 100), None, "1.0 = off");
        assert_eq!(Config::parse("card_capture_slow_time_scale = 0.35\n").0.slow_pct, 35);
        assert_eq!(Config::parse("card_capture_slow_time_scale = 1.0\n").0.slow_pct, 100);
        let (c, w) = Config::parse("card_capture_slow_time_scale = 0\n");
        assert_eq!((c.slow_pct, w.len()), (SLOW_PCT, 1));
    }

    #[test]
    fn the_scale_is_slow_on_a_face_view_and_back_to_normal_when_the_view_changes() {
        let mut d = Driver::new(Config { on: true, order: Order::Catalog, ..Config::default() }, Queue::new(vec![job(1, 5, "Hair", 0), job(2, 1, "Shirts", 0)]));
        let mut w = World::new();
        w.run(&mut d, 80_000, false, Some(9));
        let ix = |p: &dyn Fn(&Action) -> bool| w.log.iter().position(|a| p(a)).unwrap();
        let slow = ix(&|a| *a == Action::TimeScale(Some(0.2)));
        let face = ix(&|a| *a == Action::View(Some(5)));
        let upper = ix(&|a| *a == Action::View(Some(1)));
        let back = ix(&|a| *a == Action::TimeScale(None));
        assert!(face < slow && slow < upper && upper < back, "{:?}", scales(&w));
        // the upper view is stable: no slow time again; nothing left slowed at the end
        assert_eq!(scales(&w), vec![Some(0.2), None]);
    }

    #[test]
    fn an_unstable_base_slows_the_retry_of_a_normally_fast_view() {
        let mut fresh = Driver::new(Config { on: true, order: Order::Catalog, ..Config::default() }, Queue::new(vec![job(1, 1, "Shirts", 0)]));
        let mut w = World::new();
        w.run(&mut fresh, 30_000, false, Some(9));
        assert!(scales(&w).is_empty(), "{:?}", scales(&w));
        let mut d = Driver::new(Config { on: true, order: Order::Catalog, ..Config::default() }, Queue::new(vec![job(1, 1, "Shirts", 0)]));
        let mut out = Vec::new();
        d.fail(Target::Base(1), 7, "unstable: best of 6 pairs", &mut out);
        let mut w = World::new();
        w.run(&mut d, 30_000, false, Some(9));
        assert_eq!(scales(&w).first(), Some(&Some(0.2)), "{:?}", scales(&w));
        assert_eq!(scales(&w).last(), Some(&None));
        // another failure kind does not escalate
        let mut d = Driver::new(Config { on: true, order: Order::Catalog, ..Config::default() }, Queue::new(vec![job(1, 1, "Shirts", 0)]));
        d.fail(Target::Base(1), 7, "black after retakes", &mut out);
        let mut w = World::new();
        w.run(&mut d, 30_000, false, Some(9));
        assert!(scales(&w).is_empty());
    }

    #[test]
    fn the_scale_goes_back_on_owner_input_menu_close_and_stop() {
        let faces = || Driver::new(Config { on: true, order: Order::Catalog, ..Config::default() }, Queue::new(vec![job(1, 5, "Hair", 0), job(2, 5, "Hair", 0), job(3, 5, "Hair", 0)]));
        // owner input
        let mut d = faces();
        let mut w = World::new();
        w.run(&mut d, 12_000, false, Some(9));
        assert_eq!(scales(&w), vec![Some(0.2)]);
        w.run(&mut d, 100, true, Some(9));
        assert_eq!(scales(&w), vec![Some(0.2), None]);
        // the pause (photo session hold): held means paused too
        let mut d = faces();
        let mut w = World::new();
        w.run(&mut d, 12_000, false, Some(9));
        d.set_hold(Some("photo_spot"));
        w.run(&mut d, 100, false, Some(9));
        assert_eq!(scales(&w), vec![Some(0.2), None]);
        // stopped
        let mut d = faces();
        let mut w = World::new();
        w.run(&mut d, 12_000, false, Some(9));
        let mut out = Vec::new();
        d.stop("test", &mut out);
        w.run(&mut d, 100, false, Some(9));
        assert_eq!(scales(&w), vec![Some(0.2), None]);
        // the copy gone (respawn): the view is given back
        let mut d = faces();
        let mut w = World::new();
        w.run(&mut d, 12_000, false, Some(9));
        w.run(&mut d, 500, false, None);
        assert_eq!(scales(&w), vec![Some(0.2), None]);
    }

    #[test]
    fn outfit_body_override_replace_and_verdict_skip_not_visible() {
        let outfit0 = cac_core::outfits::look_id(0).unwrap();
        let outfit1 = cac_core::outfits::look_id(1).unwrap();
        let lucia = 7u64;
        let mandy = 99u64;
        // item_verdict skips not_visible for outfits, keeps it for regular items
        let a = small(100);
        assert_eq!(item_verdict(1, &a, Some(&a), 28), Some("not_visible"));
        assert_eq!(item_verdict(outfit0, &a, Some(&a), 28), None);
        assert_eq!(item_verdict(outfit0, &a, None, 28), Some("no_base"));

        // replace_outfits swaps outfit jobs without dropping catalog jobs, and body_override keys Save/done/fail
        let mut q = Queue::new(vec![job(1, 1, "Shirts", 0)]);
        let mut o0 = job(outfit0, 0, "Outfits", 0);
        o0.body_override = Some(lucia);
        let mut o1 = job(outfit1, 0, "Outfits", 0);
        o1.body_override = Some(lucia);
        assert_eq!(q.replace_outfits(vec![o0, o1]), 2);
        assert_eq!(q.len(), 3);
        q.mark_done((outfit0, 0, lucia));
        assert_eq!(q.remaining(lucia, 0, &|_| false), 2);

        // switch to Mandy: same outfit IDs, new body_override -> outfit0 is NOT done for Mandy, outfit1 removed
        let mut m0 = job(outfit0, 0, "Outfits", 0);
        m0.body_override = Some(mandy);
        assert_eq!(q.replace_outfits(vec![m0]), 1);
        assert_eq!(q.len(), 2);
        assert_eq!(q.remaining(lucia, 0, &|_| false), 2, "shirt + Mandy outfit0");
        assert_eq!(q.next(lucia, 0, Order::Demand, None, &[], &[], &|_| false).unwrap().body_override, Some(mandy));

        // Driver saves under body_override (mandy) while keeping base under copy body (lucia), and skips not_visible
        let mut m0_only = job(outfit0, 0, "Outfits", 0);
        m0_only.body_override = Some(mandy);
        let mut d = Driver::new(Config { on: true, order: Order::Catalog, ..Config::default() }, Queue::new(vec![m0_only]));
        let mut w = World::new();
        let mut steps = 0;
        while w.saves().is_empty() && steps < 600 {
            w.run(&mut d, 100, false, Some(1));
            if matches!(w.tk.state, TkState::Showing(_)) {
                w.frame = small(60); // identical to base
            }
            steps += 1;
        }
        let saved: Vec<(u32, u64, Option<&'static str>)> = w.log.iter().filter_map(|act| if let Action::Save(c) = act { Some((c.job.item, c.body, c.qc)) } else { None }).collect();
        assert_eq!(saved, vec![(outfit0, mandy, None)]);
        assert!(d.queue.is_done((outfit0, 0, mandy)));
        assert!(!d.queue.is_done((outfit0, 0, lucia)));
    }
}
