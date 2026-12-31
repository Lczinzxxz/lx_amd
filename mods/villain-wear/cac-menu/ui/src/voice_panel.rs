//! The Voice tab: switches Villain-Voice's active pack (`Default` or any pack in `voice_packs/`).
//! Reads/writes shared state in `cac_core::voice`; `voice_mod.rs` persists to the live-reloading INI.

use cac_core::voice;

use crate::app::Key;
use crate::canvas::Rect;
use crate::gfx::{Align, Gfx};
use crate::text::Weight;
use crate::theme::*;

const TOP_H: f32 = 54.0;
const ROW_H: f32 = 80.0;
const PILL_W: f32 = 128.0;

pub struct VoicePanel {
    scroll: f32,
    focus: usize,
    hover: Option<usize>,
}

impl Default for VoicePanel {
    fn default() -> Self {
        Self::new()
    }
}

impl VoicePanel {
    pub fn new() -> Self {
        Self { scroll: 0.0, focus: 0, hover: None }
    }

    pub fn at_top(&self) -> bool {
        self.focus == 0 && self.scroll <= 1.0
    }

    fn list_rect(view: Rect) -> Rect {
        Rect::new(view.x, view.y + TOP_H, view.w, (view.h - TOP_H).max(0.0))
    }

    fn row_rect(&self, view: Rect, idx: usize) -> Rect {
        let list = Self::list_rect(view);
        Rect::new(list.x + 12.0, list.y + 8.0 + idx as f32 * ROW_H - self.scroll, (list.w - 24.0).max(160.0), ROW_H - 10.0)
    }

    fn max_scroll(&self, view: Rect, count: usize) -> f32 {
        let list = Self::list_rect(view);
        let content = count as f32 * ROW_H + 16.0;
        (content - list.h).max(0.0)
    }

    fn keep_visible(&mut self, view: Rect, idx: usize, count: usize) {
        let list = Self::list_rect(view);
        let top = 8.0 + idx as f32 * ROW_H;
        let bot = top + ROW_H;
        if top < self.scroll {
            self.scroll = top;
        } else if bot > self.scroll + list.h {
            self.scroll = bot - list.h;
        }
        self.scroll = self.scroll.clamp(0.0, self.max_scroll(view, count));
    }

    pub fn key(&mut self, view: Rect, k: Key) -> bool {
        let (st, _) = voice::snapshot();
        if st.packs.is_empty() {
            return false;
        }
        let n = st.packs.len();
        self.focus = self.focus.min(n - 1);
        match k {
            Key::Up if self.focus > 0 => {
                self.focus -= 1;
                self.keep_visible(view, self.focus, n);
                true
            }
            Key::Down if self.focus + 1 < n => {
                self.focus += 1;
                self.keep_visible(view, self.focus, n);
                true
            }
            Key::Accept => {
                voice::request_pack(st.packs[self.focus].clone());
                true
            }
            _ => false,
        }
    }

    pub fn update(&mut self, view: Rect, mouse: Option<(f32, f32)>, click: bool, wheel: f32) -> bool {
        let (st, _) = voice::snapshot();
        let n = st.packs.len();
        let mut used = false;
        let list = Self::list_rect(view);
        if wheel != 0.0 && mouse.is_some_and(|(x, y)| view.contains(x, y)) {
            self.scroll = (self.scroll + wheel * 96.0).clamp(0.0, self.max_scroll(view, n));
            used = true;
        }
        let mut hit = None;
        if let Some((mx, my)) = mouse {
            if list.contains(mx, my) {
                for i in 0..n {
                    if self.row_rect(view, i).contains(mx, my) {
                        hit = Some(i);
                        break;
                    }
                }
            }
        }
        if hit != self.hover {
            self.hover = hit;
            used = true;
        }
        if click {
            if let Some(i) = hit {
                self.focus = i;
                voice::request_pack(st.packs[i].clone());
                return true;
            }
        }
        used
    }

    pub fn draw(&self, g: &mut Gfx, view: Rect, pad: bool) {
        let (st, _) = voice::snapshot();
        g.clip(view);
        let top = Rect::new(view.x + 12.0, view.y + 8.0, (view.w - 24.0).max(160.0), TOP_H - 12.0);
        let info = if st.status.is_empty() {
            "Pick Default to restore original game voices, or choose a voice pack.".to_string()
        } else {
            st.status.clone()
        };
        g.text_in(&info, top, T_CAPTION, Weight::Regular, MIST_DIM, Align::Left);

        let list = Self::list_rect(view);
        g.clip(list);
        for (i, id) in st.packs.iter().enumerate() {
            let r = self.row_rect(view, i);
            if r.bottom() < list.y || r.y > list.bottom() {
                continue;
            }
            let active = id.eq_ignore_ascii_case(&st.active);
            let hovered = self.hover == Some(i);
            let fill = if active {
                STEEL_HI
            } else if hovered {
                STEEL
            } else {
                GRAPHITE
            };
            g.rrect(r, RADIUS, fill);
            if active {
                g.stroke(r, RADIUS, 2.0, CHAMPAGNE);
            }
            let label = voice::display_label(id);
            let sub = if id.eq_ignore_ascii_case("default") {
                "No voice replacement (passthrough)"
            } else {
                id.as_str()
            };
            let text_w = (r.w - PILL_W - 36.0).max(80.0);
            g.text_in(&label, Rect::new(r.x + 18.0, r.y + 8.0, text_w, 34.0), T_BODY, Weight::Semibold, if active { CHAMPAGNE } else { IVORY }, Align::Left);
            g.text_in(sub, Rect::new(r.x + 18.0, r.y + 40.0, text_w, 26.0), T_CAPTION, Weight::Regular, MIST_DIM, Align::Left);

            let pill = Rect::new(r.right() - 16.0 - PILL_W, r.y + (r.h - 34.0) * 0.5, PILL_W, 34.0);
            g.rrect(pill, 17.0, if active { CHAMPAGNE } else { STEEL });
            g.text_in(
                if active { "ACTIVE" } else { "Select" },
                pill,
                T_CAPTION,
                Weight::Semibold,
                if active { GRAPHITE } else { MIST },
                Align::Center,
            );

            if pad && i == self.focus {
                g.stroke(r.inset(-3.0), RADIUS + 3.0, 3.0, CHAMPAGNE_HI);
            }
        }
        g.unclip();
        g.unclip();
    }
}
