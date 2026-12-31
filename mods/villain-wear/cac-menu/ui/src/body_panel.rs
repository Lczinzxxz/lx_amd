//! The Body screen's sliders (owner 2026-12-10: body sliders now). A widget over `cac_body_pure::shared`: the DLL
//! publishes what the game holds (the character's own values, whether a ped stands), this draws the sliders and writes
//! the player's choices back. It depends on no game code. Method credit "KLVS and Z-ROX", control names SixNG
//! (findings/CJ-body-shape.NOTICE-additions.md).
//!
//! Slider position is the change from the character's own value (centre mark = own). Size is whole-body scale:
//! allowed down to 0.80, never above 1.25 (fixed in `cac_body_pure`).
//! Pointer: press on a track and drag, press on the value to put that slider back, wheel scrolls.
//! Pad / keyboard (`key`): Up / Down pick a row (the Reset all button first), Left / Right change a slider by a step (the
//! host repeats a held direction), A puts the slider back or presses Reset all.

use cac_body_pure as bp;
use cac_body_pure::jiggle as jg;
use cac_body_pure::presets as ps;
use cac_body_pure::shared;
use cac_body_pure::skin as sk;
use cac_body_pure::walk as wk;

use crate::app::Key;
use crate::canvas::Rect;
use crate::gfx::{Align, Gfx};
use crate::text::Weight;
use crate::theme::*;

const SWATCH_H: f32 = 140.0;
const PRESET_COLS: usize = 4;
const PRESET_LINE: f32 = 50.0;
const ROW_H: f32 = 64.0;
/// A section heading (Overall, Upper body, Lower body, Bounce): space above, the rule below.
const SECT_H: f32 = 70.0;
/// A group heading inside a section (Chest, Legs ...).
const GROUP_H: f32 = 44.0;
const LABEL_W: f32 = 270.0;
const VALUE_W: f32 = 130.0;
const TOP_H: f32 = 76.0;
/// Fraction of the track either side of the own-value mark in which a drag snaps to "own".
const SNAP: f32 = 0.025;
/// A Left / Right step, as a fraction of the track (smaller than `SNAP`'s span would hide: keys land on own exactly).
const STEP: f32 = 0.02;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Size,
    /// A section heading: the four blocks of the Body page.
    Section(Sect),
    /// A group heading inside a section.
    Head(bp::Group),
    Slider(usize),
    /// The fat (Weight) or the muscle of every body part at once.
    Mass(bp::Mass),
    /// The Bounce section (`jiggle = on`; Modmee jiggle.inc, KLVS and Z-ROX): its four sliders.
    Bounce(usize),
    /// The Skin page (`skin_tone = on`; Modmee skin.inc, KLVS and Z-ROX): the named swatches, then the sliders.
    Swatches,
    Skin(usize),
    /// The gait slider of the preview character (`walk_style = on`; Modmee animation_preview.inc, locked move blend).
    Gait,
    /// The body presets (`body_presets = on`; Modmee body_presets.inc, KLVS and Z-ROX): the chips, then one line of
    /// buttons (`PRESET_BTNS`).
    Presets,
    PresetBtns,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PresetBtn {
    Save,
    Rename,
    Delete,
}

const PRESET_BTNS: [PresetBtn; 3] = [PresetBtn::Save, PresetBtn::Rename, PresetBtn::Delete];

/// The blocks of the Body page, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sect {
    Presets,
    Overall,
    Upper,
    Lower,
    Bounce,
}

impl Sect {
    fn label(self) -> &'static str {
        match self {
            Sect::Overall => "Overall",
            Sect::Upper => "Upper Body",
            Sect::Lower => "Lower Body",
            Sect::Bounce => "Bounce",
            Sect::Presets => "Presets",
        }
    }
}

/// The slider groups under Upper body and Lower body, in the order shown (together: every group of `bp::Group::ORDER`).
const UPPER: [bp::Group; 5] = [bp::Group::Chest, bp::Group::ArmsShoulders, bp::Group::Back, bp::Group::NeckHead, bp::Group::BellyWaist];
const LOWER: [bp::Group; 2] = [bp::Group::HipsButt, bp::Group::Legs];

fn group_label(g: bp::Group) -> &'static str {
    match g {
        bp::Group::BellyWaist => "Belly & Waist",
        bp::Group::HipsButt => "Hips & Butt",
        bp::Group::ArmsShoulders => "Arms & Shoulders",
        other => other.label(),
    }
}

/// Short Title Case slider label (the game's control names are lower case, one has a colon).
fn nice(label: &str) -> String {
    if label == "Breast shape: round" {
        return "Breast Roundness".to_string();
    }
    label
        .split(' ')
        .map(|w| {
            let mut c = w.chars();
            c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Bounce rows are under the Bounce heading: the word "bounce" is not repeated.
fn bounce_label(i: usize) -> &'static str {
    match jg::JG_CTLS[i].key {
        "breast" => "Breasts",
        "butt" => "Butt",
        "soft" => "Softness",
        "settle" => "Settling",
        _ => jg::JG_CTLS[i].label,
    }
}

/// Which page a panel shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Part {
    #[default]
    Body,
    Skin,
}

fn rows(part: Part) -> Vec<Row> {
    if part == Part::Skin {
        let mut v = Vec::new();
        if sk::lock().enabled {
            v.push(Row::Swatches);
            v.extend((0..sk::SK_CTLS.len()).map(Row::Skin));
        }
        return v;
    }
    let mut v = Vec::new();
    {
        let p = ps::lock();
        if p.enabled {
            v.push(Row::Section(Sect::Presets));
            if !p.list.is_empty() {
                v.push(Row::Presets);
            }
            v.push(Row::PresetBtns);
        }
    }
    v.extend([Row::Section(Sect::Overall), Row::Size]);
    v.extend(bp::Mass::ALL.map(Row::Mass));
    let base = shared::lock().base.clone();
    for (sect, groups) in [(Sect::Upper, &UPPER[..]), (Sect::Lower, &LOWER[..])] {
        v.push(Row::Section(sect));
        for &g in groups {
            v.push(Row::Head(g));
            for (i, s) in bp::SLIDERS.iter().enumerate() {
                if s.group == g && bp::on_body(s.kind, &base).is_some() {
                    v.push(Row::Slider(i));
                }
            }
        }
    }
    if jg::lock().enabled {
        v.push(Row::Section(Sect::Bounce));
        v.extend((0..jg::JG_CTLS.len()).map(Row::Bounce));
    }
    if wk::lock().enabled {
        v.push(Row::Gait);
    }
    v
}

fn is_head(r: Row) -> bool {
    matches!(r, Row::Section(_) | Row::Head(_))
}

fn row_h(r: Row) -> f32 {
    match r {
        Row::Section(_) => SECT_H,
        Row::Head(_) => GROUP_H,
        Row::Swatches => SWATCH_H,
        Row::Presets => 12.0 + PRESET_LINE * ps::lock().list.len().div_ceil(PRESET_COLS) as f32,
        _ => ROW_H,
    }
}

/// What the screen needs of the shared state, copied once per frame.
struct View {
    ready: bool,
    reason: String,
    own: Option<f32>,
    ov: bp::Overrides,
    base: Vec<(u32, f32)>,
    let_go: Vec<u32>,
    size_held: Option<&'static str>,
}

fn view() -> View {
    let g = shared::lock();
    View { ready: g.enabled && g.ready, reason: g.reason.clone(), own: g.own_size, ov: g.ov.clone(), base: g.base.clone(), let_go: g.let_go.clone(), size_held: g.size_held }
}

impl View {
    fn base(&self, id: u32) -> f32 {
        self.base.iter().find(|(i, _)| *i == id).map_or(0.0, |(_, v)| *v)
    }
    /// (position, lo, hi) of a row.
    fn track(&self, r: Row) -> (f32, f32, f32) {
        match r {
            Row::Size => {
                let own = self.own.unwrap_or(1.0);
                (self.ov.size.unwrap_or(own), bp::size_floor(self.own), bp::size_ceiling())
            }
            Row::Slider(i) => {
                let b = |id: u32| self.base(id);
                let k = bp::on_body(bp::SLIDERS[i].kind, &self.base).unwrap_or(bp::SLIDERS[i].kind);
                let (lo, hi) = bp::range(k, &b);
                (bp::position(k, &b, &self.ov), lo, hi)
            }
            Row::Mass(m) => bp::mass_view(m, &self.base, &self.ov),
            Row::Bounce(i) => (jg::lock().values.0[i], jg::JG_CTLS[i].lo, jg::JG_CTLS[i].hi),
            Row::Skin(i) => (sk::lock().values.0[i], sk::SK_CTLS[i].lo, sk::SK_CTLS[i].hi),
            Row::Gait => (f32::from(wk::lock().gait), 0.0, f32::from(wk::GAIT_MAX)),
            Row::Section(_) | Row::Head(_) | Row::Swatches | Row::Presets | Row::PresetBtns => (0.0, 0.0, 1.0),
        }
    }
    /// The row's "own" value: size its own, bounce its default, sliders 0.
    fn own_at(&self, r: Row) -> f32 {
        match r {
            Row::Size => self.own.unwrap_or(1.0),
            Row::Bounce(i) => jg::JG_CTLS[i].def,
            Row::Skin(i) => sk::SK_CTLS[i].def,
            _ => 0.0,
        }
    }
    /// Where "own" sits on the track, 0..1.
    fn own_mark(&self, r: Row) -> f32 {
        let (_, lo, hi) = self.track(r);
        let at = self.own_at(r);
        if hi > lo {
            ((at - lo) / (hi - lo)).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
    fn let_go(&self, r: Row) -> bool {
        matches!(r, Row::Slider(i) if bp::SLIDERS[i].kind.ids().iter().any(|id| self.let_go.contains(id)))
    }
}

/// Sliders are live: the feature is on, its game routines matched, and a ped stands.
pub fn available() -> bool {
    shared::available()
}

/// The feature is on and its game routines matched (the DLL may not have a ped yet): the screen shows the sliders
/// (dimmed with the reason) instead of the locked rows.
pub fn enabled() -> bool {
    shared::lock().enabled || jg::lock().enabled
}

/// The Skin tab's controls are on (`skin_tone = on`).
pub fn skin_enabled() -> bool {
    sk::lock().enabled
}

fn walk_live() -> bool {
    let g = wk::lock();
    g.enabled && g.ready
}

/// The preset buttons of their line, `PRESET_BTNS` in order.
fn preset_btn_rects(row: Rect) -> [Rect; 3] {
    let gap = 14.0;
    let w = ((row.w - 2.0 * gap) / 3.0).min(300.0);
    [0.0, 1.0, 2.0].map(|i| Rect::new(row.x + i * (w + gap), row.y + 8.0, w, ROW_H - 16.0))
}

/// The preset chips of the presets row, `PRESET_COLS` to a line.
fn preset_rects(row: Rect, n: usize) -> Vec<Rect> {
    let gap = 14.0;
    let w = (row.w - gap * (PRESET_COLS as f32 - 1.0)) / PRESET_COLS as f32;
    (0..n).map(|i| Rect::new(row.x + (i % PRESET_COLS) as f32 * (w + gap), row.y + 6.0 + (i / PRESET_COLS) as f32 * PRESET_LINE, w, 38.0)).collect()
}

fn row_live(r: Row) -> bool {
    match r {
        Row::Bounce(_) => jg::lock().enabled,
        Row::Skin(_) | Row::Swatches => sk::lock().enabled,
        Row::Size | Row::Mass(_) | Row::Slider(_) => shared::available(),
        Row::Gait => walk_live(),
        Row::Presets | Row::PresetBtns => ps::lock().enabled && shared::available(),
        Row::Section(_) | Row::Head(_) => false,
    }
}

#[derive(Default)]
pub struct BodyPanel {
    part: Part,
    scroll: f32,
    drag: Option<Row>,
    /// Pad / keyboard focus: index into `focus_list()`.
    focus: usize,
    /// The preset button the pad is on (`PRESET_BTNS`).
    btn: usize,
    /// The name being typed for the selected preset (Rename, or one just saved); None when not naming.
    naming: Option<String>,
    /// Delete was pressed once for this preset: the next press removes it.
    confirm_delete: Option<usize>,
}

/// The rows the pad can stop on: `None` = the Reset all button, then Size and the sliders.
fn focus_list(part: Part) -> Vec<Option<Row>> {
    let mut v = vec![None];
    v.extend(rows(part).into_iter().filter(|r| !is_head(*r)).map(Some));
    v
}

/// The position after a Left / Right step of `dir` (+1 / -1) from `pos` on a track `lo..hi` whose own value is `own`.
/// Crossing (or reaching) own lands on own exactly, so the character's own value is always one step away; the result
/// stays inside the track.
fn step_pos(pos: f32, lo: f32, hi: f32, own: f32, dir: f32) -> f32 {
    let new = (pos + dir * STEP * (hi - lo)).clamp(lo, hi);
    if (pos - own) * (new - own) <= 0.0 && (pos - own).abs() > 1e-6 {
        own
    } else {
        new
    }
}

impl BodyPanel {
    pub fn new() -> BodyPanel {
        BodyPanel::default()
    }

    /// The Skin tab's panel (swatches and the skin sliders).
    pub fn skin() -> BodyPanel {
        BodyPanel { part: Part::Skin, ..BodyPanel::default() }
    }

    /// A preset's name is being typed: the keys are its letters.
    pub fn typing(&self) -> bool {
        self.naming.is_some()
    }

    /// Drops a name being typed (the preset keeps the one it has).
    pub fn stop_typing(&mut self) {
        self.naming = None;
    }

    /// This frame's input while a name is typed: Enter or a click elsewhere keeps it, Esc drops it.
    pub fn type_name(&mut self, typed: &str, keys: &[Key], click: bool) {
        let Some(buf) = self.naming.as_mut() else { return };
        for c in typed.chars().filter(|c| !c.is_control()) {
            if buf.chars().count() < ps::MAX_NAME {
                buf.push(c);
            }
        }
        let mut keep = click.then_some(true);
        for k in keys {
            match k {
                Key::Backspace => {
                    buf.pop();
                }
                Key::Accept => keep = Some(true),
                Key::Back => keep = Some(false),
                _ => {}
            }
        }
        if let (Some(keep), Some(name)) = (keep, keep.and_then(|_| self.naming.take())) {
            if keep {
                ps::ui_rename(&name);
            }
        }
    }

    fn apply_preset(&mut self, i: usize) {
        self.confirm_delete = None;
        ps::ui_apply(i);
    }

    fn press_preset(&mut self, b: PresetBtn) {
        let sure = self.confirm_delete.take();
        let sel = {
            let g = ps::lock();
            g.sel.and_then(|i| g.list.get(i).map(|p| (i, p.name.clone())))
        };
        match (b, sel) {
            // the new one has a name already ("Preset 1"): typing gives it another
            (PresetBtn::Save, _) => {
                if ps::ui_save() {
                    self.naming = Some(String::new());
                }
            }
            (PresetBtn::Rename, Some((_, name))) => self.naming = Some(name),
            (PresetBtn::Delete, Some((i, _))) if sure == Some(i) => {
                ps::ui_delete();
            }
            (PresetBtn::Delete, Some((i, _))) => self.confirm_delete = Some(i),
            _ => {}
        }
        // the chips come or go with the first and the last preset: the focus stays on the buttons
        if let Some(i) = focus_list(self.part).iter().position(|r| *r == Some(Row::PresetBtns)) {
            self.focus = i;
        }
    }

    pub fn clear_drag(&mut self) {
        self.drag = None;
    }

    /// Reset all: every Body control back to the character's own; the Skin page is separate and has its own Reset.
    fn reset(&self) {
        if self.part == Part::Skin {
            sk::ui_reset();
            return;
        }
        reset_body();
    }

    pub fn content_h(&self) -> f32 {
        TOP_H + rows(self.part).into_iter().map(row_h).sum::<f32>() + 20.0
    }

    fn clamp_scroll(&mut self, view: Rect) {
        self.scroll = self.scroll.clamp(0.0, (self.content_h() - view.h).max(0.0));
    }

    /// Row rectangles against `view` (scrolled), top row first.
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

    /// The swatch chips of the swatch row, five to a line.
    fn swatch_rects(row: Rect) -> Vec<Rect> {
        let (cols, gap) = (5usize, 14.0);
        let w = ((row.w - gap * (cols as f32 - 1.0)) / cols as f32).min(150.0);
        (0..sk::PRESETS.len())
            .map(|i| Rect::new(row.x + (i % cols) as f32 * (w + gap), row.y + 6.0 + (i / cols) as f32 * 58.0, w, 30.0))
            .collect()
    }

    fn track_rect(r: Rect) -> Rect {
        Rect::new(r.x + LABEL_W, r.y + 29.0, (r.w - LABEL_W - VALUE_W).max(10.0), 6.0)
    }

    /// Pad / keyboard. True when the key was used. `view` = the widget's rectangle (for scrolling the focus into view).
    /// The first row has the focus (Up from here goes to the top bar).
    pub fn at_top(&self) -> bool {
        self.focus == 0
    }

    pub fn key(&mut self, view: Rect, k: Key) -> bool {
        let list = focus_list(self.part);
        self.focus = self.focus.min(list.len() - 1);
        match k {
            Key::Up => self.focus = self.focus.saturating_sub(1),
            Key::Down => self.focus = (self.focus + 1).min(list.len() - 1),
            Key::Left | Key::Right => {
                if list[self.focus] == Some(Row::PresetBtns) {
                    self.btn = if k == Key::Right { (self.btn + 1).min(PRESET_BTNS.len() - 1) } else { self.btn.saturating_sub(1) };
                    self.scroll_to_focus(view);
                    return true;
                }
                if let (Some(r), true) = (list[self.focus], shared::available() || matches!(list[self.focus], Some(Row::Bounce(_) | Row::Skin(_) | Row::Swatches | Row::Gait | Row::Presets))) {
                    if r == Row::Presets {
                        let g = ps::lock();
                        let (n, at) = (g.list.len() as i64, g.sel.map_or(-1, |i| i as i64));
                        drop(g);
                        let to = (at + if k == Key::Right { 1 } else { -1 }).clamp(0, n - 1);
                        if n > 0 {
                            self.apply_preset(to as usize);
                        }
                        self.scroll_to_focus(view);
                        return true;
                    }
                    if r == Row::Swatches {
                        let dir: i64 = if k == Key::Right { 1 } else { -1 };
                        let at = sk::lock().values.preset_index().map_or(if dir > 0 { -1 } else { sk::PRESETS.len() as i64 }, |i| i as i64);
                        sk::ui_preset((at + dir).clamp(0, sk::PRESETS.len() as i64 - 1) as usize);
                        self.scroll_to_focus(view);
                        return true;
                    }
                    let v = self::view();
                    let (pos, lo, hi) = v.track(r);
                    let own = v.own_at(r);
                    let new = step_pos(pos, lo, hi, own, if k == Key::Right { 1.0 } else { -1.0 });
                    Self::put(r, if (new - own).abs() <= 1e-6 { None } else { Some(new) });
                }
            }
            Key::Accept => match list[self.focus] {
                None => self.reset(),
                Some(Row::Swatches) => {
                    sk::ui_reset();
                }
                Some(Row::Presets) => {
                    let at = ps::lock().sel;
                    if let Some(i) = at {
                        self.apply_preset(i);
                    }
                }
                Some(Row::PresetBtns) => self.press_preset(PRESET_BTNS[self.btn]),
                Some(r) => Self::put(r, None),
            },
            _ => return false,
        }
        self.scroll_to_focus(view);
        true
    }

    fn scroll_to_focus(&mut self, view: Rect) {
        let Some(Some(r)) = focus_list(self.part).get(self.focus).copied() else {
            self.scroll = 0.0;
            return;
        };
        if let Some((_, rect)) = self.layout(view).into_iter().find(|(x, _)| *x == r) {
            if rect.y < view.y + TOP_H {
                self.scroll -= view.y + TOP_H - rect.y;
            } else if rect.bottom() > view.bottom() - 10.0 {
                self.scroll += rect.bottom() - view.bottom() + 10.0;
            }
        }
        self.clamp_scroll(view);
    }

    /// `pad`: the pad / keyboard is the active device, so the focus ring shows.
    pub fn draw(&self, g: &mut Gfx, view: Rect, pad: bool) {
        let fl = focus_list(self.part);
        let focus = if pad { fl.get(self.focus).copied() } else { None };
        let v = self::view();
        g.clip(view);
        if self.part == Part::Skin && !sk::lock().enabled {
            g.text("Skin tone is not available right now.", view.x + PAD, view.y + 24.0, T_BODY - 2.0, Weight::Regular, WARNING);
            g.unclip();
            return;
        }
        let note = if !v.ready {
            if v.reason.is_empty() { "Waiting for the character to stand. Sliders work once it does.".to_string() } else { v.reason.clone() }
        } else if self.part == Part::Body {
            "0 is the character's own body. Changes preview live; press Wear to save.".to_string()
        } else {
            "Changes preview live on the character in front of you; press Wear to save.".to_string()
        };
        g.text(&note, view.x + PAD, view.y + 24.0, T_BODY - 2.0, Weight::Regular, if v.ready { MIST_DIM } else { WARNING });
        let rb = Self::reset_button(view);
        g.rrect(rb, RADIUS, STEEL_HI);
        g.text_in(if self.part == Part::Skin { "Reset" } else { "Reset all" }, rb, T_BODY, Weight::Semibold, if v.ready { IVORY } else { MIST_DIM }, Align::Center);
        if focus == Some(None) {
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
                Row::Section(sc) => {
                    g.text(sc.label(), rect.x, rect.y + 30.0, T_SECTION, Weight::Semibold, CHAMPAGNE);
                    if sc == Sect::Presets {
                        g.text_in("Add a character's body in the Character tab, under Models", Rect::new(rect.x + 180.0, rect.y + 30.0, (rect.w - 180.0).max(1.0), 28.0), T_CAPTION, Weight::Regular, MIST_DIM, Align::Right);
                    }
                    g.line(rect.x, rect.bottom() - 6.0, rect.right(), rect.bottom() - 6.0, 1.0, STEEL);
                }
                Row::Head(gr) => {
                    g.text(group_label(gr), rect.x, rect.y + 26.0, T_BODY, Weight::Semibold, IVORY);
                }
                Row::Presets => {
                    let (names, sel): (Vec<String>, Option<usize>) = {
                        let p = ps::lock();
                        (p.list.iter().map(|x| x.name.clone()).collect(), p.sel)
                    };
                    for (i, (chip, n)) in preset_rects(rect, names.len()).into_iter().zip(names.iter()).enumerate() {
                        g.rrect(chip, RADIUS, STEEL_HI);
                        if sel == Some(i) {
                            g.stroke(chip.inset(-3.0), RADIUS + 3.0, 3.0, CHAMPAGNE_HI);
                        }
                        match &self.naming {
                            Some(t) if sel == Some(i) => {
                                let t = if t.is_empty() { "Type a name|".to_string() } else { format!("{t}|") };
                                g.text_in(&t, chip, T_BODY - 2.0, Weight::Regular, CHAMPAGNE, Align::Center);
                            }
                            _ => g.text_in(n, chip, T_BODY - 2.0, Weight::Regular, if sel == Some(i) { IVORY } else { MIST }, Align::Center),
                        }
                    }
                    if focus == Some(Some(r)) {
                        g.stroke(rect.inset(-3.0), RADIUS, 3.0, CHAMPAGNE_HI);
                    }
                }
                Row::PresetBtns => {
                    let (sel, full) = {
                        let p = ps::lock();
                        (p.sel.is_some(), p.list.len() >= ps::MAX_PRESETS)
                    };
                    for (i, (b, at)) in PRESET_BTNS.into_iter().zip(preset_btn_rects(rect)).enumerate() {
                        let (t, live) = match b {
                            PresetBtn::Save => (if full { "Presets full" } else { "Save this body" }, !full),
                            PresetBtn::Rename => ("Rename", sel),
                            PresetBtn::Delete => (if self.confirm_delete.is_some() { "Confirm" } else { "Delete" }, sel),
                        };
                        g.rrect(at, RADIUS, STEEL_HI);
                        g.text_in(t, at, T_BODY, Weight::Semibold, if live && row_live(r) { IVORY } else { MIST_DIM }, Align::Center);
                        if focus == Some(Some(r)) && self.btn == i {
                            g.stroke(at.inset(-3.0), RADIUS, 3.0, CHAMPAGNE_HI);
                        }
                    }
                }
                Row::Swatches => {
                    let cur = sk::lock().values.preset_index();
                    for (i, (chip, p)) in Self::swatch_rects(rect).into_iter().zip(sk::PRESETS.iter()).enumerate() {
                        g.rrect(chip, RADIUS, crate::canvas::Color::rgb(u32::from(p.rgb[0]) << 16 | u32::from(p.rgb[1]) << 8 | u32::from(p.rgb[2])));
                        if cur == Some(i) {
                            g.stroke(chip.inset(-3.0), RADIUS + 3.0, 3.0, CHAMPAGNE_HI);
                        }
                        g.text_in(p.name, Rect::new(chip.x - 10.0, chip.bottom() + 2.0, chip.w + 20.0, 22.0), T_CAPTION, Weight::Regular, if cur == Some(i) { IVORY } else { MIST_DIM }, Align::Center);
                    }
                    if focus == Some(Some(r)) {
                        g.stroke(rect.inset(-3.0), RADIUS, 3.0, CHAMPAGNE_HI);
                    }
                }
                _ => {
                    self.draw_row(g, &v, r, rect);
                    if focus == Some(Some(r)) {
                        g.stroke(rect.inset(-3.0), RADIUS, 3.0, CHAMPAGNE_HI);
                    }
                }
            }
        }
        g.unclip();
        // scroll indicator
        let total = self.content_h();
        if total > view.h + 0.5 {
            let track = Rect::new(view.right() - 12.0, view.y + 8.0, 4.0, view.h - 16.0);
            g.rrect(track, 2.0, STEEL.faded(0.5));
            let th = (view.h / total * track.h).max(36.0);
            let ty = track.y + (self.scroll / (total - view.h)).clamp(0.0, 1.0) * (track.h - th);
            g.rrect(Rect::new(track.x, ty, 4.0, th), 2.0, MIST_DIM);
        }
    }

    fn draw_row(&self, g: &mut Gfx, v: &View, r: Row, rect: Rect) {
        let label = match r {
            Row::Size => "Size".to_string(),
            Row::Mass(bp::Mass::Fat) => "Weight".to_string(),
            Row::Mass(bp::Mass::Muscle) => "Muscle".to_string(),
            Row::Slider(i) => nice(bp::SLIDERS[i].label),
            Row::Bounce(i) => bounce_label(i).to_string(),
            Row::Skin(i) => nice(sk::SK_CTLS[i].label),
            Row::Gait => "Preview gait".to_string(),
            Row::Section(_) | Row::Head(_) | Row::Swatches | Row::Presets | Row::PresetBtns => return,
        };
        let live = match r {
            Row::Bounce(_) => jg::lock().enabled,
            Row::Skin(_) => sk::lock().enabled,
            Row::Gait => walk_live(),
            _ => v.ready,
        };
        let (pos, lo, hi) = v.track(r);
        let tr = Self::track_rect(rect);
        let t = if hi > lo { ((pos - lo) / (hi - lo)).clamp(0.0, 1.0) } else { 0.0 };
        let mark = v.own_mark(r);
        let held = v.let_go(r);
        g.text(&label, rect.x, rect.y + 18.0, T_BODY, Weight::Regular, if live { MIST } else { MIST_DIM });
        g.rrect(tr, 3.0, STEEL.faded(0.7));
        // the own-value mark
        g.rrect(Rect::new(tr.x + tr.w * mark - 1.0, tr.y - 7.0, 2.0, 20.0), 1.0, MIST_DIM);
        let changed = match r {
            Row::Size => v.ov.size.is_some(),
            Row::Bounce(i) => (pos - jg::JG_CTLS[i].def).abs() > 1e-6,
            Row::Skin(i) => (pos - sk::SK_CTLS[i].def).abs() > 1e-6,
            Row::Gait => pos.round() >= 1.0,
            _ => pos.abs() > bp::EPS,
        };
        if changed && live {
            let (a, b) = (tr.x + tr.w * mark.min(t), tr.x + tr.w * mark.max(t));
            g.rrect(Rect::new(a, tr.y, (b - a).max(2.0), tr.h), 3.0, CHAMPAGNE.faded(0.8));
        }
        let knob = if !live { STEEL_HI } else if self.drag == Some(r) { CHAMPAGNE_HI } else if changed { CHAMPAGNE } else { MIST };
        g.circle(tr.x + tr.w * t, tr.y + 3.0, 11.0, knob);
        let text = match r {
            Row::Size => format!("{:.3}x", pos),
            Row::Bounce(_) => format!("{:.2}", pos),
            Row::Skin(i) => sk::value_text_own(i, pos, sk::lock().own),
            Row::Gait => wk::gait_label(pos.round().clamp(0.0, 3.0) as u8).to_string(),
            _ => format!("{:+.2}", pos),
        };
        let vr = Rect::new(rect.right() - VALUE_W + 20.0, rect.y, VALUE_W - 20.0, ROW_H);
        g.text_in(&text, vr, T_BODY, Weight::Regular, if held { WARNING } else if changed { IVORY } else { MIST_DIM }, Align::Right);
        if held {
            g.text("held by the game", rect.x + LABEL_W, rect.y + 46.0, T_CAPTION, Weight::Regular, WARNING);
        } else if let (Row::Size, Some(why)) = (r, v.size_held) {
            g.text(why, rect.x + LABEL_W, rect.y + 46.0, T_CAPTION, Weight::Regular, WARNING);
        }
    }

    /// Pointer handling, design coordinates. `click`: the press edge; `down`: the button is held. True when the
    /// pointer was used here (the caller should not also scroll or click behind it).
    pub fn update(&mut self, view: Rect, mouse: Option<(f32, f32)>, down: bool, click: bool, wheel: f32) -> bool {
        if !down {
            self.drag = None;
        }
        let inside = mouse.is_some_and(|(x, y)| view.contains(x, y));
        let mut used = false;
        if wheel != 0.0 && inside {
            self.scroll += wheel * 120.0; // as the wardrobe grid: the app adds the wheel
            used = true;
        }
        self.clamp_scroll(view);
        let Some((mx, my)) = mouse else { return used };
        let any_live = if self.part == Part::Skin { sk::lock().enabled } else { shared::available() || jg::lock().enabled || walk_live() };
        if !any_live {
            return used || inside && click;
        }
        if click && inside {
            used = true;
            if Self::reset_button(view).contains(mx, my) {
                self.reset();
                return true;
            }
            if my >= view.y + TOP_H {
                for (r, rect) in self.layout(view) {
                    if r == Row::Swatches && rect.contains(mx, my) {
                        if let Some(i) = Self::swatch_rects(rect).iter().position(|c| c.contains(mx, my)) {
                            sk::ui_preset(i);
                        }
                        break;
                    }
                    if !row_live(r) || !rect.contains(mx, my) {
                        continue;
                    }
                    match r {
                        Row::Presets => {
                            let n = ps::lock().list.len();
                            if let Some(i) = preset_rects(rect, n).iter().position(|c| c.contains(mx, my)) {
                                self.apply_preset(i);
                            }
                            break;
                        }
                        Row::PresetBtns => {
                            if let Some(i) = preset_btn_rects(rect).iter().position(|c| c.contains(mx, my)) {
                                self.btn = i;
                                self.press_preset(PRESET_BTNS[i]);
                            }
                            break;
                        }
                        _ => {}
                    }
                    let tr = Self::track_rect(rect);
                    if mx >= tr.x - 14.0 && mx <= tr.right() + 14.0 {
                        self.drag = Some(r);
                    } else if mx > tr.right() + 14.0 {
                        // the value: back to the character's own
                        Self::put(r, None);
                    }
                    break;
                }
            }
        }
        if let (Some(r), true) = (self.drag, down || click) {
            used = true;
            if let Some((_, rect)) = self.layout(view).into_iter().find(|(x, _)| *x == r) {
                let tr = Self::track_rect(rect);
                let t = ((mx - tr.x) / tr.w).clamp(0.0, 1.0);
                let v = self::view();
                let (_, lo, hi) = v.track(r);
                let mut pos = lo + t * (hi - lo);
                let own_pos = v.own_at(r);
                if (pos - own_pos).abs() <= SNAP * (hi - lo) {
                    Self::put(r, None);
                } else {
                    if r == Row::Size {
                        pos = pos.clamp(lo, hi);
                    }
                    Self::put(r, Some(pos));
                }
            }
        }
        used
    }

    /// `None` = the character's own.
    fn put(r: Row, pos: Option<f32>) {
        match r {
            Row::Size => {
                shared::ui_set_size(pos);
            }
            Row::Slider(i) => {
                shared::ui_set_slider(i, pos.unwrap_or(0.0));
            }
            Row::Mass(m) => {
                shared::ui_set_mass(m, pos.unwrap_or(0.0));
            }
            Row::Bounce(i) => {
                jg::ui_set(i, pos.unwrap_or(jg::JG_CTLS[i].def));
            }
            Row::Skin(i) => {
                sk::ui_set(i, pos.unwrap_or(sk::SK_CTLS[i].def));
            }
            Row::Gait => {
                wk::ui_gait(pos.unwrap_or(0.0));
            }
            Row::Section(_) | Row::Head(_) | Row::Swatches | Row::Presets | Row::PresetBtns => {}
        }
    }
}

/// Every Body control back to the character's own (Body's Reset all).
fn reset_body() {
    shared::ui_reset_all();
    if jg::lock().enabled {
        for (i, c) in jg::JG_CTLS.iter().enumerate() {
            jg::ui_set(i, c.def);
        }
    }
}

/// Body and Skin back to the character's own (the Looks tab's Full reset).
pub fn reset_body_and_skin() {
    reset_body();
    sk::ui_reset();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_lands_on_own_when_crossing() {
        // track -0.5..1.5 (span 2.0), step 0.04; own 0
        assert!((step_pos(0.02, -0.5, 1.5, 0.0, -1.0)).abs() < 1e-9, "crossing own stops on it");
        assert!((step_pos(0.0, -0.5, 1.5, 0.0, 1.0) - 0.04).abs() < 1e-6, "from own it moves off");
        assert!((step_pos(0.0, -0.5, 1.5, 0.0, -1.0) + 0.04).abs() < 1e-6);
        assert_eq!(step_pos(1.5, -0.5, 1.5, 0.0, 1.0), 1.5, "clamped at the end");
        assert_eq!(step_pos(-0.5, -0.5, 1.5, 0.0, -1.0), -0.5);
    }

    #[test]
    fn focus_list_starts_at_reset_and_skips_headings() {
        let _g = crate::GLOBAL_BODY_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let l = focus_list(Part::Body);
        assert_eq!(l[0], None);
        assert_eq!(l[1], Some(Row::Size));
        assert!(l.iter().flatten().all(|r| !is_head(*r)));
        assert_eq!(l.len(), 2 + bp::Mass::ALL.len() + bp::SLIDERS.len());
    }

    #[test]
    fn a_control_the_body_lacks_has_no_row() {
        let _g = crate::GLOBAL_BODY_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let base: Vec<(u32, f32)> = bp::SLIDERS[1..].iter().flat_map(|s| s.kind.ids()).map(|id| (id, 0.0)).collect();
        let prev = std::mem::replace(&mut shared::lock().base, base);
        let r = rows(Part::Body);
        shared::lock().base = prev;
        assert!(!r.contains(&Row::Slider(0)) && r.contains(&Row::Slider(1)));
    }

    /// Heading names of a page, in order.
    fn heads(part: Part) -> Vec<String> {
        rows(part)
            .into_iter()
            .filter_map(|r| match r {
                Row::Section(s) => Some(s.label().to_string()),
                Row::Head(g) => Some(group_label(g).to_string()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn body_page_sections_run_overall_upper_lower_bounce() {
        let _g = crate::GLOBAL_BODY_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev = jg::lock().enabled;
        jg::lock().enabled = true;
        let sections: Vec<Sect> = rows(Part::Body).into_iter().filter_map(|r| if let Row::Section(s) = r { Some(s) } else { None }).collect();
        assert_eq!(sections, [Sect::Overall, Sect::Upper, Sect::Lower, Sect::Bounce]);
        assert_eq!(rows(Part::Body)[..2], [Row::Section(Sect::Overall), Row::Size], "size comes first");
        assert_eq!(heads(Part::Body), ["Overall", "Upper Body", "Chest", "Arms & Shoulders", "Back", "Neck", "Belly & Waist", "Lower Body", "Hips & Butt", "Legs", "Bounce"]);
        jg::lock().enabled = false;
        assert!(!rows(Part::Body).contains(&Row::Section(Sect::Bounce)), "no Bounce heading without Bounce rows");
        jg::lock().enabled = prev;
    }

    #[test]
    fn every_heading_has_rows_and_every_slider_is_shown_once() {
        let _g = crate::GLOBAL_BODY_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev = jg::lock().enabled;
        jg::lock().enabled = true;
        let r = rows(Part::Body);
        for (i, x) in r.iter().enumerate() {
            if is_head(*x) {
                let n = r.get(i + 1).copied();
                let ok = match x {
                    Row::Section(_) => matches!(n, Some(Row::Head(_) | Row::Size | Row::Bounce(_))),
                    _ => matches!(n, Some(Row::Slider(_))),
                };
                assert!(ok, "orphan heading {x:?}");
            }
        }
        let mut seen: Vec<usize> = r.iter().filter_map(|x| if let Row::Slider(i) = x { Some(*i) } else { None }).collect();
        seen.sort_unstable();
        assert_eq!(seen, (0..bp::SLIDERS.len()).collect::<Vec<_>>(), "all 36 sliders, once each");
        let mut groups: Vec<bp::Group> = UPPER.iter().chain(LOWER.iter()).copied().collect();
        groups.sort_by_key(|g| bp::Group::ORDER.iter().position(|o| o == g));
        assert_eq!(groups, bp::Group::ORDER);
        jg::lock().enabled = prev;
    }

    #[test]
    fn skin_page_is_swatches_then_sliders_and_empty_when_off() {
        let _g = crate::GLOBAL_BODY_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev = sk::lock().enabled;
        sk::lock().enabled = true;
        let r = rows(Part::Skin);
        assert_eq!(r[0], Row::Swatches);
        assert_eq!(r.len(), 1 + sk::SK_CTLS.len());
        assert!(r.iter().all(|x| !is_head(*x)));
        sk::lock().enabled = false;
        assert!(rows(Part::Skin).is_empty());
        sk::lock().enabled = prev;
        assert!(rows(Part::Body).iter().all(|x| !matches!(x, Row::Skin(_) | Row::Swatches)), "Skin rows left the Body page");
    }

    #[test]
    fn labels_are_short_title_case() {
        assert_eq!(nice("Breast shape: round"), "Breast Roundness");
        assert_eq!(nice("Love handles fat"), "Love Handles Fat");
        assert!(bp::SLIDERS.iter().all(|s| !nice(s.label).contains(':')));
    }
}
