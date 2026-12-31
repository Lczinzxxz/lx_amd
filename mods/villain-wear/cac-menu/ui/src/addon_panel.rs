//! Generic external add-on customizer panel: spectrum colour wheel, up to 10 hover-preview preset swatches,
//! 3 sliders, optional opt-in gate button, and Reset button backed by `cac_body_pure::addon_panel`.

use cac_body_pure::addon_panel::{self as ap, PanelValues};

use crate::app::Key;
use crate::canvas::{Color, Rect};
use crate::gfx::{Align, Gfx};
use crate::spectrum_wheel::{self as sw, WheelGeo};
use crate::text::Weight;
use crate::theme::*;

const PAD: f32 = 16.0;
const RING_W: f32 = 20.0;
const MAX_SWATCHES: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drag {
    Ring,
    Square,
    S0,
    S1,
    S2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    Preset(usize),
    S0,
    S1,
    S2,
    Reset,
}

pub struct AddonPanel {
    last_idx: Option<usize>,
    hue: f32,
    sat: f32,
    val: f32,
    drag: Option<Drag>,
    hover_preset: Option<usize>,
    hover_reset: bool,
    focus: Focus,
}

impl Default for AddonPanel {
    fn default() -> Self {
        Self::new()
    }
}

struct Lay {
    header: Rect,
    wheel: WheelGeo,
    swatch_rects: Vec<Rect>,
    sliders: [Rect; 3],
    reset: Rect,
}

fn lay(view: Rect, preset_count: usize) -> Lay {
    let x = view.x + PAD;
    let w = (view.w - 2.0 * PAD).max(260.0);
    let header = Rect::new(x, view.y + 8.0, w, 24.0);
    let top_y = header.bottom() + 10.0;

    let two_col = w >= 460.0;
    let (wheel, right_x, right_w, swatches_y) = if two_col {
        let lw = (w * 0.44).clamp(180.0, 240.0);
        let r = (lw * 0.5 - 6.0).clamp(72.0, 114.0);
        let wg = WheelGeo::new(x + lw * 0.5, top_y + r + 4.0, r, RING_W);
        (wg, x + lw + 18.0, (w - lw - 18.0).max(180.0), top_y)
    } else {
        let r = ((w * 0.42).min(96.0)).max(68.0);
        let wg = WheelGeo::new(x + w * 0.5, top_y + r + 2.0, r, RING_W);
        (wg, x, w, top_y + r * 2.0 + 16.0)
    };

    let n = preset_count.min(MAX_SWATCHES);
    let cols = 5usize;
    let gap = 8.0;
    let chip_w = ((right_w - gap * (cols as f32 - 1.0)) / cols as f32).max(28.0);
    let chip_h = 30.0;
    let mut swatch_rects = Vec::with_capacity(n);
    for i in 0..n {
        let c = i % cols;
        let row = i / cols;
        swatch_rects.push(Rect::new(
            right_x + c as f32 * (chip_w + gap),
            swatches_y + 20.0 + row as f32 * (chip_h + gap),
            chip_w,
            chip_h,
        ));
    }

    let slider_top = swatch_rects
        .last()
        .map_or(swatches_y + 20.0, |r| r.bottom() + 20.0);
    let slider_step = 48.0;
    let sliders = [
        Rect::new(right_x, slider_top, right_w, 22.0),
        Rect::new(right_x, slider_top + slider_step, right_w, 22.0),
        Rect::new(right_x, slider_top + slider_step * 2.0, right_w, 22.0),
    ];

    let reset_y = sliders[2].bottom() + 18.0;
    let reset = Rect::new(right_x, reset_y, right_w.min(180.0), 34.0);
    Lay { header, wheel, swatch_rects, sliders, reset }
}

impl AddonPanel {
    pub fn new() -> Self {
        Self {
            last_idx: None,
            hue: 10.0,
            sat: 0.45,
            val: 0.70,
            drag: None,
            hover_preset: None,
            hover_reset: false,
            focus: Focus::Preset(0),
        }
    }

    pub fn clear_drag(&mut self) {
        self.drag = None;
        self.hover_preset = None;
        self.hover_reset = false;
        if let Some(prev) = self.last_idx {
            ap::ui_hover(prev, None);
        }
    }

    fn ensure_panel(&mut self, idx: usize) {
        if self.last_idx != Some(idx) {
            if let Some(prev) = self.last_idx {
                ap::ui_hover(prev, None);
            }
            self.last_idx = Some(idx);
            self.drag = None;
            self.hover_preset = None;
            self.hover_reset = false;
            if let Some(st) = ap::lock().get(idx) {
                let cur = st.value.unwrap_or(st.spec.defaults);
                let (h, s, v) = sw::rgb_to_hsv(cur.rgb, 10.0);
                self.hue = h;
                self.sat = s;
                self.val = v;
                self.focus = if st.spec.presets.is_empty() { Focus::S0 } else { Focus::Preset(0) };
            }
        }
    }

    fn sync_hsv(&mut self, cur: PanelValues) {
        let (h, s, v) = sw::rgb_to_hsv(cur.rgb, self.hue);
        self.hue = h;
        self.sat = s;
        self.val = v;
    }

    fn current(idx: usize) -> Option<PanelValues> {
        ap::lock().get(idx).map(|st| st.value.unwrap_or(st.spec.defaults))
    }

    fn slider_val(r: Rect, mx: f32) -> u8 {
        if r.w <= 1.0 {
            return 50;
        }
        (((mx - r.x) / r.w).clamp(0.0, 1.0) * 100.0).round() as u8
    }

    pub fn update(&mut self, idx: usize, view: Rect, mouse: Option<(f32, f32)>, down: bool, click: bool) -> bool {
        self.ensure_panel(idx);
        let (live_ok, gated, defaults, presets) = {
            let g = ap::lock();
            let Some(st) = g.get(idx) else { return false };
            (
                st.enabled && st.character.is_some(),
                st.opt_in_gated && st.value.is_none(),
                st.spec.defaults,
                st.spec.presets.clone(),
            )
        };
        let n_presets = presets.len().min(MAX_SWATCHES);
        let l = lay(view, n_presets);
        if !down {
            self.drag = None;
        }
        let Some((mx, my)) = mouse else {
            self.hover_preset = None;
            self.hover_reset = false;
            ap::ui_hover(idx, None);
            return false;
        };
        let inside = view.contains(mx, my);
        if !inside && self.drag.is_none() {
            self.hover_preset = None;
            self.hover_reset = false;
            ap::ui_hover(idx, None);
            return false;
        }

        if gated {
            self.hover_preset = None;
            let toggle = Rect::new(l.header.x, l.header.bottom() + 18.0, 290.0, 40.0);
            self.hover_reset = toggle.contains(mx, my);
            ap::ui_hover(idx, None);
            if click && live_ok && self.hover_reset {
                ap::ui_set(idx, Some(defaults));
                return true;
            }
            return inside;
        }

        if click && live_ok {
            if let Some(h) = l.wheel.ring_hue(mx, my, 4.0) {
                self.drag = Some(Drag::Ring);
                self.hue = h;
                if let Some(mut cur) = Self::current(idx) {
                    cur.rgb = sw::hsv_to_rgb(self.hue, self.sat, self.val);
                    ap::ui_set(idx, Some(cur));
                }
                return true;
            }
            if l.wheel.square.contains(mx, my) {
                self.drag = Some(Drag::Square);
                let (s, v) = l.wheel.square_sv(mx, my);
                self.sat = s;
                self.val = v;
                if let Some(mut cur) = Self::current(idx) {
                    cur.rgb = sw::hsv_to_rgb(self.hue, self.sat, self.val);
                    ap::ui_set(idx, Some(cur));
                }
                return true;
            }
            for (i, &r) in l.swatch_rects.iter().enumerate() {
                if r.contains(mx, my) {
                    if let Some(mut cur) = Self::current(idx) {
                        cur.rgb = presets[i].1;
                        self.sync_hsv(cur);
                        self.focus = Focus::Preset(i);
                        ap::ui_set(idx, Some(cur));
                    }
                    return true;
                }
            }
            for (si, (&r, d)) in l.sliders.iter().zip([Drag::S0, Drag::S1, Drag::S2]).enumerate() {
                let hit = Rect::new(r.x, r.y - 6.0, r.w, r.h + 12.0);
                if hit.contains(mx, my) {
                    self.drag = Some(d);
                    self.focus = [Focus::S0, Focus::S1, Focus::S2][si];
                    let v = Self::slider_val(r, mx);
                    if let Some(mut cur) = Self::current(idx) {
                        match d {
                            Drag::S0 => cur.s0 = v,
                            Drag::S1 => cur.s1 = v,
                            Drag::S2 => cur.s2 = v,
                            _ => {}
                        }
                        ap::ui_set(idx, Some(cur));
                    }
                    return true;
                }
            }
            if l.reset.contains(mx, my) {
                self.focus = Focus::Reset;
                ap::ui_set(idx, None);
                return true;
            }
        }

        if down && live_ok {
            if let Some(d) = self.drag {
                if let Some(mut cur) = Self::current(idx) {
                    match d {
                        Drag::Ring => {
                            self.hue = sw::hue_at(mx - l.wheel.cx, my - l.wheel.cy);
                            cur.rgb = sw::hsv_to_rgb(self.hue, self.sat, self.val);
                        }
                        Drag::Square => {
                            let (s, v) = l.wheel.square_sv(mx, my);
                            self.sat = s;
                            self.val = v;
                            cur.rgb = sw::hsv_to_rgb(self.hue, self.sat, self.val);
                        }
                        Drag::S0 => cur.s0 = Self::slider_val(l.sliders[0], mx),
                        Drag::S1 => cur.s1 = Self::slider_val(l.sliders[1], mx),
                        Drag::S2 => cur.s2 = Self::slider_val(l.sliders[2], mx),
                    }
                    ap::ui_set(idx, Some(cur));
                }
                return true;
            }
        }

        self.hover_preset = l.swatch_rects.iter().position(|r| r.contains(mx, my));
        self.hover_reset = l.reset.contains(mx, my);
        if live_ok {
            if let Some(i) = self.hover_preset {
                if let Some(mut preview) = Self::current(idx) {
                    preview.rgb = presets[i].1;
                    ap::ui_hover(idx, Some(preview));
                }
            } else {
                ap::ui_hover(idx, None);
            }
        }
        inside
    }

    pub fn key(&mut self, idx: usize, k: Key) -> bool {
        self.ensure_panel(idx);
        let (live_ok, gated, defaults, presets) = {
            let g = ap::lock();
            let Some(st) = g.get(idx) else { return false };
            (
                st.enabled && st.character.is_some(),
                st.opt_in_gated && st.value.is_none(),
                st.spec.defaults,
                st.spec.presets.clone(),
            )
        };
        if !live_ok {
            return false;
        }
        if gated {
            if k == Key::Accept {
                ap::ui_set(idx, Some(defaults));
                return true;
            }
            return false;
        }
        let n_presets = presets.len().min(MAX_SWATCHES);
        match k {
            Key::Reset => {
                ap::ui_set(idx, None);
                true
            }
            Key::Up => {
                self.focus = match self.focus {
                    Focus::Preset(i) if i >= 5 => Focus::Preset(i - 5),
                    Focus::Preset(_) => return false,
                    Focus::S0 => {
                        if n_presets == 0 {
                            return false;
                        }
                        Focus::Preset(if n_presets > 5 { 5 } else { 0 })
                    }
                    Focus::S1 => Focus::S0,
                    Focus::S2 => Focus::S1,
                    Focus::Reset => Focus::S2,
                };
                true
            }
            Key::Down => {
                self.focus = match self.focus {
                    Focus::Preset(i) if i + 5 < n_presets => Focus::Preset(i + 5),
                    Focus::Preset(_) => Focus::S0,
                    Focus::S0 => Focus::S1,
                    Focus::S1 => Focus::S2,
                    Focus::S2 | Focus::Reset => Focus::Reset,
                };
                true
            }
            Key::Left => match self.focus {
                Focus::Preset(i) if i % 5 > 0 => {
                    self.focus = Focus::Preset(i - 1);
                    true
                }
                Focus::S0 | Focus::S1 | Focus::S2 => {
                    if let Some(mut cur) = Self::current(idx) {
                        match self.focus {
                            Focus::S0 => cur.s0 = cur.s0.saturating_sub(5),
                            Focus::S1 => cur.s1 = cur.s1.saturating_sub(5),
                            Focus::S2 => cur.s2 = cur.s2.saturating_sub(5),
                            _ => {}
                        }
                        ap::ui_set(idx, Some(cur));
                    }
                    true
                }
                _ => false,
            },
            Key::Right => match self.focus {
                Focus::Preset(i) if i % 5 < 4 && i + 1 < n_presets => {
                    self.focus = Focus::Preset(i + 1);
                    true
                }
                Focus::S0 | Focus::S1 | Focus::S2 => {
                    if let Some(mut cur) = Self::current(idx) {
                        match self.focus {
                            Focus::S0 => cur.s0 = (cur.s0 + 5).min(100),
                            Focus::S1 => cur.s1 = (cur.s1 + 5).min(100),
                            Focus::S2 => cur.s2 = (cur.s2 + 5).min(100),
                            _ => {}
                        }
                        ap::ui_set(idx, Some(cur));
                    }
                    true
                }
                _ => false,
            },
            Key::Accept => match self.focus {
                Focus::Preset(i) if i < n_presets => {
                    if let Some(mut cur) = Self::current(idx) {
                        cur.rgb = presets[i].1;
                        self.sync_hsv(cur);
                        ap::ui_set(idx, Some(cur));
                    }
                    true
                }
                Focus::Reset => {
                    ap::ui_set(idx, None);
                    true
                }
                _ => false,
            },
            _ => false,
        }
    }

    pub fn draw(&self, idx: usize, g: &mut Gfx, view: Rect, pad: bool) {
        let Some(shared) = ap::lock().get(idx).cloned() else {
            return;
        };
        let n_presets = shared.spec.presets.len().min(MAX_SWATCHES);
        let l = lay(view, n_presets);
        let live = shared.enabled && shared.character.is_some();
        let active = shared.value;
        let cur = active.unwrap_or(shared.spec.defaults);
        let (h, s, v) = if self.drag.is_some() && self.last_idx == Some(idx) {
            (self.hue, self.sat, self.val)
        } else if let Some(val) = active {
            sw::rgb_to_hsv(val.rgb, self.hue)
        } else {
            sw::rgb_to_hsv(cur.rgb, self.hue)
        };

        let title = if !shared.enabled {
            format!("{} requires texture_override = on", shared.spec.chip)
        } else if let Some(who) = &shared.character {
            match active {
                Some(st) => format!("{who} — {}  {}  (Wear saves)", shared.spec.title_active, sw::rgb_to_hex(st.rgb)),
                None => format!("{who} — {}", shared.spec.title_prompt),
            }
        } else {
            format!("{} is unavailable for this character", shared.spec.chip)
        };
        g.text(&title, l.header.x, l.header.y, 13.0, Weight::Semibold, if live { IVORY } else { MIST_DIM });

        if shared.opt_in_gated && active.is_none() {
            let toggle = Rect::new(l.header.x, l.header.bottom() + 18.0, 290.0, 40.0);
            g.rrect(toggle, 8.0, if self.hover_reset { STEEL_HI } else { STEEL });
            if pad {
                g.stroke(toggle, 8.0, 1.5, CHAMPAGNE_HI);
            }
            let lbl = shared.spec.opt_in_label.as_deref().unwrap_or("Enable");
            g.text_in(lbl, toggle, 13.0, Weight::Semibold, IVORY, Align::Center);
            return;
        }

        sw::draw_wheel(g, l.wheel, h, s, v, live, true, false);

        if !l.swatch_rects.is_empty() {
            let swatch_hdr = Rect::new(l.swatch_rects[0].x, l.swatch_rects[0].y - 18.0, 220.0, 16.0);
            let hovered_name = self.hover_preset.and_then(|i| shared.spec.presets.get(i)).map(|p| p.0.as_str());
            let hdr_lbl = match hovered_name {
                Some(n) => format!("{} — {n}", shared.spec.swatch_header),
                None => shared.spec.swatch_header.clone(),
            };
            g.text(&hdr_lbl, swatch_hdr.x, swatch_hdr.y, 12.0, Weight::Semibold, MIST_DIM);

            for (i, &r) in l.swatch_rects.iter().enumerate() {
                let rgb = shared.spec.presets[i].1;
                let selected = active.is_some_and(|val| val.rgb == rgb);
                let hovered = self.hover_preset == Some(i);
                let focused = pad && self.focus == Focus::Preset(i);
                sw::draw_swatch_chip(g, r, rgb, selected, hovered, focused, live);
            }
        }

        let specs: [(&str, u8, Focus); 3] = [
            (&shared.spec.slider_labels[0], cur.s0, Focus::S0),
            (&shared.spec.slider_labels[1], cur.s1, Focus::S1),
            (&shared.spec.slider_labels[2], cur.s2, Focus::S2),
        ];
        for (si, (label, val, foc)) in specs.into_iter().enumerate() {
            let r = l.sliders[si];
            let focused = pad && self.focus == foc;
            g.text(label, r.x, r.y - 18.0, 12.0, Weight::Semibold, if focused { CHAMPAGNE } else { MIST_DIM });
            let pct = format!("{val}%");
            g.text_in(&pct, Rect::new(r.x, r.y - 20.0, r.w, 18.0), 12.0, Weight::Semibold, if live { IVORY } else { MIST_DIM }, Align::Right);

            let track = Rect::new(r.x, r.y + r.h * 0.5 - 4.0, r.w, 8.0);
            g.rrect(track, 4.0, STEEL_HI);
            let t = f32::from(val.min(100)) / 100.0;
            let fill_w = (track.w * t).max(0.0);
            if fill_w > 0.5 {
                let fill_col = if live { sw::rgb_color(cur.rgb) } else { MIST_DIM };
                g.rrect(Rect::new(track.x, track.y, fill_w, track.h), 4.0, fill_col);
            }
            let kx = track.x + fill_w;
            g.circle(kx, r.y + r.h * 0.5, 7.0, if focused { CHAMPAGNE_HI } else { Color::rgb(0xF5F5F8) });
        }

        let reset_foc = pad && self.focus == Focus::Reset;
        let bg = if !live || active.is_none() {
            STEEL
        } else if self.hover_reset || reset_foc {
            STEEL_HI
        } else {
            STEEL
        };
        g.rrect(l.reset, 8.0, bg);
        if reset_foc {
            g.stroke(l.reset, 8.0, 1.5, CHAMPAGNE_HI);
        }
        g.text_in(
            "Reset to Default",
            l.reset,
            13.0,
            Weight::Semibold,
            if live && active.is_some() { IVORY } else { MIST_DIM },
            Align::Center,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_steps_addon_panel_sliders_and_presets() {
        let idx = ap::register_panel(ap::PanelSpec {
            id: 4242,
            chip: "Custom Tone".into(),
            title_active: "Custom Tone".into(),
            title_prompt: "Pick a swatch".into(),
            swatch_header: "Tone".into(),
            presets: vec![
                ("One".into(), [0xd0, 0x80, 0x80]),
                ("Two".into(), [0xc0, 0x70, 0x70]),
                ("Three".into(), [0xb0, 0x60, 0x60]),
                ("Four".into(), [0xa0, 0x50, 0x50]),
                ("Five".into(), [0x90, 0x40, 0x40]),
                ("Six".into(), [0x80, 0x30, 0x30]),
            ],
            slider_labels: ["Scale".into(), "Intensity".into(), "Depth".into()],
            defaults: PanelValues { rgb: [0xb4, 0x6c, 0x62], s0: 45, s1: 65, s2: 40 },
            opt_in_label: None,
            cam_view: 0,
            cam_dist: 1.0,
            cam_dz: 0.0,
        });
        {
            let mut g = ap::lock();
            g[idx].enabled = true;
            g[idx].visible = true;
            g[idx].opt_in_gated = false;
            g[idx].character = Some("Lucia".into());
            g[idx].value = None;
            g[idx].hover = None;
        }
        let mut p = AddonPanel::new();
        assert!(p.key(idx, Key::Accept));
        assert_eq!(ap::lock()[idx].value.unwrap().rgb, [0xd0, 0x80, 0x80]);
        assert!(p.key(idx, Key::Down)); // row 2 preset 5
        assert!(p.key(idx, Key::Down)); // focus S0
        assert!(p.key(idx, Key::Right));
        assert_eq!(ap::lock()[idx].value.unwrap().s0, 50);
        assert!(p.key(idx, Key::Reset));
        assert!(ap::lock()[idx].value.is_none());
    }
}
