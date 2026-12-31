//! The Garment Studio page (`garment_studio = on`, see `garment_studio_logic` in the DLL): the model files the
//! player put in `villain-wear-garments/sources/`, the wardrobe item the garment is based on (the card last chosen
//! in the wardrobe), a Make button, and the job's progress, result or error. A widget over `cac_core::garment_studio`
//! shared state; the DLL owns the job. One column that scrolls as a whole, so every control is reachable at any size.

use cac_core::garment_studio::{self as gs, Base, Panel};
use cac_core::Gender;

use crate::app::Key;
use crate::canvas::Rect;
use crate::gfx::{Align, Gfx};
use crate::text::Weight;
use crate::theme::*;

const ROW_H: f32 = 56.0;
const GAP: f32 = 14.0;
const INTRO_H: f32 = 64.0;
const BASE_H: f32 = 96.0;
const LINE_H: f32 = 84.0;
const BTN_H: f32 = 60.0;
const BTN_W: f32 = 300.0;

pub const INTRO: &str = "Pick a model file: it is fitted to the character's body as a new garment.";

/// Every rect of the column for `rows` source files, relative to the scroll at 0.
pub struct Layout {
    pub intro: Rect,
    pub base: Rect,
    pub rows: Vec<Rect>,
    pub empty: Rect,
    pub line: Rect,
    pub make: Rect,
    /// The list of made garments: a heading and, per garment, its row with the Wear and Remove buttons.
    pub made_head: Rect,
    pub made: Vec<MadeRow>,
    pub content_h: f32,
}

/// One made garment's row and its two buttons.
#[derive(Clone, Copy)]
pub struct MadeRow {
    pub row: Rect,
    pub wear: Rect,
    pub remove: Rect,
}

const MADE_BTN_W: f32 = 150.0;

pub fn layout(view: Rect, rows: usize, made: usize) -> Layout {
    let (x, w) = (view.x + PAD, view.w - 2.0 * PAD - 16.0);
    let mut y = view.y + 8.0;
    let intro = Rect::new(x, y, w, INTRO_H);
    y += INTRO_H + GAP;
    let base = Rect::new(x, y, w, BASE_H);
    y += BASE_H + GAP;
    let mut rects = Vec::new();
    for _ in 0..rows {
        rects.push(Rect::new(x, y, w, ROW_H - 6.0));
        y += ROW_H;
    }
    let empty = Rect::new(x, y, w, if rows == 0 { 64.0 } else { 0.0 });
    if rows == 0 {
        y += 64.0;
    }
    y += GAP;
    let line = Rect::new(x, y, w, LINE_H);
    y += LINE_H + GAP;
    let make = Rect::new(x, y, BTN_W.min(w), BTN_H);
    y += BTN_H + GAP;
    let made_head = Rect::new(x, y, w, if made == 0 { 0.0 } else { 40.0 });
    if made > 0 {
        y += 40.0;
    }
    let mut list = Vec::new();
    for _ in 0..made {
        let row = Rect::new(x, y, w, ROW_H - 6.0);
        let remove = Rect::new(row.right() - MADE_BTN_W - 6.0, row.y + 6.0, MADE_BTN_W, row.h - 12.0);
        let wear = Rect::new(remove.x - MADE_BTN_W - 8.0, row.y + 6.0, MADE_BTN_W, row.h - 12.0);
        list.push(MadeRow { row, wear, remove });
        y += ROW_H;
    }
    y += PAD;
    Layout { intro, base, rows: rects, empty, line, make, made_head, made: list, content_h: y - view.y }
}

#[derive(Default)]
pub struct GarmentPanel {
    pub p: Panel,
    /// 0..rows: a file; rows: the Make button; then Wear and Remove of each made garment in turn.
    pub focus: usize,
}

/// What a host needs to draw and act: the wardrobe item and the character on screen.
pub struct Ctx<'a> {
    pub base: Option<&'a Base>,
    pub body: Gender,
}

impl GarmentPanel {
    pub fn new() -> GarmentPanel {
        GarmentPanel::default()
    }

    fn clamp(&mut self, view: Rect, rows: usize, made: usize) {
        let max = (layout(view, rows, made).content_h - view.h).max(0.0);
        self.p.scroll = self.p.scroll.clamp(0.0, max);
    }

    fn shifted(&self, r: Rect) -> Rect {
        Rect::new(r.x, r.y - self.p.scroll, r.w, r.h)
    }

    fn make(&mut self, ctx: &Ctx) {
        let mut s = gs::lock();
        let _ = self.p.start(&mut s, ctx.base, ctx.body);
    }

    /// Wear (`focus` = n + 1 + 2i) or Remove (n + 2 + 2i) of made garment i.
    fn act(&mut self, focus: usize, n: usize) {
        let k = focus - n - 1;
        let mut s = gs::lock();
        if k % 2 == 0 {
            let _ = self.p.wear(&mut s, k / 2);
        } else {
            let _ = self.p.remove(&mut s, k / 2);
        }
    }

    /// Pointer, design coordinates. True when used here.
    pub fn update(&mut self, view: Rect, mouse: Option<(f32, f32)>, click: bool, wheel: f32, ctx: &Ctx) -> bool {
        let (n, nm) = {
            let s = gs::lock();
            self.p.settle(&s);
            (s.sources.len(), s.made.len())
        };
        let inside = mouse.is_some_and(|(x, y)| view.contains(x, y));
        let mut used = false;
        if wheel != 0.0 && inside {
            self.p.scroll += wheel * 120.0;
            used = true;
        }
        self.clamp(view, n, nm);
        let (Some((mx, my)), true, true) = (mouse, click, inside) else { return used };
        let l = layout(view, n, nm);
        for (i, r) in l.rows.iter().enumerate() {
            if self.shifted(*r).contains(mx, my) {
                self.focus = i;
                let s = gs::lock();
                self.p.pick(&s, i);
                return true;
            }
        }
        if self.shifted(l.make).contains(mx, my) {
            self.focus = n;
            self.make(ctx);
        }
        for (i, m) in l.made.iter().enumerate() {
            if self.shifted(m.wear).contains(mx, my) {
                self.focus = n + 1 + 2 * i;
                self.act(self.focus, n);
            } else if self.shifted(m.remove).contains(mx, my) {
                self.focus = n + 2 + 2 * i;
                self.act(self.focus, n);
            }
        }
        true
    }

    /// Pad / keyboard: Up / Down walk the files then Make, A picks or makes. True when used here.
    pub fn key(&mut self, view: Rect, k: Key, ctx: &Ctx) -> bool {
        let (n, nm) = {
            let s = gs::lock();
            self.p.settle(&s);
            (s.sources.len(), s.made.len())
        };
        let last = n + 2 * nm;
        self.focus = self.focus.min(last);
        match k {
            Key::Up => self.focus = self.focus.saturating_sub(1),
            Key::Down => self.focus = (self.focus + 1).min(last),
            Key::Accept if self.focus < n => {
                let s = gs::lock();
                self.p.pick(&s, self.focus);
            }
            Key::Accept if self.focus == n => self.make(ctx),
            Key::Accept => self.act(self.focus, n),
            _ => return false,
        }
        let l = layout(view, n, nm);
        let r = if self.focus < n {
            l.rows[self.focus]
        } else if self.focus == n {
            l.make
        } else {
            let k = self.focus - n - 1;
            if k % 2 == 0 { l.made[k / 2].wear } else { l.made[k / 2].remove }
        };
        let r = self.shifted(r);
        if r.y < view.y {
            self.p.scroll -= view.y - r.y;
        } else if r.bottom() > view.bottom() {
            self.p.scroll += r.bottom() - view.bottom();
        }
        self.clamp(view, n, nm);
        true
    }

    pub fn draw(&self, g: &mut Gfx, view: Rect, pad: bool, ctx: &Ctx) {
        let s = gs::lock();
        let n = s.sources.len();
        let l = layout(view, n, s.made.len());
        g.clip(view);
        g.paragraph(INTRO, self.shifted(l.intro), T_BODY - 2.0, Weight::Regular, MIST_DIM, 2);
        let b = self.shifted(l.base);
        g.rrect(b, RADIUS, SLATE_HI);
        let head = match ctx.base {
            Some(b) => format!("Based on: {} ({})", b.name, b.category),
            None => "No wardrobe item chosen".to_string(),
        };
        g.text_in(&head, Rect::new(b.x + 18.0, b.y + 8.0, b.w - 36.0, 36.0), T_BODY, Weight::Semibold, IVORY, Align::Left);
        g.paragraph(
            "The garment is made for the same kind of clothing as this item; choose another item in the wardrobe to change it.",
            Rect::new(b.x + 18.0, b.y + 46.0, b.w - 36.0, 44.0),
            T_CAPTION,
            Weight::Regular,
            MIST_DIM,
            2,
        );
        for (i, r) in l.rows.iter().enumerate() {
            let rr = self.shifted(*r);
            let on = self.p.sel == Some(i);
            g.rrect(rr, RADIUS, if on { STEEL_HI } else { SLATE_HI });
            let fg = if on { CHAMPAGNE_HI } else { MIST };
            g.text_in(&s.sources[i], Rect::new(rr.x + 18.0, rr.y, rr.w - 36.0, rr.h), T_BODY, Weight::Regular, fg, Align::Left);
            if pad && self.focus == i {
                g.stroke(rr.inset(-3.0), RADIUS + 3.0, 3.0, CHAMPAGNE_HI);
            }
        }
        if n == 0 {
            g.paragraph(gs::Why::NoSources.text(), self.shifted(l.empty), T_BODY - 2.0, Weight::Regular, WARNING, 2);
        }
        let (text, bad) = self.p.line(&s, ctx.base, ctx.body);
        g.paragraph(&text, self.shifted(l.line), T_BODY - 2.0, Weight::Regular, if bad { DANGER } else { MIST_DIM }, 3);
        let can = self.p.request(&s, ctx.base, ctx.body).is_ok();
        let m = self.shifted(l.make);
        g.rrect(m, RADIUS, if can { STEEL_HI } else { SLATE_HI });
        g.text_in("Make garment", m, T_BODY, Weight::Semibold, if can { IVORY } else { MIST_DIM }, Align::Center);
        if pad && self.focus == n {
            g.stroke(m.inset(-3.0), RADIUS + 3.0, 3.0, CHAMPAGNE_HI);
        }
        if !s.made.is_empty() {
            g.text_in("Your garments", self.shifted(l.made_head), T_BODY, Weight::Semibold, IVORY, Align::Left);
        }
        for (i, (m, r)) in s.made.iter().zip(&l.made).enumerate() {
            let rr = self.shifted(r.row);
            g.rrect(rr, RADIUS, SLATE_HI);
            let name = Rect::new(rr.x + 18.0, rr.y, (self.shifted(r.wear).x - rr.x - 30.0).max(0.0), rr.h);
            g.text_in(&m.label, name, T_BODY, Weight::Regular, if m.live { MIST } else { MIST_DIM }, Align::Left);
            for (k, (rect, label, on)) in [(r.wear, "Wear", m.live), (r.remove, "Remove", !gs::Panel::busy(&s))].into_iter().enumerate() {
                let b = self.shifted(rect);
                g.rrect(b, RADIUS, if on { STEEL_HI } else { SLATE });
                g.text_in(label, b, T_BODY - 2.0, Weight::Semibold, if on { IVORY } else { MIST_DIM }, Align::Center);
                if pad && self.focus == n + 1 + 2 * i + k {
                    g.stroke(b.inset(-3.0), RADIUS + 3.0, 3.0, CHAMPAGNE_HI);
                }
            }
        }
        g.unclip();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> Rect {
        Rect::new(0.0, 0.0, 900.0, 600.0)
    }

    #[test]
    fn made_garments_get_a_row_with_wear_and_remove_inside_it() {
        let none = layout(view(), 1, 0);
        assert!(none.made.is_empty() && none.made_head.h == 0.0);
        let l = layout(view(), 1, 2);
        assert_eq!(l.made.len(), 2);
        assert!(l.content_h > none.content_h && l.made[0].row.y > l.make.bottom());
        for m in &l.made {
            assert!(m.wear.right() <= m.remove.x && m.remove.right() <= m.row.right() && m.wear.x > m.row.x);
            assert!(m.wear.y >= m.row.y && m.wear.bottom() <= m.row.bottom());
        }
        assert!(l.made[1].row.y >= l.made[0].row.bottom(), "rows do not overlap");
    }

    #[test]
    fn the_buttons_leave_the_requests_for_the_dll() {
        let ctx = Ctx { base: None, body: Gender::Male };
        let mut p = GarmentPanel::new();
        {
            let mut s = gs::lock();
            *s = gs::Shared::default();
            s.made = vec![gs::Made { kit: "gaaa".into(), label: "A".into(), id: Some(0xFFFB_5001), live: true }];
        }
        let l = layout(view(), 0, 1);
        let at = |r: Rect| Some((r.x + 2.0, r.y + 2.0));
        p.update(view(), at(l.made[0].wear), true, 0.0, &ctx);
        assert_eq!(gs::lock().wear, Some(0xFFFB_5001));
        p.update(view(), at(l.made[0].remove), true, 0.0, &ctx);
        assert_eq!(gs::lock().remove.as_deref(), Some("gaaa"));
        *gs::lock() = gs::Shared::default();
    }
}
