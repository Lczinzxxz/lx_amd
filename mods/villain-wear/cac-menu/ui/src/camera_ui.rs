//! The camera widget under the character (UI-SPEC sections 8, 11, 13): view presets, zoom, reset, and the hint line
//! for orbit by mouse, keyboard or stick. Pure layout, hit testing and drawing: the widget owns no camera. The
//! presenter (`cac_core::presenter`) owns the camera; this reads its `Readout` and returns `CameraAction`s.
//!
//! Locked until the camera is proven in the game: the same layout is drawn dimmed with the plain reason, nothing
//! is clickable, and no action is ever returned.

use cac_core::camera::{CameraKeys, ViewPreset};
use cac_core::presenter::Readout;

use crate::canvas::Rect;
use crate::gfx::{Align, Gfx};
use crate::icons::{icon, Icon};
use crate::text::Weight;
use crate::theme::*;

/// The reason shown while the camera is not proven in the game.
pub const LOCKED_REASON: &str = "Camera controls are off: not tested in the game yet";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orbit {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraAction {
    View(ViewPreset),
    ZoomIn,
    ZoomOut,
    Orbit(Orbit),
    Reset,
}

impl CameraAction {
    /// What a HELD button means as keyboard-equivalent input; `None` for one-shot actions (views, reset).
    pub fn held(self) -> Option<CameraKeys> {
        let k = CameraKeys::default();
        Some(match self {
            CameraAction::ZoomIn => CameraKeys { zoom_in: true, ..k },
            CameraAction::ZoomOut => CameraKeys { zoom_out: true, ..k },
            CameraAction::Orbit(Orbit::Left) => CameraKeys { orbit_left: true, ..k },
            CameraAction::Orbit(Orbit::Right) => CameraKeys { orbit_right: true, ..k },
            CameraAction::Orbit(Orbit::Up) => CameraKeys { orbit_up: true, ..k },
            CameraAction::Orbit(Orbit::Down) => CameraKeys { orbit_down: true, ..k },
            CameraAction::View(_) | CameraAction::Reset => return None,
        })
    }
}

/// Whether the camera can be used right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraAvail {
    Ready,
    Locked(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraWidget {
    pub avail: CameraAvail,
    /// The named view the camera is on (from `Readout::view`), if any.
    pub active: Option<ViewPreset>,
    /// True while the camera is moving to a preset.
    pub moving: bool,
}

impl CameraWidget {
    pub fn locked(reason: &'static str) -> CameraWidget {
        CameraWidget { avail: CameraAvail::Locked(reason), active: None, moving: false }
    }

    pub fn from_readout(r: &Readout) -> CameraWidget {
        CameraWidget { avail: CameraAvail::Ready, active: r.view, moving: r.transitioning }
    }

    pub fn is_ready(&self) -> bool {
        self.avail == CameraAvail::Ready
    }
}

/// The views in the two rows, in order: where the camera stands, then what it frames.
pub const ANGLE_ROW: [ViewPreset; 5] = [ViewPreset::Front, ViewPreset::ThreeQuarter, ViewPreset::SideLeft, ViewPreset::SideRight, ViewPreset::Rear];
pub const FRAMING_ROW: [ViewPreset; 4] = [ViewPreset::FullBody, ViewPreset::UpperBody, ViewPreset::FaceCloseUp, ViewPreset::FeetInspection];

#[derive(Clone, Debug, Default)]
pub struct CameraLayout {
    pub area: Rect,
    pub buttons: Vec<(CameraAction, Rect)>,
    pub hint: Rect,
}

pub const BTN_H: f32 = 52.0;
pub const BTN_GAP: f32 = 10.0;

/// A button narrower than this shows its short label (`label_for`).
pub const SHORT_LABEL_W: f32 = 104.0;
/// The narrowest button a short label fits in; below it the rows hold four buttons each.
const NARROW_BTN_W: f32 = 56.0;

/// Lays the widget out inside `area`, bottom-centred: two rows of buttons (angles; framing and tools) and a hint line;
/// three rows (the tools on their own) when seven buttons would be narrower than `SHORT_LABEL_W`; three rows of four
/// when even five would be narrower than `NARROW_BTN_W`. Everything stays inside `area`: a narrow area shrinks the
/// buttons, never past its edges.
pub fn layout(area: Rect) -> CameraLayout {
    let mut out = CameraLayout { area, ..CameraLayout::default() };
    let tools = vec![CameraAction::ZoomOut, CameraAction::ZoomIn, CameraAction::Reset];
    let row1: Vec<CameraAction> = ANGLE_ROW.iter().map(|v| CameraAction::View(*v)).collect();
    let framing: Vec<CameraAction> = FRAMING_ROW.iter().map(|v| CameraAction::View(*v)).collect();
    let width_for = |n: usize| (area.w - 2.0 * BTN_GAP) / n as f32 - BTN_GAP;
    let rows: Vec<Vec<CameraAction>> = if width_for(framing.len() + tools.len()) >= SHORT_LABEL_W {
        vec![row1, framing.into_iter().chain(tools).collect()]
    } else if width_for(row1.len()) >= NARROW_BTN_W {
        vec![row1, framing, tools]
    } else {
        // the narrowest stages: the same buttons in the same order, four to a row (three rows, as tall as above)
        let all: Vec<CameraAction> = row1.into_iter().chain(framing).chain(tools).collect();
        all.chunks(4).map(<[CameraAction]>::to_vec).collect()
    };
    let widest = rows.iter().map(Vec::len).max().unwrap_or(1);
    let bw = width_for(widest).clamp(24.0, 132.0).min(((area.w - (widest as f32 - 1.0) * BTN_GAP) / widest as f32).max(1.0));
    let hint_h = 28.0;
    let n = rows.len() as f32;
    let total_h = n * BTN_H + (n - 1.0) * BTN_GAP + 8.0 + hint_h;
    let y0 = (area.bottom() - total_h - 12.0).max(area.y);
    for (ri, row) in rows.iter().enumerate() {
        let w = row.len() as f32 * bw + (row.len() as f32 - 1.0) * BTN_GAP;
        let mut x = area.x + (area.w - w) / 2.0;
        let y = y0 + ri as f32 * (BTN_H + BTN_GAP);
        for a in row {
            out.buttons.push((*a, Rect::new(x, y, bw, BTN_H)));
            x += bw + BTN_GAP;
        }
    }
    out.hint = Rect::new(area.x, y0 + n * BTN_H + (n - 1.0) * BTN_GAP + 8.0, area.w, hint_h);
    out
}

impl CameraLayout {
    /// The action under a point. Always `None` while the widget is locked.
    pub fn hit(&self, w: &CameraWidget, x: f32, y: f32) -> Option<CameraAction> {
        if !w.is_ready() {
            return None;
        }
        self.buttons.iter().find(|(_, r)| r.contains(x, y)).map(|(a, _)| *a)
    }
}

impl CameraLayout {
    /// The button reached from `from` by one keyboard / pad step: left and right walk the row (wrapping), up and
    /// down jump to the nearest button of the other row. `None` when `from` is not in the layout.
    pub fn step(&self, from: CameraAction, dx: i32, dy: i32) -> Option<CameraAction> {
        let (_, fr) = *self.buttons.iter().find(|(a, _)| *a == from)?;
        let row: Vec<&(CameraAction, Rect)> = self.buttons.iter().filter(|(_, r)| (r.y - fr.y).abs() < 0.5).collect();
        if dx != 0 {
            let i = row.iter().position(|(a, _)| *a == from)? as i32;
            return Some(row[(i + dx).rem_euclid(row.len() as i32) as usize].0);
        }
        let cx = fr.x + fr.w / 2.0;
        let other: Vec<&(CameraAction, Rect)> = self.buttons.iter().filter(|(_, r)| (r.y - fr.y).abs() >= 0.5 && (r.y > fr.y) == (dy > 0)).collect();
        let pool = if other.is_empty() { self.buttons.iter().filter(|(_, r)| (r.y - fr.y).abs() >= 0.5).collect::<Vec<_>>() } else { other };
        pool.into_iter().min_by(|a, b| ((a.1.x + a.1.w / 2.0 - cx).abs()).total_cmp(&(b.1.x + b.1.w / 2.0 - cx).abs())).map(|(a, _)| *a)
    }
}

/// The label for a button of width `w`: the full one, or a short one that fits a narrow button.
fn label_for(a: CameraAction, w: f32) -> &'static str {
    if w >= SHORT_LABEL_W {
        return label(a);
    }
    match a {
        CameraAction::View(ViewPreset::SideLeft) => "Left",
        CameraAction::View(ViewPreset::SideRight) => "Right",
        CameraAction::View(ViewPreset::FullBody) => "Full",
        CameraAction::View(ViewPreset::UpperBody) => "Upper",
        CameraAction::ZoomIn => "+",
        CameraAction::ZoomOut => "-",
        _ => label(a),
    }
}

fn label(a: CameraAction) -> &'static str {
    match a {
        CameraAction::View(v) => match v {
            ViewPreset::Front => "Front",
            ViewPreset::ThreeQuarter => "3/4",
            ViewPreset::SideLeft => "Left side",
            ViewPreset::SideRight => "Right side",
            ViewPreset::Rear => "Rear",
            ViewPreset::FullBody => "Full body",
            ViewPreset::UpperBody => "Upper body",
            ViewPreset::FaceCloseUp => "Face",
            ViewPreset::FeetInspection => "Feet",
            other => other.label(),
        },
        CameraAction::ZoomIn => "Zoom +",
        CameraAction::ZoomOut => "Zoom -",
        CameraAction::Orbit(_) => "Orbit",
        CameraAction::Reset => "Reset view",
    }
}

/// What the camera is doing, from the presenter readout (never assumed). The presenter only knows what was
/// REQUESTED; the text says "Camera requested" until the host confirms the game applied it (`applied`), then
/// "Camera applied (read back)". It shows the view or "Free camera", the distance, the angles, and whether the
/// size of the model is known or the framing is estimated.
pub fn readout_text_applied(r: &Readout, applied: bool) -> String {
    let view = r.view.map_or("Free camera", |v| v.label());
    let head = if applied { "Camera applied (read back)" } else { "Camera requested (not confirmed)" };
    let mut s = format!("{head}: {}   {:.1} m   yaw {:.0} deg   elev {:.0} deg", view, r.distance, r.yaw_deg, r.elev_deg);
    if !r.bounds_known {
        s.push_str("   framing estimated");
    }
    if r.transitioning {
        s.push_str("   moving");
    }
    s
}

/// The readout while the host has not confirmed anything: always "requested".
pub fn readout_text(r: &Readout) -> String {
    readout_text_applied(r, false)
}

/// Which input the hint is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HintFor {
    Mouse,
    /// Keyboard or controller, with the camera buttons not focused.
    Pad,
    /// Keyboard or controller with the camera buttons focused.
    PadFocused,
}

/// The hint under the buttons. Every item names something that is wired (`ui/src/keymap.rs`): the right stick
/// orbits whenever the camera is live; V (keyboard) or L3 (controller) moves the focus to the camera buttons; with
/// the focus there the numpad 4 6 8 2 orbit, numpad + and - zoom, LT / RT zoom, Left / Right / Up / Down choose a
/// button, Accept applies it, Reset recentres and Back returns. `orbit_keys` is an extra host-supplied list of
/// its own orbit and zoom keys (for example "A D W S orbit, Q E zoom"), `None` when unknown.
pub fn hint_for(h: HintFor, orbit_keys: Option<&str>) -> String {
    match h {
        HintFor::Mouse => "Drag to orbit   Wheel zooms   Middle click or Reset recentres   Orbit is free: no angle is fixed".to_string(),
        HintFor::Pad => {
            let k = orbit_keys.filter(|k| !k.is_empty()).map_or("Right stick orbits".to_string(), |k| format!("{k}   Right stick orbits"));
            format!("{k}   V or L3 focuses the camera buttons")
        }
        HintFor::PadFocused => "Arrows pick   Accept applies   Numpad 4 6 8 2 orbit   Numpad + - or LT / RT zoom   Reset   Back".to_string(),
    }
}

/// The hint under the buttons for the input device in use (no host key list).
pub fn hint(pad: bool) -> String {
    hint_for(if pad { HintFor::Pad } else { HintFor::Mouse }, None)
}

pub fn draw(g: &mut Gfx, l: &CameraLayout, w: &CameraWidget, hover: Option<CameraAction>, pad: bool, over_game: bool) {
    draw_with(g, l, w, hover, None, &hint(pad), over_game);
}

/// Like `draw`, with the keyboard / controller focus ring on `focus` and the hint text chosen by the caller.
pub fn draw_with(g: &mut Gfx, l: &CameraLayout, w: &CameraWidget, hover: Option<CameraAction>, focus: Option<CameraAction>, hint_text: &str, over_game: bool) {
    let ready = w.is_ready();
    if over_game {
        let b = l.buttons.iter().fold(l.hint, |acc, (_, r)| {
            let x0 = acc.x.min(r.x);
            let y0 = acc.y.min(r.y);
            Rect::new(x0, y0, acc.right().max(r.right()) - x0, acc.bottom().max(r.bottom()) - y0)
        });
        g.rrect(b.inset(-10.0), RADIUS + 4.0, GRAPHITE.with_alpha(110));
    }
    for (a, r) in &l.buttons {
        let active = matches!(a, CameraAction::View(v) if Some(*v) == w.active);
        let hov = ready && hover == Some(*a);
        let (fill, fg) = if !ready {
            (SLATE.with_alpha(200), MIST_DIM)
        } else if active {
            (CHAMPAGNE.faded(0.22), CHAMPAGNE_HI)
        } else if hov {
            (STEEL_HI, IVORY)
        } else {
            (SLATE.with_alpha(225), MIST)
        };
        g.rrect(*r, RADIUS, fill);
        if ready && active {
            g.stroke(*r, RADIUS, 2.0, CHAMPAGNE);
        } else if hov {
            g.stroke(*r, RADIUS, 2.0, CHAMPAGNE.faded(0.5));
        }
        if ready && focus == Some(*a) {
            g.stroke(*r, RADIUS, 3.0, IVORY);
        }
        let ic = match a {
            CameraAction::Reset => Some(Icon::Reset),
            _ => None,
        };
        match ic {
            // a button too narrow for icon and label (a narrow centre column shrinks the buttons) shows the icon alone
            Some(i) if r.w < 46.0 + g.text_w(label(*a), T_CAPTION + 1.0, Weight::Semibold) + 8.0 => icon(g, i, r.x + r.w / 2.0, r.y + r.h / 2.0, 20.0, fg),
            Some(i) => {
                icon(g, i, r.x + 26.0, r.y + r.h / 2.0, 20.0, fg);
                g.text_in(label(*a), Rect::new(r.x + 42.0, r.y, r.w - 46.0, r.h), T_CAPTION + 1.0, Weight::Semibold, fg, Align::Left);
            }
            None => g.text_in(label_for(*a, r.w), *r, T_CAPTION + 1.0, Weight::Semibold, fg, Align::Center),
        }
    }
    match w.avail {
        CameraAvail::Locked(reason) => {
            // icon and reason centred under the buttons, the reason shortened to the stage's width when it is narrow
            let lw = (g.text_w(reason, T_CAPTION, Weight::Regular) + 24.0).min(l.hint.w - 8.0);
            let x0 = l.hint.x + (l.hint.w - lw) / 2.0;
            icon(g, Icon::Lock, x0 + 8.0, l.hint.y + l.hint.h / 2.0, 16.0, WARNING);
            g.text_in(reason, Rect::new(x0 + 24.0, l.hint.y, lw - 24.0, l.hint.h), T_CAPTION, Weight::Regular, MIST_DIM, Align::Left);
        }
        CameraAvail::Ready => g.text_in(hint_text, l.hint, T_CAPTION, Weight::Regular, MIST_DIM, Align::Center),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_fit_their_buttons_down_to_the_narrowest_stage() {
        // 288 design units: the stage at 1024x768 with ui_scale 1.5 (the narrowest supported); no label is cut
        let tx = crate::text::Text::embedded().expect("embedded font");
        for w in [288.0, 320.0, 400.0, 520.0, 700.0, 900.0, 1400.0] {
            let l = layout(Rect::new(0.0, 0.0, w, 400.0));
            for (a, r) in &l.buttons {
                if *a == CameraAction::Reset {
                    continue; // the icon alone when the label does not fit (drawn by `draw_with`)
                }
                let s = label_for(*a, r.w);
                let tw = tx.measure(s, Weight::Semibold, T_CAPTION + 1.0);
                assert!(tw + 4.0 <= r.w, "w={w}: {s:?} is {tw} wide in a {}-wide button", r.w); // 2 units each side
            }
        }
    }

    #[test]
    fn layout_stays_inside_the_area_without_overlap_at_any_width() {
        for w in [180.0, 288.0, 400.0, 520.0, 700.0, 900.0, 1400.0] {
            let area = Rect::new(100.0, 40.0, w, 900.0);
            let l = layout(area);
            assert_eq!(l.buttons.len(), ANGLE_ROW.len() + FRAMING_ROW.len() + 3);
            for (i, (_, r)) in l.buttons.iter().enumerate() {
                assert!(r.x >= area.x - 0.01 && r.right() <= area.right() + 0.01, "w={w}");
                assert!(r.bottom() <= area.bottom() && r.y >= area.y);
                for (_, o) in &l.buttons[i + 1..] {
                    let x = r.intersect(o);
                    assert!(x.w * x.h == 0.0, "buttons overlap at w={w}");
                }
            }
        }
    }
}
