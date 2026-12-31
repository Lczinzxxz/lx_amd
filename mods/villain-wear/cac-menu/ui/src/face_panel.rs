//! The Face screen's sliders (owner 12-11: Face tab from Modmee's work). A widget over `cac_body_pure::face`: the DLL
//! (`face_sculpt.rs`) publishes whether the preview character's skeleton is bound; this draws the sliders and writes
//! the choices back. Method, control table and ranges: Modmee sculpt.inc (KLVS, Z-ROX), GPL-3.0-or-later; credit
//! "KLVS and Z-ROX". Same handling as the Body screen (`body_panel.rs`): press on a track and drag, press on the
//! value to put that slider back, wheel scrolls; pad Up / Down pick a row (Reset all first), Left / Right step, A puts
//! the slider back or presses Reset all.

use cac_body_pure::eyes as ey;
use cac_body_pure::face as fp;

use crate::app::Key;
use crate::canvas::{Color, Rect};
use crate::spectrum_wheel::{self as sw, hsv_to_rgb, rgb_color, rgb_to_hex, rgb_to_hsv, WheelGeo};
use crate::gfx::{Align, Gfx};
use crate::text::Weight;
use crate::theme::*;

const ROW_H: f32 = 64.0;
const HEAD_H: f32 = 56.0;
const LABEL_W: f32 = 270.0;
const VALUE_W: f32 = 130.0;
const TOP_H: f32 = 76.0;
/// Fraction of the track either side of zero in which a drag snaps to the character's own.
const SNAP: f32 = 0.025;
const STEP: f32 = 0.02;

/// Height of the Eyes page's colour block (heading, own colour row, swatches, three sliders).
const COLOUR_H: f32 = 430.0;
const SWATCH_D: f32 = 40.0;
const SWATCH_GAP: f32 = 12.0;
/// The eye colour wheel (owner 12-13: the same hue ring and strength / brightness square as hair and fur colour).
const WHEEL_R: f32 = 100.0;
const WHEEL_RING: f32 = 22.0;

/// The page a panel shows (owner 12-13: Eyes is its own tab under Face, with the eye colour and the eye sliders).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Part {
    #[default]
    Face,
    Eyes,
}

fn in_part(part: Part, sect: &str) -> bool {
    (sect == "Eyes") == (part == Part::Eyes)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Colour,
    Head(usize),
    Slider(usize),
}

/// A pad stop: Reset all, the eye colour's rows (swatches, own colour, hue / strength / brightness), a slider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Foc {
    Reset,
    Swatches,
    Own,
    Hsv(u8),
    Slider(usize),
}

fn rows(part: Part) -> Vec<Row> {
    let mut v = Vec::new();
    if part == Part::Eyes {
        v.push(Row::Colour);
    }
    for (si, s) in fp::SECTIONS.iter().enumerate() {
        if !in_part(part, s) {
            continue;
        }
        v.push(Row::Head(si));
        for (i, c) in fp::FACE_CTLS.iter().enumerate() {
            if c.sect == *s {
                v.push(Row::Slider(i));
            }
        }
    }
    v
}

fn row_h(r: Row) -> f32 {
    match r {
        Row::Colour => COLOUR_H,
        Row::Head(_) => HEAD_H,
        Row::Slider(_) => ROW_H,
    }
}

/// The Face screen shows these sliders (feature on and its game routines matched).
pub fn enabled() -> bool {
    fp::lock().enabled
}

/// Reason Face editing is locked or waiting, when known.
pub fn reason() -> String {
    fp::lock().reason.clone()
}

/// Reset all, the eye colour's rows (Eyes page), then the sliders.
fn focus_list(part: Part) -> Vec<Foc> {
    let mut v = vec![Foc::Reset];
    if part == Part::Eyes {
        v.extend([Foc::Own, Foc::Swatches, Foc::Hsv(0), Foc::Hsv(1), Foc::Hsv(2)]);
    }
    v.extend(rows(part).into_iter().filter_map(|r| if let Row::Slider(i) = r { Some(Foc::Slider(i)) } else { None }));
    v
}

/// The colour block's parts, against its row rect `r`.
struct ColourLay {
    own_tile: Rect,
    own_btn: Rect,
    swatches: Vec<Rect>,
    wheel: WheelGeo,
    /// Hex and hue / strength / brightness read out beside the wheel.
    readout: Rect,
}

fn colour_lay(r: Rect) -> ColourLay {
    let own_tile = Rect::new(r.x, r.y + 70.0, 56.0, 56.0);
    let own_btn = Rect::new(r.right() - 200.0, r.y + 76.0, 200.0, 44.0);
    let per_row = (((r.w + SWATCH_GAP) / (SWATCH_D + SWATCH_GAP)).floor() as usize).max(1);
    let swatches = (0..ey::PRESETS.len())
        .map(|k| {
            let (row, col) = (k / per_row, k % per_row);
            Rect::new(r.x + col as f32 * (SWATCH_D + SWATCH_GAP), r.y + 146.0 + row as f32 * (SWATCH_D + 10.0), SWATCH_D, SWATCH_D)
        })
        .collect::<Vec<_>>();
    let y0 = swatches.last().map_or(r.y + 146.0, |s| s.bottom()) + 26.0;
    let wheel = WheelGeo::new(r.x + WHEEL_R + 4.0, y0 + WHEEL_R + 4.0, WHEEL_R, WHEEL_RING);
    let readout = Rect::new(r.x + 2.0 * WHEEL_R + 40.0, y0 + 20.0, (r.w - 2.0 * WHEEL_R - 40.0).max(80.0), 2.0 * WHEEL_R - 40.0);
    ColourLay { own_tile, own_btn, swatches, wheel, readout }
}

const HSV_NAMES: [&str; 3] = ["Hue", "Strength", "Brightness"];

/// One step from `pos` on `lo..hi`; crossing zero lands on zero (the character's own).
fn step_pos(pos: f32, lo: f32, hi: f32, dir: f32) -> f32 {
    let new = (pos + dir * STEP * (hi - lo)).clamp(lo, hi);
    if pos * new <= 0.0 && pos.abs() > 1e-7 {
        0.0
    } else {
        new
    }
}

/// How a value reads: scales as a percentage, moves in millimetres.
fn value_text(i: usize, v: f32) -> String {
    use fp::FKind::*;
    match fp::FACE_CTLS[i].kind {
        ScaleSide | ScaleUp | ScaleFwd | ScaleAll => format!("{:+.0}%", v * 100.0),
        _ => format!("{:+.1} mm", v * 1000.0),
    }
}

#[derive(Default)]
pub struct FacePanel {
    part: Part,
    scroll: f32,
    drag: Option<usize>,
    focus: usize,
    /// The wheel part being dragged: 0 the hue ring, 1 the strength / brightness square.
    hsv_drag: Option<u8>,
    /// The wheel's hue, kept while the strength is 0 (grey has no hue of its own).
    hue: f32,
    /// The swatch the pad points at.
    swatch: usize,
    /// The pad's focused swatch is being previewed (the mouse hover then leaves the preview alone).
    pad_preview: bool,
    /// The pointer as last seen (a move ends the pad's preview).
    last_mouse: Option<(f32, f32)>,
    /// True once the pointer has actually moved on the Eyes page (prevents auto-previewing a swatch under a stationary cursor on tab entry).
    hover_armed: bool,
}

impl FacePanel {
    pub fn new() -> FacePanel {
        FacePanel::default()
    }

    /// The Eyes tab's panel: the eye colour and the eye sliders (default focus on swatches so eyes are directly editable).
    pub fn eyes() -> FacePanel {
        FacePanel { part: Part::Eyes, focus: 2, ..FacePanel::default() }
    }

    pub fn clear_drag(&mut self) {
        self.drag = None;
        self.hsv_drag = None;
    }

    /// The page is left (another tab): no swatch is previewed and the pad's preview is over.
    pub fn release_preview(&mut self) {
        self.pad_preview = false;
        self.hover_armed = false;
        self.last_mouse = None;
        self.drag = None;
        self.hsv_drag = None;
        if self.part == Part::Eyes {
            ey::ui_hover(None);
        }
    }

    pub fn content_h(&self) -> f32 {
        TOP_H + rows(self.part).into_iter().map(row_h).sum::<f32>() + 20.0
    }

    /// The eye colour now (chosen, or `None` = own) and whether it can be changed, with the reason when not.
    fn eye_state() -> (Option<[u8; 3]>, Result<&'static str, &'static str>) {
        let g = ey::lock();
        let ok = if !g.enabled {
            // on Windows the setting has no part in it: eye colour is off only where the title's code was not recognised
            Err(if cfg!(windows) {
                "Eye colour does not work with this launcher version yet."
            } else {
                "Eye colour needs texture_override = on in villain-wear-render.txt."
            })
        } else {
            g.character.ok_or("Pick a character in the Model tab to change their eye colour.")
        };
        (g.rgb, ok)
    }

    /// Sets the eye colour from the wheel values (`k` the one that moved, to `t` in 0..1).
    fn set_hsv(&mut self, k: u8, t: f32) {
        let (rgb, st) = Self::eye_state();
        if st.is_err() {
            return;
        }
        let (h, s, v) = rgb_to_hsv(rgb.unwrap_or([0x6b, 0x43, 0x22]), self.hue);
        let (mut h, mut s, mut v) = (h, s, v);
        match k {
            0 => h = t.clamp(0.0, 1.0) * 359.0,
            1 => s = t.clamp(0.0, 1.0),
            _ => v = t.clamp(0.0, 1.0),
        }
        self.hue = h;
        ey::ui_set(Some(hsv_to_rgb(h, s, v)));
    }

    /// The square: strength `s` and brightness `v` together (0..1 each).
    fn set_sv(&mut self, s: f32, v: f32) {
        let (rgb, st) = Self::eye_state();
        if st.is_err() {
            return;
        }
        let (h, _, _) = rgb_to_hsv(rgb.unwrap_or([0x6b, 0x43, 0x22]), self.hue);
        self.hue = h;
        ey::ui_set(Some(hsv_to_rgb(h, s.clamp(0.0, 1.0), v.clamp(0.0, 1.0))));
    }

    /// The ring: hue `deg`; from the character's own or a near-grey colour, strength and brightness come up so the
    /// hue shows (as the hair wheel does).
    fn set_hue(&mut self, deg: f32) {
        let (rgb, st) = Self::eye_state();
        if st.is_err() {
            return;
        }
        let (_, s, v) = rgb_to_hsv(rgb.unwrap_or([0x6b, 0x43, 0x22]), self.hue);
        let (s, v) = if rgb.is_none() || s < 0.15 || v < 0.15 { (s.max(0.8), v.max(0.8)) } else { (s, v) };
        self.hue = deg.rem_euclid(360.0).min(359.0);
        ey::ui_set(Some(hsv_to_rgb(self.hue, s, v)));
    }

    fn hsv_of(&self, rgb: Option<[u8; 3]>) -> [f32; 3] {
        let (h, s, v) = rgb_to_hsv(rgb.unwrap_or([0x6b, 0x43, 0x22]), self.hue);
        [h / 359.0, s, v]
    }

    /// True when the Eyes tab's pad focus is on the RGB colour wheel (`Hue` / `Strength` / `Brightness`).
    pub fn wheel_focused(&self) -> bool {
        if self.part != Part::Eyes {
            return false;
        }
        let list = focus_list(self.part);
        matches!(list.get(self.focus.min(list.len().saturating_sub(1))), Some(Foc::Hsv(_)))
    }

    /// Gamepad sticks on the Eyes RGB wheel: left stick points at a hue on the outer ring,
    /// right stick moves in the inner S/V square (right: more strength, up: brighter).
    pub fn stick(&mut self, left: (f32, f32), right: (f32, f32), dt_s: f32) -> bool {
        if self.part != Part::Eyes {
            return false;
        }
        let (rgb, st) = Self::eye_state();
        if st.is_err() {
            return false;
        }
        let (mut h, mut s, mut v) = rgb_to_hsv(rgb.unwrap_or([0x6b, 0x43, 0x22]), self.hue);
        let mut changed = false;
        if let Some(nh) = sw::stick_hue(left) {
            if rgb.is_none() || s < 0.15 || v < 0.15 {
                s = s.max(0.8);
                v = v.max(0.8);
            }
            let nh = nh.rem_euclid(360.0).min(359.0);
            if (nh - h).abs() >= 0.5 || rgb.is_none() {
                h = nh;
                changed = true;
            }
        }
        if right != (0.0, 0.0) {
            let ns = (s + right.0 * sw::STICK_RATE * dt_s).clamp(0.0, 1.0);
            let nv = (v + right.1 * sw::STICK_RATE * dt_s).clamp(0.0, 1.0);
            if (ns - s).abs() >= 1e-4 || (nv - v).abs() >= 1e-4 || rgb.is_none() {
                s = ns;
                v = nv;
                changed = true;
            }
        }
        if !changed {
            return false;
        }
        self.hue = h;
        ey::ui_set(Some(hsv_to_rgb(h, s, v)));
        true
    }

    fn clamp_scroll(&mut self, view: Rect) {
        self.scroll = self.scroll.clamp(0.0, (self.content_h() - view.h).max(0.0));
    }

    fn layout(&self, view: Rect) -> Vec<(Row, Rect)> {
        let mut y = view.y + TOP_H - self.scroll;
        rows(self.part)
            .into_iter()
            .map(|r| {
                let rect = Rect::new(view.x + PAD, y, view.w - 2.0 * PAD - 16.0, row_h(r));
                y += row_h(r);
                (r, rect)
            })
            .collect()
    }

    fn reset_button(view: Rect) -> Rect {
        Rect::new(view.right() - PAD - 16.0 - 190.0, view.y + 14.0, 190.0, 44.0)
    }

    fn track_rect(r: Rect) -> Rect {
        Rect::new(r.x + LABEL_W, r.y + 29.0, (r.w - LABEL_W - VALUE_W).max(10.0), 6.0)
    }

    /// The first row has the focus (Up from here goes to the top bar).
    pub fn at_top(&self) -> bool {
        self.focus == 0
    }

    pub fn key(&mut self, view: Rect, k: Key) -> bool {
        let list = focus_list(self.part);
        self.focus = self.focus.min(list.len() - 1);
        let dir = if k == Key::Right { 1.0 } else { -1.0 };
        match k {
            Key::Up => self.focus = self.focus.saturating_sub(1),
            Key::Down => self.focus = (self.focus + 1).min(list.len() - 1),
            Key::Left | Key::Right => match list[self.focus] {
                Foc::Slider(i) => {
                    let (live, pos) = {
                        let s = fp::lock();
                        (s.enabled && s.ready, s.values.0[i])
                    };
                    if live {
                        let c = fp::FACE_CTLS[i];
                        fp::ui_set(i, step_pos(pos, c.lo, c.hi, dir));
                    }
                }
                Foc::Swatches => {
                    let n = ey::PRESETS.len();
                    self.swatch = if k == Key::Right { (self.swatch + 1) % n } else { (self.swatch + n - 1) % n };
                }
                Foc::Hsv(c) => {
                    let (rgb, st) = Self::eye_state();
                    if st.is_ok() {
                        let t = self.hsv_of(rgb)[c as usize];
                        self.set_hsv(c, t + dir * 0.02);
                    }
                }
                _ => {}
            },
            Key::Accept => match list[self.focus] {
                Foc::Reset => self.reset_all(),
                Foc::Slider(i) => {
                    let live = {
                        let s = fp::lock();
                        s.enabled && s.ready
                    };
                    if live {
                        fp::ui_set(i, 0.0);
                    }
                }
                Foc::Swatches => {
                    if Self::eye_state().1.is_ok() {
                        ey::ui_set(Some(ey::PRESETS[self.swatch].1));
                    }
                }
                Foc::Own => {
                    let (rgb, st) = Self::eye_state();
                    if st.is_ok() {
                        if rgb.is_some() {
                            ey::ui_set(None);
                        } else {
                            ey::ui_set(Some(ey::PRESETS[self.swatch].1));
                        }
                    }
                }
                Foc::Hsv(_) => {}
            },
            _ => return false,
        }
        // Preview the focused swatch immediately whenever pad focus is on Swatches (Up/Down or Left/Right).
        self.pad_preview = self.part == Part::Eyes
            && list.get(self.focus) == Some(&Foc::Swatches);
        ey::ui_hover(if self.pad_preview { Some(ey::PRESETS[self.swatch].1) } else { None });
        self.scroll_to_focus(view);
        true
    }

    /// Reset all: this page's sliders back to the character's own (and on Eyes, the eye colour too).
    fn reset_all(&self) {
        if self.part == Part::Eyes {
            let ids: Vec<usize> = rows(Part::Eyes).into_iter().filter_map(|r| if let Row::Slider(i) = r { Some(i) } else { None }).collect();
            for i in ids {
                fp::ui_set(i, 0.0);
            }
            ey::ui_set(None);
        } else {
            let ids: Vec<usize> = rows(Part::Face).into_iter().filter_map(|r| if let Row::Slider(i) = r { Some(i) } else { None }).collect();
            for i in ids {
                fp::ui_set(i, 0.0);
            }
        }
    }

    fn scroll_to_focus(&mut self, view: Rect) {
        let target = match focus_list(self.part).get(self.focus).copied() {
            Some(Foc::Slider(i)) => Row::Slider(i),
            Some(Foc::Swatches | Foc::Own | Foc::Hsv(_)) => Row::Colour,
            _ => {
                self.scroll = 0.0;
                return;
            }
        };
        if let Some((_, rect)) = self.layout(view).into_iter().find(|(x, _)| *x == target) {
            if rect.y < view.y + TOP_H {
                self.scroll -= view.y + TOP_H - rect.y;
            } else if rect.bottom() > view.bottom() - 10.0 {
                self.scroll += rect.bottom() - view.bottom() + 10.0;
            }
        }
        self.clamp_scroll(view);
    }

    pub fn draw(&self, g: &mut Gfx, view: Rect, pad: bool) {
        let fl = focus_list(self.part);
        let focus = if pad { fl.get(self.focus).copied() } else { None };
        let (live, reason, values) = {
            let s = fp::lock();
            (s.enabled && s.ready, s.reason.clone(), s.values)
        };
        g.clip(view);
        let note = if !live {
            if reason.is_empty() { "Waiting for the preview character. Face sliders work once it stands.".to_string() } else { reason }
        } else {
            "Changes show on the preview character and are kept for this character. Method: Modmee (KLVS and Z-ROX).".to_string()
        };
        g.text(&note, view.x + PAD, view.y + 24.0, T_BODY - 2.0, Weight::Regular, if live { MIST_DIM } else { WARNING });
        let rb = Self::reset_button(view);
        g.rrect(rb, RADIUS, STEEL_HI);
        g.text_in("Reset all", rb, T_BODY, Weight::Semibold, if live { IVORY } else { MIST_DIM }, Align::Center);
        if focus == Some(Foc::Reset) {
            g.stroke(rb.inset(-3.0), RADIUS + 3.0, 3.0, CHAMPAGNE_HI);
        }
        g.unclip();
        let body = Rect::new(view.x, view.y + TOP_H, view.w, (view.h - TOP_H).max(0.0));
        g.clip(body);
        for (r, rect) in self.layout(view) {
            if rect.bottom() < body.y || rect.y > body.bottom() {
                continue;
            }
            match r {
                Row::Colour => self.draw_colour(g, rect, focus),
                Row::Head(si) => {
                    g.text(fp::SECTIONS[si], rect.x, rect.y + 20.0, T_SECTION, Weight::Semibold, CHAMPAGNE);
                    g.line(rect.x, rect.bottom() - 6.0, rect.right(), rect.bottom() - 6.0, 1.0, STEEL);
                }
                Row::Slider(i) => {
                    self.draw_row(g, live, i, values.0[i], rect);
                    if focus == Some(Foc::Slider(i)) {
                        g.stroke(rect.inset(-3.0), RADIUS, 3.0, CHAMPAGNE_HI);
                    }
                }
            }
        }
        g.unclip();
        let total = self.content_h();
        if total > view.h + 0.5 {
            let track = Rect::new(view.right() - 12.0, view.y + 8.0, 4.0, view.h - 16.0);
            g.rrect(track, 2.0, STEEL.faded(0.5));
            let th = (view.h / total * track.h).max(36.0);
            let ty = track.y + (self.scroll / (total - view.h)).clamp(0.0, 1.0) * (track.h - th);
            g.rrect(Rect::new(track.x, ty, 4.0, th), 2.0, MIST_DIM);
        }
    }

    fn draw_colour(&self, g: &mut Gfx, r: Rect, focus: Option<Foc>) {
        let (rgb, state) = Self::eye_state();
        let on = state.is_ok();
        let l = colour_lay(r);
        g.text("Eye colour", r.x, r.y + 20.0, T_SECTION, Weight::Semibold, CHAMPAGNE);
        g.line(r.x, r.y + HEAD_H - 6.0, r.right(), r.y + HEAD_H - 6.0, 1.0, STEEL);
        let (tile_c, line) = match (rgb, state) {
            (_, Err(why)) => (STEEL_HI, why.to_string()),
            (Some(c), Ok(lead)) => (rgb_color(c), format!("{}'s eyes: {}   (previewed live, saved on Wear)", lead, rgb_to_hex(c))),
            (None, Ok(lead)) => (STEEL_HI, format!("{}'s eyes: default   (click Custom, a swatch, or the wheel to recolor)", lead)),
        };
        g.rrect(l.own_tile, 28.0, tile_c);
        g.stroke(l.own_tile, 28.0, 1.5, Color::rgba(0xFFFFFF, 70));
        g.paragraph(&line, Rect::new(l.own_tile.right() + 16.0, l.own_tile.y + 4.0, (l.own_btn.x - l.own_tile.right() - 32.0).max(80.0), 52.0), T_BODY - 2.0, Weight::Regular, if on { MIST } else { WARNING }, 2);
        let custom_active = on && rgb.is_some();
        g.rrect(l.own_btn, RADIUS, if custom_active { CHAMPAGNE.faded(0.22) } else { STEEL_HI });
        if custom_active {
            g.stroke(l.own_btn, RADIUS, 1.5, CHAMPAGNE);
        }
        let own_lbl = if rgb.is_some() { "Reset to Default" } else { "Custom" };
        g.text_in(own_lbl, l.own_btn, T_BODY - 1.0, Weight::Semibold, if on { IVORY } else { MIST_DIM }, Align::Center);
        if focus == Some(Foc::Own) {
            g.stroke(l.own_btn.inset(-3.0), RADIUS + 3.0, 3.0, CHAMPAGNE_HI);
        }
        for (k, s) in l.swatches.iter().enumerate() {
            let c = ey::PRESETS[k].1;
            let (cx, cy, rad) = (s.x + s.w / 2.0, s.y + s.h / 2.0, s.w / 2.0);
            g.circle(cx, cy, rad, if on { rgb_color(c) } else { rgb_color(c).faded(0.35) });
            if rgb == Some(c) {
                g.ring(cx, cy, rad + 2.0, 3.0, IVORY);
            } else {
                g.ring(cx, cy, rad, 1.0, Color::rgba(0xFFFFFF, 65));
            }
            if focus == Some(Foc::Swatches) && self.swatch == k {
                g.ring(cx, cy, rad + 5.0, 3.0, CHAMPAGNE_HI);
            }
        }
        if focus == Some(Foc::Swatches) {
            if let Some(s) = l.swatches.get(self.swatch) {
                g.text(ey::PRESETS[self.swatch].0, s.x, s.bottom() + 18.0, T_BODY - 3.0, Weight::Regular, MIST_DIM);
            }
        }
        let t = self.hsv_of(rgb);
        let hsv_focus = match focus {
            Some(Foc::Hsv(k)) => Some(k as usize),
            _ => None,
        };
        sw::draw_wheel(g, l.wheel, t[0] * 359.0, t[1], t[2], on, rgb.is_some(), hsv_focus.is_some());
        let rd = l.readout;
        let hex = rgb.map_or("Default".to_string(), rgb_to_hex);
        g.text(&hex, rd.x, rd.y + 20.0, T_SECTION, Weight::Semibold, if rgb.is_some() { IVORY } else { MIST_DIM });
        let vals = [format!("{:.0}", t[0] * 359.0), format!("{:.0}%", t[1] * 100.0), format!("{:.0}%", t[2] * 100.0)];
        for (k, name) in HSV_NAMES.iter().enumerate() {
            let y = rd.y + 60.0 + k as f32 * 34.0;
            let sel = hsv_focus == Some(k);
            let c = if sel { CHAMPAGNE_HI } else if on { MIST } else { MIST_DIM };
            g.text(&format!("{name}  {}", vals[k]), rd.x, y, T_BODY - 2.0, if sel { Weight::Semibold } else { Weight::Regular }, c);
        }
        g.text("L-stick / ring: hue.  R-stick / square: strength & brightness.", rd.x, rd.y + 60.0 + 3.0 * 34.0 + 4.0, T_BODY - 4.0, Weight::Regular, MIST_DIM);
    }

    fn draw_row(&self, g: &mut Gfx, live: bool, i: usize, pos: f32, rect: Rect) {
        let c = fp::FACE_CTLS[i];
        let tr = Self::track_rect(rect);
        let t = ((pos - c.lo) / (c.hi - c.lo)).clamp(0.0, 1.0);
        let mark = (-c.lo / (c.hi - c.lo)).clamp(0.0, 1.0);
        g.text(c.label, rect.x, rect.y + 18.0, T_BODY, Weight::Regular, if live { MIST } else { MIST_DIM });
        g.rrect(tr, 3.0, STEEL.faded(0.7));
        g.rrect(Rect::new(tr.x + tr.w * mark - 1.0, tr.y - 7.0, 2.0, 20.0), 1.0, MIST_DIM);
        let changed = pos != 0.0;
        if changed && live {
            let (a, b) = (tr.x + tr.w * mark.min(t), tr.x + tr.w * mark.max(t));
            g.rrect(Rect::new(a, tr.y, (b - a).max(2.0), tr.h), 3.0, CHAMPAGNE.faded(0.8));
        }
        let knob = if !live { STEEL_HI } else if self.drag == Some(i) { CHAMPAGNE_HI } else if changed { CHAMPAGNE } else { MIST };
        g.circle(tr.x + tr.w * t, tr.y + 3.0, 11.0, knob);
        let vr = Rect::new(rect.right() - VALUE_W + 20.0, rect.y, VALUE_W - 20.0, ROW_H);
        g.text_in(&value_text(i, pos), vr, T_BODY, Weight::Regular, if changed { IVORY } else { MIST_DIM }, Align::Right);
    }

    pub fn update(&mut self, view: Rect, mouse: Option<(f32, f32)>, down: bool, click: bool, wheel: f32) -> bool {
        if !down {
            self.drag = None;
            self.hsv_drag = None;
        }
        let inside = mouse.is_some_and(|(x, y)| view.contains(x, y));
        let mut used = false;
        let Some((mx, my)) = mouse else {
            if wheel != 0.0 && inside {
                self.scroll += wheel * 120.0;
                used = true;
            }
            self.clamp_scroll(view);
            // no pointer: a swatch it hovered is not hovered any more (the pad's own preview stays)
            if self.part == Part::Eyes && !self.pad_preview {
                ey::ui_hover(None);
            }
            return used;
        };
        // the mouse moved or clicked: it takes the preview back from the pad and arms swatch hover
        let moved = self.last_mouse.is_some_and(|(x, y)| (x - mx).abs() + (y - my).abs() > 1.0);
        if click || moved {
            self.pad_preview = false;
            self.hover_armed = true;
        }
        self.last_mouse = Some((mx, my));
        if self.part == Part::Eyes {
            if click && inside && Self::reset_button(view).contains(mx, my) {
                self.reset_all();
                return true;
            }
            if let Some(rect) = self.layout(view).into_iter().find(|(x, _)| *x == Row::Colour).map(|(_, r)| r) {
                let l = colour_lay(rect);
                let in_body = inside && my >= view.y + TOP_H;
                let eye_ok = Self::eye_state().1.is_ok();
                // hovering a swatch previews it once the pointer has moved on this page; not while a wheel drag runs
                let hovered = if in_body && eye_ok && self.hover_armed && self.hsv_drag.is_none() {
                    l.swatches.iter().position(|s| s.inset(-3.0).contains(mx, my))
                } else {
                    None
                };
                if !self.pad_preview {
                    ey::ui_hover(hovered.map(|k| ey::PRESETS[k].1));
                }
                if click && in_body && eye_ok {
                    if l.own_btn.contains(mx, my) {
                        if Self::eye_state().0.is_some() {
                            ey::ui_set(None);
                        } else {
                            ey::ui_set(Some(ey::PRESETS[self.swatch].1));
                        }
                        return true;
                    }
                    if let Some(k) = l.swatches.iter().position(|s| s.inset(-3.0).contains(mx, my)) {
                        self.swatch = k;
                        ey::ui_set(Some(ey::PRESETS[k].1));
                        return true;
                    }
                }
                if click && in_body && eye_ok && self.drag.is_none() {
                    if l.wheel.ring_hue(mx, my, 4.0).is_some() {
                        self.hsv_drag = Some(0);
                    } else if l.wheel.square.contains(mx, my) {
                        self.hsv_drag = Some(1);
                    }
                }
                match (self.hsv_drag, down || click) {
                    (Some(0), true) => {
                        self.set_hue(sw::hue_at(mx - l.wheel.cx, my - l.wheel.cy));
                        return true;
                    }
                    (Some(_), true) => {
                        let (sf, vf) = l.wheel.square_sv(mx, my);
                        self.set_sv(sf, vf);
                        return true;
                    }
                    _ => {
                        if wheel != 0.0 && in_body && eye_ok && (l.wheel.ring_hue(mx, my, 4.0).is_some() || l.wheel.square.contains(mx, my)) {
                            let (rgb, _) = Self::eye_state();
                            let (h, _, _) = rgb_to_hsv(rgb.unwrap_or([0x6b, 0x43, 0x22]), self.hue);
                            self.set_hue(h + if wheel > 0.0 { 3.0 } else { -3.0 });
                            return true;
                        }
                    }
                }
            }
        }
        if wheel != 0.0 && inside {
            self.scroll += wheel * 120.0;
            used = true;
        }
        self.clamp_scroll(view);
        if !enabled() {
            return used || inside && click;
        }
        if click && inside {
            used = true;
            if Self::reset_button(view).contains(mx, my) {
                self.reset_all();
                return true;
            }
            if my >= view.y + TOP_H {
                for (r, rect) in self.layout(view) {
                    let Row::Slider(i) = r else { continue };
                    if !rect.contains(mx, my) {
                        continue;
                    }
                    let tr = Self::track_rect(rect);
                    if mx >= tr.x - 14.0 && mx <= tr.right() + 14.0 {
                        self.drag = Some(i);
                    } else if mx > tr.right() + 14.0 {
                        fp::ui_set(i, 0.0);
                    }
                    break;
                }
            }
        }
        if let (Some(i), true) = (self.drag, down || click) {
            used = true;
            if let Some((_, rect)) = self.layout(view).into_iter().find(|(x, _)| *x == Row::Slider(i)) {
                let tr = Self::track_rect(rect);
                let t = ((mx - tr.x) / tr.w).clamp(0.0, 1.0);
                let c = fp::FACE_CTLS[i];
                let pos = c.lo + t * (c.hi - c.lo);
                fp::ui_set(i, if pos.abs() <= SNAP * (c.hi - c.lo) { 0.0 } else { pos });
            }
        }
        used
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_cover_every_control_once_under_its_section() {
        // Face and Eyes together show every control once; Eyes holds exactly the Eyes section
        let r: Vec<Row> = rows(Part::Face).into_iter().chain(rows(Part::Eyes)).collect();
        let sliders: Vec<usize> = r.iter().filter_map(|x| if let Row::Slider(i) = x { Some(*i) } else { None }).collect();
        let mut sorted = sliders.clone();
        sorted.sort();
        assert_eq!(sorted, (0..fp::N).collect::<Vec<_>>());
        assert_eq!(r.iter().filter(|x| matches!(x, Row::Head(_))).count(), fp::SECTIONS.len());
        let eyes: Vec<usize> = rows(Part::Eyes).into_iter().filter_map(|x| if let Row::Slider(i) = x { Some(i) } else { None }).collect();
        assert!(!eyes.is_empty() && eyes.iter().all(|&i| fp::FACE_CTLS[i].sect == "Eyes"));
        assert_eq!(rows(Part::Eyes)[0], Row::Colour);
        assert_eq!(focus_list(Part::Face).len() + focus_list(Part::Eyes).len(), 2 + 5 + fp::N);
    }

    #[test]
    fn a_hover_ends_when_the_pointer_goes_or_the_page_is_left() {
        let _g = crate::GLOBAL_BODY_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut g = ey::lock();
            g.enabled = true;
            g.character = Some("Lucia");
            g.hover = None;
        }
        let view = Rect::new(0.0, 0.0, 1000.0, 1000.0);
        let mut p = FacePanel::eyes();
        let rect = p.layout(view).into_iter().find(|(x, _)| *x == Row::Colour).map(|(_, r)| r).unwrap();
        let s = colour_lay(rect).swatches[2];
        let (cx, cy) = (s.x + s.w / 2.0, s.y + s.h / 2.0);
        // stationary pointer on tab entry does not auto-preview a swatch until the pointer moves
        p.update(view, Some((cx, cy)), false, false, 0.0);
        assert_eq!(ey::lock().hover, None);
        p.update(view, Some((cx + 2.0, cy)), false, false, 0.0);
        assert_eq!(ey::lock().hover, Some(ey::PRESETS[2].1));
        // the pointer is gone (pad took over): the hovered swatch stops previewing
        p.update(view, None, false, false, 0.0);
        assert_eq!(ey::lock().hover, None, "a hover must not outlive the pointer");
        // the pad's preview is left alone by an absent pointer, and ends when the page is left
        p.update(view, Some((cx, cy)), false, false, 0.0);
        p.pad_preview = true;
        ey::ui_hover(Some(ey::PRESETS[4].1));
        p.update(view, None, false, false, 0.0);
        assert_eq!(ey::lock().hover, Some(ey::PRESETS[4].1));
        p.release_preview();
        assert_eq!(ey::lock().hover, None);
        assert!(!p.pad_preview, "a stale pad preview would mute the mouse hover on return");
        let mut g = ey::lock();
        g.enabled = false;
        g.character = None;
    }

    #[test]
    fn steps_land_on_zero_and_values_read() {
        assert_eq!(step_pos(0.001, -0.15, 0.10, -1.0), 0.0);
        assert!((step_pos(0.0, -0.15, 0.10, 1.0) - 0.005).abs() < 1e-6);
        assert_eq!(step_pos(0.10, -0.15, 0.10, 1.0), 0.10);
        assert_eq!(value_text(0, 0.05), "+5%");
        assert_eq!(value_text(fp::find("occ").unwrap(), -0.004), "-4.0 mm");
    }
}
