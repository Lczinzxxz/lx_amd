//! The Animations tab (findings/CN-animations-and-wheel.md). A widget over `cac_core::anims` shared state: the DLL
//! installs the list (a local file beside it), plays what the tab wants on the PREVIEW COPY (never the player) and
//! reports back. Nothing here touches the game.
//!
//! Layout: a status line with Stop, a category selector (`<  Dances  >`), the entries of the category (club sets first)
//! with a favourite star each. Extra entries only under the extra category and only when unlocked.
//! Pointer: click an entry to play it (again to stop), the star to keep it as a favourite, the arrows to change
//! category; the wheel scrolls. Pad / keyboard (`key`): Up / Down pick an entry, Left / Right change category, A plays
//! or stops, Y (Redo key) favourite, X (Undo key) stop, B stops first when something plays.
//! The "Explore" category (game dictionaries by number) waits for a dictionary list: none exists in findings/CN-anims.

use std::sync::Arc;

use cac_core::anims::{self, Entry, FavKey, Host, Status};

use crate::app::Key;
use crate::canvas::{Color, Rect};
use crate::gfx::{Align, Gfx};
use crate::text::Weight;
use crate::theme::*;

const TOP_H: f32 = 76.0;
const CAT_H: f32 = 64.0;
const ROW_H: f32 = 60.0;
const STAR_W: f32 = 64.0;
const ARROW_W: f32 = 64.0;

/// What the tab needs of the shared state, copied once per use.
#[derive(Clone, Debug, Default)]
pub struct Snap {
    pub entries: Arc<Vec<Entry>>,
    pub favs: Vec<FavKey>,
    pub extra: bool,
    pub want: Option<usize>,
    pub host: Host,
    pub status: Status,
    pub note: String,
}

impl Snap {
    pub fn now() -> Snap {
        let s = anims::lock();
        Snap { entries: s.entries.clone(), favs: s.favs.clone(), extra: s.extra, want: s.want, host: s.host, status: s.status.clone(), note: s.list_note.clone() }
    }
    pub fn categories(&self) -> Vec<String> {
        anims::categories(&self.entries, self.extra)
    }
    pub fn rows(&self, cat: &str) -> Vec<usize> {
        anims::entries_in(&self.entries, cat, self.extra, &self.favs)
    }
}

/// What a key or click asks of the shared state (applied by `apply`; tests read it instead).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Play(usize),
    Stop,
    Favourite(usize),
}

#[derive(Default)]
pub struct AnimsPanel {
    cat: usize,
    focus: usize,
    scroll: f32,
}

pub fn apply(a: Act) {
    match a {
        Act::Play(i) => anims::ui_want(Some(i)),
        Act::Stop => anims::ui_want(None),
        Act::Favourite(i) => {
            anims::ui_toggle_favourite(i);
        }
    }
}

/// Something plays (or loads) on the copy: B stops it first.
pub fn playing() -> bool {
    anims::lock().want.is_some()
}

impl AnimsPanel {
    pub fn new() -> AnimsPanel {
        AnimsPanel::default()
    }

    fn cat_name(&self, s: &Snap) -> String {
        let c = s.categories();
        c.get(self.cat.min(c.len().saturating_sub(1))).cloned().unwrap_or_default()
    }

    fn list_top(view: Rect) -> f32 {
        view.y + TOP_H + CAT_H + 8.0
    }

    fn content_h(n: usize) -> f32 {
        n as f32 * ROW_H + 20.0
    }

    fn clamp_scroll(&mut self, view: Rect, n: usize) {
        let vis = view.bottom() - Self::list_top(view);
        self.scroll = self.scroll.clamp(0.0, (Self::content_h(n) - vis).max(0.0));
    }

    fn stop_button(view: Rect) -> Rect {
        Rect::new(view.right() - PAD - 16.0 - 150.0, view.y + 14.0, 150.0, 48.0)
    }

    fn cat_rect(view: Rect) -> Rect {
        Rect::new(view.x + PAD, view.y + TOP_H, view.w - 2.0 * PAD - 16.0, CAT_H - 8.0)
    }

    fn row_rect(&self, view: Rect, k: usize) -> Rect {
        Rect::new(view.x + PAD, Self::list_top(view) + k as f32 * ROW_H - self.scroll, view.w - 2.0 * PAD - 16.0, ROW_H - 6.0)
    }

    fn star_rect(r: Rect) -> Rect {
        Rect::new(r.right() - STAR_W, r.y, STAR_W, r.h)
    }

    fn step_cat(&mut self, s: &Snap, d: i32) {
        let n = s.categories().len().max(1) as i32;
        self.cat = (self.cat as i32 + d).rem_euclid(n) as usize;
        self.focus = 0;
        self.scroll = 0.0;
    }

    /// Pad / keyboard. `Some(act)` to apply; the bool: the key was used here.
    pub fn key_on(&mut self, s: &Snap, view: Rect, k: Key) -> (bool, Option<Act>) {
        let rows = s.rows(&self.cat_name(s));
        self.focus = self.focus.min(rows.len().saturating_sub(1));
        let sel = rows.get(self.focus).copied();
        let act = match k {
            Key::Up => {
                self.focus = self.focus.saturating_sub(1);
                None
            }
            Key::Down => {
                self.focus = (self.focus + 1).min(rows.len().saturating_sub(1));
                None
            }
            Key::Left | Key::CatPrev => {
                self.step_cat(s, -1);
                None
            }
            Key::Right | Key::CatNext => {
                self.step_cat(s, 1);
                None
            }
            Key::Accept => sel.map(|i| if s.want == Some(i) { Act::Stop } else { Act::Play(i) }),
            Key::Redo => sel.map(Act::Favourite),
            Key::Undo => Some(Act::Stop),
            Key::Back if s.want.is_some() => Some(Act::Stop),
            _ => return (false, None),
        };
        self.scroll_to_focus(view, rows.len());
        (true, act)
    }

    pub fn key(&mut self, view: Rect, k: Key) -> bool {
        let s = Snap::now();
        let (used, act) = self.key_on(&s, view, k);
        if let Some(a) = act {
            apply(a);
        }
        used
    }

    fn scroll_to_focus(&mut self, view: Rect, n: usize) {
        let r = self.row_rect(view, self.focus);
        let top = Self::list_top(view);
        if r.y < top {
            self.scroll -= top - r.y;
        } else if r.bottom() > view.bottom() - 10.0 {
            self.scroll += r.bottom() - view.bottom() + 10.0;
        }
        self.clamp_scroll(view, n);
    }

    /// Pointer, design coordinates. True when used here.
    pub fn pointer_on(&mut self, s: &Snap, view: Rect, mouse: Option<(f32, f32)>, click: bool, wheel: f32) -> (bool, Option<Act>) {
        let inside = mouse.is_some_and(|(x, y)| view.contains(x, y));
        let rows = s.rows(&self.cat_name(s));
        let mut used = false;
        if wheel != 0.0 && inside {
            self.scroll += wheel * 120.0;
            used = true;
        }
        self.clamp_scroll(view, rows.len());
        let (Some((mx, my)), true, true) = (mouse, click, inside) else { return (used, None) };
        if Self::stop_button(view).contains(mx, my) {
            return (true, Some(Act::Stop));
        }
        let cr = Self::cat_rect(view);
        if cr.contains(mx, my) {
            self.step_cat(s, if mx < cr.x + ARROW_W { -1 } else { 1 });
            return (true, None);
        }
        if my < Self::list_top(view) {
            return (true, None);
        }
        for (k, &i) in rows.iter().enumerate() {
            let r = self.row_rect(view, k);
            if r.contains(mx, my) {
                self.focus = k;
                if Self::star_rect(r).contains(mx, my) {
                    return (true, Some(Act::Favourite(i)));
                }
                return (true, Some(if s.want == Some(i) { Act::Stop } else { Act::Play(i) }));
            }
        }
        (true, None)
    }

    pub fn update(&mut self, view: Rect, mouse: Option<(f32, f32)>, click: bool, wheel: f32) -> bool {
        let s = Snap::now();
        let (used, act) = self.pointer_on(&s, view, mouse, click, wheel);
        if let Some(a) = act {
            apply(a);
        }
        used
    }

    fn status_line(s: &Snap) -> (String, Color) {
        if s.entries.is_empty() {
            return (if s.note.is_empty() { "No animation list loaded.".into() } else { s.note.clone() }, WARNING);
        }
        match s.host {
            Host::Off => return ("Animations need the preview copy (preview_copy = on) and VISE.".into(), WARNING),
            Host::Waiting if s.want.is_some() => return ("Waiting for the preview copy to stand.".into(), MIST_DIM),
            _ => {}
        }
        let name = s.want.and_then(|i| s.entries.get(i)).map(|e| e.name.clone());
        match (&s.status, name) {
            (_, None) => ("Pick an animation: it plays on the preview character.".into(), MIST_DIM),
            (Status::Failed(why), Some(n)) => (format!("{n}: {why}"), DANGER),
            (Status::Playing, Some(n)) => (format!("Playing: {n}"), SUCCESS),
            (Status::Unconfirmed, Some(n)) => (format!("Playing (not confirmed by the game): {n}"), WARNING),
            (_, Some(n)) => (format!("Loading: {n}"), MIST),
        }
    }

    /// `pad`: the pad / keyboard is the active device, so the focus ring shows.
    pub fn draw(&self, g: &mut Gfx, view: Rect, pad: bool) {
        let s = Snap::now();
        let cats = s.categories();
        let cat = self.cat_name(&s);
        let rows = s.rows(&cat);
        g.clip(view);
        let (line, col) = Self::status_line(&s);
        let sb = Self::stop_button(view);
        g.text_in(&line, Rect::new(view.x + PAD, view.y + 8.0, sb.x - view.x - PAD - 12.0, 60.0), T_BODY - 2.0, Weight::Regular, col, Align::Left);
        g.rrect(sb, RADIUS, STEEL_HI);
        g.text_in("Stop", sb, T_BODY, Weight::Semibold, if s.want.is_some() { IVORY } else { MIST_DIM }, Align::Center);
        // category selector
        let cr = Self::cat_rect(view);
        g.rrect(cr, RADIUS, STEEL);
        let (l, r) = (Rect::new(cr.x, cr.y, ARROW_W, cr.h), Rect::new(cr.right() - ARROW_W, cr.y, ARROW_W, cr.h));
        g.text_in("<", l, T_SECTION, Weight::Semibold, CHAMPAGNE, Align::Center);
        g.text_in(">", r, T_SECTION, Weight::Semibold, CHAMPAGNE, Align::Center);
        let label = if cats.is_empty() { String::new() } else { format!("{cat}  ({})   {} / {}", rows.len(), self.cat.min(cats.len() - 1) + 1, cats.len()) };
        g.text_in(&label, Rect::new(l.right(), cr.y, cr.w - 2.0 * ARROW_W, cr.h), T_BODY, Weight::Semibold, IVORY, Align::Center);
        // entries
        let top = Self::list_top(view);
        g.clip(Rect::new(view.x, top, view.w, view.bottom() - top));
        if rows.is_empty() && !s.entries.is_empty() {
            let msg = if cat == anims::FAVOURITES { "No favourites yet: press the star of an animation (Y on the pad)." } else { "Nothing here." };
            g.text(msg, view.x + PAD, top + 24.0, T_BODY - 2.0, Weight::Regular, MIST_DIM);
        }
        for (k, &i) in rows.iter().enumerate() {
            let rr = self.row_rect(view, k);
            if rr.bottom() < top || rr.y > view.bottom() {
                continue;
            }
            let e = &s.entries[i];
            let on = s.want == Some(i);
            g.rrect(rr, RADIUS, if on { STEEL_HI } else { SLATE_HI });
            let fg = if on { CHAMPAGNE_HI } else { MIST };
            g.text_in(&e.name, Rect::new(rr.x + 18.0, rr.y, rr.w - STAR_W - 140.0, rr.h), T_BODY, Weight::Regular, fg, Align::Left);
            let tag = match (e.looped, e.upper) {
                (true, true) => "loop, upper",
                (true, false) => "loop",
                (false, true) => "once, upper",
                (false, false) => "once",
            };
            g.text_in(tag, Rect::new(rr.right() - STAR_W - 130.0, rr.y, 120.0, rr.h), T_CAPTION, Weight::Regular, MIST_DIM, Align::Right);
            let st = Self::star_rect(rr);
            draw_star(g, st.x + st.w / 2.0, st.y + st.h / 2.0, 14.0, anims::is_favourite(&s.favs, e));
            if pad && k == self.focus {
                g.stroke(rr.inset(-3.0), RADIUS + 3.0, 3.0, CHAMPAGNE_HI);
            }
        }
        g.unclip();
        g.unclip();
        // scroll indicator
        let vis = view.bottom() - top;
        let total = Self::content_h(rows.len());
        if total > vis + 0.5 {
            let track = Rect::new(view.right() - 12.0, top + 8.0, 4.0, vis - 16.0);
            g.rrect(track, 2.0, STEEL.faded(0.5));
            let th = (vis / total * track.h).max(36.0);
            let ty = track.y + (self.scroll / (total - vis)).clamp(0.0, 1.0) * (track.h - th);
            g.rrect(Rect::new(track.x, ty, 4.0, th), 2.0, MIST_DIM);
        }
    }
}

pub(crate) fn draw_star(g: &mut Gfx, cx: f32, cy: f32, r: f32, on: bool) {
    let pts: Vec<(f32, f32)> = (0..10)
        .map(|k| {
            let a = -std::f32::consts::FRAC_PI_2 + k as f32 * std::f32::consts::PI / 5.0;
            let rad = if k % 2 == 0 { r } else { r * 0.45 };
            (cx + rad * a.cos(), cy + rad * a.sin())
        })
        .collect();
    if on {
        g.poly(&pts, CHAMPAGNE);
    } else {
        for k in 0..pts.len() {
            let (a, b) = (pts[k], pts[(k + 1) % pts.len()]);
            g.line(a.0, a.1, b.0, b.1, 2.0, MIST_DIM);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap() -> Snap {
        let tsv = "category\tname\tdict_hash\tclip_hash\tlooped\tupper_body\tgroup\n\
Smoke & Drink\tSmoke\t0x11\t0x22\tTrue\tTrue\t\n\
Dances\tRock\t0x33\t0x44\tTrue\tFalse\t\n\
Dances\tHip-Hop\t0x55\t0x44\tTrue\tFalse\tclub\n\
Strip & Pole\tPole\t0x66\t0x77\tTrue\tFalse\tadult-tab\n";
        let (e, _) = anims::parse_tsv(tsv);
        Snap { entries: Arc::new(e), host: Host::Ready, ..Snap::default() }
    }

    fn view() -> Rect {
        Rect::new(0.0, 0.0, 700.0, 900.0)
    }

    #[test]
    fn pad_plays_stops_favourites_and_changes_category() {
        let mut p = AnimsPanel::new();
        let mut s = snap();
        assert_eq!(p.cat_name(&s), "Dances");
        // club first: Hip-Hop (2), then Rock (1)
        assert_eq!(p.key_on(&s, view(), Key::Accept), (true, Some(Act::Play(2))));
        assert_eq!(p.key_on(&s, view(), Key::Down), (true, None));
        assert_eq!(p.key_on(&s, view(), Key::Accept), (true, Some(Act::Play(1))));
        s.want = Some(1);
        assert_eq!(p.key_on(&s, view(), Key::Accept), (true, Some(Act::Stop)), "A on the playing one stops it");
        assert_eq!(p.key_on(&s, view(), Key::Back), (true, Some(Act::Stop)));
        assert_eq!(p.key_on(&s, view(), Key::Redo), (true, Some(Act::Favourite(1))));
        s.want = None;
        assert_eq!(p.key_on(&s, view(), Key::Back), (false, None), "B goes on to the app when nothing plays");
        p.key_on(&s, view(), Key::Right);
        assert_eq!(p.cat_name(&s), anims::FAVOURITES);
        p.key_on(&s, view(), Key::Right);
        assert_eq!(p.cat_name(&s), "Smoke & Drink");
        p.key_on(&s, view(), Key::Right);
        assert_eq!(p.cat_name(&s), "Dances", "wraps; the extra category is hidden while extra is off");
        s.extra = true;
        p.key_on(&s, view(), Key::Left);
        assert_eq!(p.cat_name(&s), anims::extra_category_label());
        assert_eq!(p.key_on(&s, view(), Key::Accept), (true, Some(Act::Play(3))));
    }

    #[test]
    fn mouse_rows_star_arrows_and_stop() {
        let mut p = AnimsPanel::new();
        let s = snap();
        let v = view();
        let r0 = p.row_rect(v, 0);
        assert_eq!(p.pointer_on(&s, v, Some((r0.x + 40.0, r0.y + 10.0)), true, 0.0), (true, Some(Act::Play(2))));
        let st = AnimsPanel::star_rect(p.row_rect(v, 1));
        assert_eq!(p.pointer_on(&s, v, Some((st.x + 10.0, st.y + 10.0)), true, 0.0), (true, Some(Act::Favourite(1))));
        let sb = AnimsPanel::stop_button(v);
        assert_eq!(p.pointer_on(&s, v, Some((sb.x + 5.0, sb.y + 5.0)), true, 0.0), (true, Some(Act::Stop)));
        let cr = AnimsPanel::cat_rect(v);
        p.pointer_on(&s, v, Some((cr.right() - 5.0, cr.y + 5.0)), true, 0.0);
        assert_eq!(p.cat_name(&s), anims::FAVOURITES);
        p.pointer_on(&s, v, Some((cr.x + 5.0, cr.y + 5.0)), true, 0.0);
        assert_eq!(p.cat_name(&s), "Dances");
        // outside: nothing
        assert_eq!(p.pointer_on(&s, v, Some((v.right() + 50.0, 10.0)), true, 0.0), (false, None));
    }

    #[test]
    fn status_line_says_why() {
        let mut s = snap();
        s.host = Host::Off;
        assert!(AnimsPanel::status_line(&s).0.contains("preview_copy"));
        s.host = Host::Ready;
        s.want = Some(2);
        s.status = Status::Playing;
        assert_eq!(AnimsPanel::status_line(&s).0, "Playing: Hip-Hop");
        let e = Snap { note: "No animation list".into(), ..Snap::default() };
        assert!(AnimsPanel::status_line(&e).0.contains("No animation list"));
    }
}
