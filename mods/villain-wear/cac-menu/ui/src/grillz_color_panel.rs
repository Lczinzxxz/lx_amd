//! Grillz custom colour picker: Villain Wear HSV spectrum colour wheel + metallic/gem presets,
//! opened directly from the "Colour" button on any Grillz card (`cac_body_pure::grillz_color`).
//!
//! Villain Wear — Copyright (c) 2026 Villain (Villain-GH), GPL-3.0-or-later.

use cac_body_pure::grillz_color as gc;

use crate::app::Key;
use crate::canvas::{Color, Rect};
use crate::gfx::{Align, Gfx};
use crate::spectrum_wheel::{self as sw, WheelGeo};
use crate::text::Weight;
use crate::theme::*;

const PAD: f32 = 16.0;
const RING_W: f32 = 20.0;

pub fn enabled() -> bool {
    gc::lock().enabled
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drag {
    Ring,
    Square,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    Back,
    Preset(usize),
    Reset,
}

pub struct GrillzColorPanel {
    open: bool,
    model: Option<usize>,
    title: String,
    hue: f32,
    sat: f32,
    val: f32,
    drag: Option<Drag>,
    hover_preset: Option<usize>,
    hover_back: bool,
    hover_reset: bool,
    focus: Focus,
}

impl Default for GrillzColorPanel {
    fn default() -> Self {
        Self::new()
    }
}

struct Lay {
    back: Rect,
    header: Rect,
    wheel: WheelGeo,
    swatch_rects: Vec<Rect>,
    preview: Rect,
    reset: Rect,
}

fn lay(view: Rect) -> Lay {
    let x = view.x + PAD;
    let w = (view.w - 2.0 * PAD).max(260.0);
    let back = Rect::new(x, view.y + 8.0, 148.0, 32.0);
    let header = Rect::new(back.right() + 12.0, view.y + 8.0, (w - 160.0).max(100.0), 32.0);
    let top_y = back.bottom() + 14.0;

    let two_col = w >= 440.0;
    let (wheel, right_x, right_w, swatches_y) = if two_col {
        let lw = (w * 0.46).clamp(180.0, 244.0);
        let r = (lw * 0.5 - 6.0).clamp(76.0, 116.0);
        let wg = WheelGeo::new(x + lw * 0.5, top_y + r + 4.0, r, RING_W);
        (wg, x + lw + 18.0, (w - lw - 18.0).max(180.0), top_y)
    } else {
        let r = ((w * 0.42).min(96.0)).max(68.0);
        let wg = WheelGeo::new(x + w * 0.5, top_y + r + 2.0, r, RING_W);
        (wg, x, w, top_y + r * 2.0 + 16.0)
    };

    let n = gc::PRESETS.len();
    let cols = 5usize;
    let gap = 10.0;
    let chip_w = ((right_w - gap * (cols as f32 - 1.0)) / cols as f32).max(32.0);
    let chip_h = 34.0;
    let mut swatch_rects = Vec::with_capacity(n);
    for i in 0..n {
        let c = i % cols;
        let row = i / cols;
        swatch_rects.push(Rect::new(
            right_x + c as f32 * (chip_w + gap),
            swatches_y + 24.0 + row as f32 * (chip_h + gap),
            chip_w,
            chip_h,
        ));
    }

    let after_swatches = swatch_rects.last().map_or(swatches_y + 24.0, |r| r.bottom() + 18.0);
    let preview = Rect::new(right_x, after_swatches, right_w, 42.0);
    let reset = Rect::new(right_x, preview.bottom() + 14.0, right_w.min(200.0), 36.0);
    Lay { back, header, wheel, swatch_rects, preview, reset }
}

impl GrillzColorPanel {
    pub fn new() -> Self {
        let (h, s, v) = sw::rgb_to_hsv([0xFF, 0xD7, 0x00], 50.0);
        Self {
            open: false,
            model: None,
            title: String::new(),
            hue: h,
            sat: s,
            val: v,
            drag: None,
            hover_preset: None,
            hover_back: false,
            hover_reset: false,
            focus: Focus::Preset(0),
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open_model(&self) -> Option<usize> {
        self.open.then_some(self.model).flatten()
    }

    pub fn open_for(&mut self, model: usize, title: &str) {
        self.open = true;
        self.model = Some(model);
        self.title = title.to_string();
        self.drag = None;
        if let Some(rgb) = gc::lock().rgb {
            let (h, s, v) = sw::rgb_to_hsv(rgb, self.hue);
            self.hue = h;
            self.sat = s;
            self.val = v;
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        self.model = None;
        self.drag = None;
    }

    fn apply_hsv(&self) {
        gc::ui_set_rgb(sw::hsv_to_rgb(self.hue, self.sat, self.val));
    }

    fn apply_rgb(&mut self, rgb: [u8; 3]) {
        let (h, s, v) = sw::rgb_to_hsv(rgb, self.hue);
        self.hue = h;
        self.sat = s;
        self.val = v;
        gc::ui_set_rgb(rgb);
    }

    pub fn key(&mut self, k: Key) -> bool {
        let n = gc::PRESETS.len();
        match k {
            Key::Back => {
                self.close();
                true
            }
            Key::Up => {
                self.focus = match self.focus {
                    Focus::Back => Focus::Back,
                    Focus::Preset(i) if i >= 5 => Focus::Preset(i - 5),
                    Focus::Preset(_) => Focus::Back,
                    Focus::Reset => Focus::Preset(n.saturating_sub(5)),
                };
                true
            }
            Key::Down => {
                self.focus = match self.focus {
                    Focus::Back => Focus::Preset(0),
                    Focus::Preset(i) if i + 5 < n => Focus::Preset(i + 5),
                    Focus::Preset(_) => Focus::Reset,
                    Focus::Reset => Focus::Reset,
                };
                true
            }
            Key::Left => match self.focus {
                Focus::Preset(i) => {
                    let ni = if i == 0 { n - 1 } else { i - 1 };
                    self.focus = Focus::Preset(ni);
                    self.apply_rgb(gc::PRESETS[ni].1);
                    true
                }
                _ => false,
            },
            Key::Right => match self.focus {
                Focus::Preset(i) => {
                    let ni = (i + 1) % n;
                    self.focus = Focus::Preset(ni);
                    self.apply_rgb(gc::PRESETS[ni].1);
                    true
                }
                _ => false,
            },
            Key::Accept => match self.focus {
                Focus::Back => {
                    self.close();
                    true
                }
                Focus::Preset(i) => {
                    if let Some((_, rgb)) = gc::PRESETS.get(i) {
                        self.apply_rgb(*rgb);
                    }
                    true
                }
                Focus::Reset => {
                    gc::ui_reset();
                    let (h, s, v) = sw::rgb_to_hsv([0xFF, 0xD7, 0x00], 50.0);
                    self.hue = h;
                    self.sat = s;
                    self.val = v;
                    true
                }
            },
            Key::Reset => {
                gc::ui_reset();
                let (h, s, v) = sw::rgb_to_hsv([0xFF, 0xD7, 0x00], 50.0);
                self.hue = h;
                self.sat = s;
                self.val = v;
                true
            }
            _ => false,
        }
    }

    pub fn update(&mut self, area: Rect, mouse: Option<(f32, f32)>, mouse_down: bool, click: bool) -> bool {
        if !mouse_down {
            self.drag = None;
        }
        let l = lay(area);
        let Some((mx, my)) = mouse else {
            self.hover_preset = None;
            self.hover_back = false;
            self.hover_reset = false;
            return false;
        };

        self.hover_back = l.back.contains(mx, my);
        self.hover_reset = l.reset.contains(mx, my);
        self.hover_preset = l.swatch_rects.iter().position(|r| r.contains(mx, my));

        if click {
            if self.hover_back {
                self.close();
                return true;
            }
            if self.hover_reset {
                gc::ui_reset();
                let (h, s, v) = sw::rgb_to_hsv([0xFF, 0xD7, 0x00], 50.0);
                self.hue = h;
                self.sat = s;
                self.val = v;
                return true;
            }
            if let Some(i) = self.hover_preset {
                self.focus = Focus::Preset(i);
                self.apply_rgb(gc::PRESETS[i].1);
                return true;
            }
            if let Some(h) = l.wheel.ring_hue(mx, my, 8.0) {
                self.drag = Some(Drag::Ring);
                self.hue = h;
                self.apply_hsv();
                return true;
            }
            if l.wheel.square.contains(mx, my) {
                self.drag = Some(Drag::Square);
                let (s, v) = l.wheel.square_sv(mx, my);
                self.sat = s;
                self.val = v;
                self.apply_hsv();
                return true;
            }
        }

        if mouse_down {
            match self.drag {
                Some(Drag::Ring) => {
                    self.hue = sw::hue_at(mx - l.wheel.cx, my - l.wheel.cy);
                    self.apply_hsv();
                    return true;
                }
                Some(Drag::Square) => {
                    let (s, v) = l.wheel.square_sv(mx, my);
                    self.sat = s;
                    self.val = v;
                    self.apply_hsv();
                    return true;
                }
                None => {}
            }
        }

        false
    }

    pub fn draw(&self, g: &mut Gfx, area: Rect, pad: bool) {
        let active_rgb = gc::lock().rgb;
        let cur_rgb = active_rgb.unwrap_or_else(|| sw::hsv_to_rgb(self.hue, self.sat, self.val));
        let l = lay(area);

        g.rrect(area, RADIUS, SLATE);
        g.stroke(area, RADIUS, 1.0, STEEL);

        // Back button
        let back_hl = self.hover_back || (pad && self.focus == Focus::Back);
        g.rrect(l.back, 8.0, if back_hl { STEEL_HI } else { STEEL });
        g.stroke(l.back, 8.0, if back_hl { 2.0 } else { 1.0 }, if back_hl { CHAMPAGNE } else { STEEL_HI });
        g.text_in("< Back to Grills", l.back, 13.0, Weight::Semibold, IVORY, Align::Center);

        let hdr = if self.title.is_empty() {
            "Grillz Colour".to_string()
        } else {
            format!("{} — Colour", self.title)
        };
        g.text_in(&hdr, l.header, 16.0, Weight::Semibold, IVORY, Align::Left);

        // Villain Wear HSV spectrum colour wheel
        sw::draw_wheel(g, l.wheel, self.hue, self.sat, self.val, true, true, false);

        // Metallic / gem presets
        g.text_in(
            "METALLIC & GEM PRESETS",
            Rect::new(l.preview.x, l.swatch_rects[0].y - 22.0, l.preview.w, 18.0),
            11.0,
            Weight::Semibold,
            MIST_DIM,
            Align::Left,
        );
        for (i, (_, rgb)) in gc::PRESETS.iter().enumerate() {
            let r = l.swatch_rects[i];
            let sel = active_rgb == Some(*rgb);
            let hov = self.hover_preset == Some(i);
            let foc = pad && self.focus == Focus::Preset(i);
            sw::draw_swatch_chip(g, r, *rgb, sel, hov, foc, true);
        }

        // Live preview bar + preset name / hex readout
        g.rrect(l.preview, 8.0, SLATE_HI);
        g.stroke(l.preview, 8.0, 1.0, STEEL);
        let sw_r = Rect::new(l.preview.x + 8.0, l.preview.y + 7.0, 44.0, 28.0);
        g.rrect(sw_r, 6.0, sw::rgb_color(cur_rgb));
        g.stroke(sw_r, 6.0, 1.2, Color::rgba(0xFFFFFF, 70));
        let label = match active_rgb {
            Some(c) => {
                let pname = gc::PRESETS.iter().find(|(_, p)| *p == c).map(|(n, _)| *n);
                match pname {
                    Some(n) => format!("{n}  {}", sw::rgb_to_hex(c)),
                    None => format!("Custom  {}", sw::rgb_to_hex(c)),
                }
            }
            None => "Default Grillz Finish".to_string(),
        };
        g.text_in(
            &label,
            Rect::new(sw_r.right() + 12.0, l.preview.y, l.preview.w - 72.0, l.preview.h),
            14.0,
            Weight::Semibold,
            IVORY,
            Align::Left,
        );

        // Reset button
        let rst_hl = self.hover_reset || (pad && self.focus == Focus::Reset);
        g.rrect(l.reset, 8.0, if rst_hl { STEEL_HI } else { STEEL });
        g.stroke(l.reset, 8.0, if rst_hl { 2.0 } else { 1.0 }, if rst_hl { CHAMPAGNE } else { STEEL_HI });
        g.text_in("Reset to Default", l.reset, 13.0, Weight::Semibold, IVORY, Align::Center);
    }
}
