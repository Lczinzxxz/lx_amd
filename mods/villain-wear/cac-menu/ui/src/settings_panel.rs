//! The Settings tab (owner 12-11): the options of `cac_core::menu_settings`, one row each, a toggle or a stepped
//! value with - / + buttons. Changes apply at once (the DLL reads the shared values every scan) and are written to
//! villain-wear-settings.txt beside the DLL by the DLL. Generic: every entry of `menu_settings::DEFS` gets a row.
//!
//! Pointer: click a toggle row (or its switch) to flip it, - / + to step a value; the wheel scrolls. Pad / keyboard
//! (`key`): Up / Down pick a row, Left / Right step (a toggle flips), A flips a toggle.

use cac_core::hotkey_cfg::{self, Action};
use cac_core::menu_settings::{self as ms, Kind, Values, DEFS};

use crate::app::Key;
use crate::canvas::Rect;
use crate::gfx::{Align, Gfx};
use crate::text::Weight;
use crate::theme::*;

const TOP_H: f32 = 64.0;
const ROW_H: f32 = 92.0;
const BTN_W: f32 = 64.0;
const VAL_W: f32 = 110.0;
const SWITCH_W: f32 = 96.0;
const KEY_W: f32 = 190.0;
/// The height of one option row (the Character tab lays its rows out with it).
pub const OPTION_H: f32 = ROW_H - 10.0;

/// What a key or click asks of the shared values (applied by `apply`; tests read it instead).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// Option index, steps (a toggle flips whatever the sign).
    Step(usize, i32),
    /// Wait for this action's new key.
    Rebind(Action),
}

pub fn apply(a: Act) {
    match a {
        Act::Step(i, d) => {
            ms::ui_step(i, d);
        }
        Act::Rebind(a) => {
            hotkey_cfg::with_live(|l| l.begin(a));
        }
    }
}

/// The furry options (aggro of people, police and wildlife, with their radii) sit in their own section, closed until
/// clicked (owner 12-12: "Not all users will care about them, and even those that do should need to check what they
/// are").
const FUR_LABEL: &str = "Furry Settings";
const FUR_HELP: &str = "How people, police and wildlife react when they see you in fur";

const RANDOM_LABEL: &str = "Random Look Rules";
const RANDOM_HELP: &str = "For each group: random, always keep or never change what the Random look button does";

const KEYS_LABEL: &str = "Keys";
const KEYS_HELP: &str = "Choose the keyboard keys";
const HOST_HELP: &str = "Change it in the Hotkey Editor";
const CAPTURE_HELP: &str = "Esc cancels, Backspace restores the default";

fn shown_keys() -> &'static [Action] {
    hotkey_cfg::with_live(|_| &Action::ALL[..]).unwrap_or(&[])
}

fn is_fur(i: usize) -> bool {
    (ms::NPC..=ms::WILDLIFE_RADIUS).contains(&i) || i == ms::FUR_ANGER
}

fn is_random(i: usize) -> bool {
    (ms::RANDOM_HAIR..=ms::RANDOM_COVERING).contains(&i) || i == ms::RANDOM_ACCESSORIES
}

/// A row of the page: an option, or the Furry Settings header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Opt(usize),
    Fur,
    /// The Random Look Rules header.
    Random,
    /// The Keys header.
    Keys,
    Key(Action),
}

/// What a click at (x, y) on option `i`'s row `r` asks: a toggle flips anywhere on its row, a value steps by its - or
/// + button (the rest of its row does nothing).
pub fn click_step(r: Rect, i: usize, x: f32, y: f32) -> Option<i32> {
    match DEFS[i].kind {
        Kind::Toggle => Some(1),
        Kind::Range { .. } => {
            let (m, p) = SettingsPanel::minus_plus(r);
            if m.contains(x, y) {
                Some(-1)
            } else if p.contains(x, y) {
                Some(1)
            } else {
                None
            }
        }
    }
}

/// One option's row in `r`: its label and help, then a switch or a - value + stepper. The Character tab draws its
/// options with this too.
pub fn draw_option(g: &mut Gfx, r: Rect, i: usize, v: f32) {
    let d = &DEFS[i];
    let text_w = match d.kind {
        Kind::Toggle => r.w - 24.0 - (SWITCH_W + 84.0),
        Kind::Range { .. } => r.w - 24.0 - (BTN_W * 2.0 + VAL_W + 24.0),
    };
    g.rrect(r, RADIUS, SLATE_HI);
    g.text_in(d.label, Rect::new(r.x + 18.0, r.y + 4.0, text_w, 34.0), T_BODY, Weight::Semibold, IVORY, Align::Left);
    g.paragraph(ms::help(i, v), Rect::new(r.x + 18.0, r.y + 38.0, text_w, 42.0), T_CAPTION, Weight::Regular, MIST_DIM, 2);
    match d.kind {
        Kind::Toggle => {
            let s = SettingsPanel::switch_rect(r);
            let on = v != 0.0;
            g.rrect(s, s.h / 2.0, if on { CHAMPAGNE.faded(0.85) } else { STEEL });
            let knob = Rect::new(if on { s.right() - s.h + 4.0 } else { s.x + 4.0 }, s.y + 4.0, s.h - 8.0, s.h - 8.0);
            g.rrect(knob, knob.h / 2.0, IVORY);
            g.text_in(&ms::shown(i, v), Rect::new(s.x - 90.0, s.y, 80.0, s.h), T_BODY - 2.0, Weight::Regular, if on { CHAMPAGNE_HI } else { MIST }, Align::Right);
        }
        Kind::Range { .. } => draw_buttons(g, r, &ms::shown(i, v)),
    }
}

fn draw_buttons(g: &mut Gfx, r: Rect, shown: &str) {
    let (m, p) = SettingsPanel::minus_plus(r);
    for (b, label) in [(m, "-"), (p, "+")] {
        g.rrect(b, RADIUS, STEEL_HI);
        g.text_in(label, b, T_SECTION, Weight::Semibold, CHAMPAGNE, Align::Center);
    }
    g.text_in(shown, Rect::new(m.right(), m.y, VAL_W, m.h), T_BODY, Weight::Semibold, IVORY, Align::Center);
}

/// One key's row: its label and help, then the key on a button; while it waits for a new key, how to answer.
fn draw_key(g: &mut Gfx, r: Rect, a: Action) {
    let Some((key, waiting, refused, host)) = hotkey_cfg::with_live(|l| (l.shown(a), l.capture == Some(a), l.refused.clone(), l.host.contains(&a))) else { return };
    let b = Rect::new(r.right() - 12.0 - KEY_W, r.y + (r.h - 52.0) / 2.0, KEY_W, 52.0);
    let text_w = b.x - r.x - 30.0;
    let help = match (waiting, host) {
        (true, _) => refused.as_deref().unwrap_or(CAPTURE_HELP),
        (_, true) => HOST_HELP,
        _ => a.help(),
    };
    g.rrect(r, RADIUS, SLATE_HI);
    g.text_in(a.label(), Rect::new(r.x + 18.0, r.y + 6.0, text_w, 40.0), T_BODY, Weight::Semibold, IVORY, Align::Left);
    g.text_in(help, Rect::new(r.x + 18.0, r.y + 42.0, text_w, 34.0), T_CAPTION, Weight::Regular, if waiting { CHAMPAGNE_HI } else { MIST_DIM }, Align::Left);
    if !host {
        g.rrect(b, RADIUS, STEEL_HI);
    }
    g.text_in(if waiting { "Press a key" } else { &key }, b, T_BODY, Weight::Semibold, CHAMPAGNE, Align::Center);
    if waiting {
        g.stroke(b, RADIUS, 2.0, CHAMPAGNE_HI);
    }
}

/// A row with a label, a help line and a - value + stepper, the look of a value option (the walking style).
pub fn draw_stepper(g: &mut Gfx, r: Rect, label: &str, help: &str, shown: &str) {
    let text_w = r.w - 24.0 - (BTN_W * 2.0 + VAL_W + 24.0);
    g.rrect(r, RADIUS, SLATE_HI);
    g.text_in(label, Rect::new(r.x + 18.0, r.y + 6.0, text_w, 40.0), T_BODY, Weight::Semibold, IVORY, Align::Left);
    g.text_in(help, Rect::new(r.x + 18.0, r.y + 42.0, text_w, 34.0), T_CAPTION, Weight::Regular, MIST_DIM, Align::Left);
    draw_buttons(g, r, shown);
}

/// What a click at (x, y) on a stepper row `r` asks: -1 / +1 on its buttons.
pub fn stepper_click(r: Rect, x: f32, y: f32) -> Option<i32> {
    let (m, p) = SettingsPanel::minus_plus(r);
    if m.contains(x, y) {
        Some(-1)
    } else if p.contains(x, y) {
        Some(1)
    } else {
        None
    }
}

/// The options the Character tab shows, in order: Keep Wear look first, then Swap places and each lead's fighting moves
/// while the built-in Protagonist Swap runs, then Keep It On and Match Body.
pub fn character_options() -> Vec<usize> {
    let story = ms::lock().story;
    let mut out = vec![ms::KEEP_WEAR_LOOK];
    out.extend((0..DEFS.len()).filter(|i| *i != ms::KEEP_WEAR_LOOK && ms::is_character_option(*i) && (story || !ms::is_story(*i))));
    out
}

#[derive(Default)]
pub struct SettingsPanel {
    /// Index into `rows()`.
    focus: usize,
    scroll: f32,
    fur_open: bool,
    random_open: bool,
    keys_open: bool,
}

impl SettingsPanel {
    pub fn new() -> SettingsPanel {
        SettingsPanel::default()
    }

    /// The focused row.
    pub fn focus(&self) -> Row {
        self.rows()[self.focus.min(self.rows().len() - 1)]
    }

    /// The rows shown: the Keys header with (open) the keys, the general options, the Furry Settings and Random Look Rules headers with (open) their options,
    /// then Experimental sliders.
    pub fn rows(&self) -> Vec<Row> {
        let mut r: Vec<Row> = vec![];
        let keys = shown_keys();
        if !keys.is_empty() {
            r.push(Row::Keys);
            if self.keys_open {
                r.extend(keys.iter().copied().map(Row::Key));
            }
        }
        r.extend((0..DEFS.len())
            .filter(|i| !is_fur(*i) && !is_random(*i) && *i != ms::EXPERIMENTAL_SLIDERS && !ms::is_character_option(*i))
            .filter(|i| *i != ms::NSFW || cac_core::addon::is_present())
            .map(Row::Opt));
        r.push(Row::Fur);
        if self.fur_open {
            r.extend((0..DEFS.len()).filter(|i| is_fur(*i)).map(Row::Opt));
        }
        r.push(Row::Random);
        if self.random_open {
            r.extend((0..DEFS.len()).filter(|i| is_random(*i)).map(Row::Opt));
        }
        // last on the page, below the sections
        r.push(Row::Opt(ms::EXPERIMENTAL_SLIDERS));
        r
    }

    fn list_top(view: Rect) -> f32 {
        view.y + TOP_H
    }

    fn content_h(&self) -> f32 {
        self.rows().len() as f32 * ROW_H + 20.0
    }

    fn clamp_scroll(&mut self, view: Rect) {
        let vis = view.bottom() - Self::list_top(view);
        self.scroll = self.scroll.clamp(0.0, (self.content_h() - vis).max(0.0));
    }

    /// The rect of row `k` of `rows()`.
    pub fn row_rect(&self, view: Rect, k: usize) -> Rect {
        Rect::new(view.x + PAD, Self::list_top(view) + k as f32 * ROW_H - self.scroll, view.w - 2.0 * PAD - 16.0, ROW_H - 10.0)
    }

    /// Where option `i` is drawn, if its row is shown.
    pub fn option_rect(&self, view: Rect, i: usize) -> Option<Rect> {
        self.rows().iter().position(|r| *r == Row::Opt(i)).map(|k| self.row_rect(view, k))
    }

    /// The - and + buttons of a range row (also drawn for nothing else).
    pub fn minus_plus(r: Rect) -> (Rect, Rect) {
        let plus = Rect::new(r.right() - 12.0 - BTN_W, r.y + (r.h - 52.0) / 2.0, BTN_W, 52.0);
        let minus = Rect::new(plus.x - VAL_W - BTN_W, plus.y, BTN_W, 52.0);
        (minus, plus)
    }

    pub fn switch_rect(r: Rect) -> Rect {
        Rect::new(r.right() - 12.0 - SWITCH_W, r.y + (r.h - 44.0) / 2.0, SWITCH_W, 44.0)
    }

    fn scroll_to_focus(&mut self, view: Rect) {
        let vis = view.bottom() - Self::list_top(view);
        let top = self.focus as f32 * ROW_H;
        if top < self.scroll {
            self.scroll = top;
        } else if top + ROW_H > self.scroll + vis {
            self.scroll = top + ROW_H - vis;
        }
        self.clamp_scroll(view);
    }

    /// Pad / keyboard: (used here, what to apply).
    /// The first row has the focus (Up from here goes to the top bar).
    pub fn at_top(&self) -> bool {
        self.focus == 0
    }

    pub fn key_on(&mut self, view: Rect, k: Key) -> (bool, Option<Act>) {
        let n = self.rows().len();
        let row = self.focus();
        let act = match (k, row) {
            (Key::Up, _) => {
                self.focus = self.focus.saturating_sub(1);
                None
            }
            (Key::Down, _) => {
                self.focus = (self.focus + 1).min(n - 1);
                None
            }
            (Key::Accept, Row::Fur) => {
                self.fur_open = !self.fur_open;
                None
            }
            (Key::Left | Key::Right, Row::Fur) => {
                self.fur_open = k == Key::Right;
                None
            }
            (Key::Accept, Row::Random) => {
                self.random_open = !self.random_open;
                None
            }
            (Key::Left | Key::Right, Row::Random) => {
                self.random_open = k == Key::Right;
                None
            }
            (Key::Accept, Row::Keys) => {
                self.keys_open = !self.keys_open;
                None
            }
            (Key::Left | Key::Right, Row::Keys) => {
                self.keys_open = k == Key::Right;
                None
            }
            (Key::Accept, Row::Key(a)) => Some(Act::Rebind(a)),
            (Key::Left | Key::Right, Row::Key(_)) => None,
            (Key::Left, Row::Opt(i)) => Some(Act::Step(i, -1)),
            (Key::Right, Row::Opt(i)) => Some(Act::Step(i, 1)),
            (Key::Accept, Row::Opt(i)) => match DEFS[i].kind {
                Kind::Toggle => Some(Act::Step(i, 1)),
                Kind::Range { .. } => None,
            },
            _ => return (false, None),
        };
        self.scroll_to_focus(view);
        (true, act)
    }

    /// Pointer (canvas units): (used here, what to apply).
    pub fn pointer_on(&mut self, view: Rect, mouse: Option<(f32, f32)>, click: bool, wheel: f32) -> (bool, Option<Act>) {
        let Some((x, y)) = mouse else { return (false, None) };
        if !view.contains(x, y) {
            return (false, None);
        }
        if wheel != 0.0 {
            self.scroll += wheel * 60.0; // notches, down positive (the grid's convention)
            self.clamp_scroll(view);
            return (true, None);
        }
        if !click || y < Self::list_top(view) {
            return (false, None);
        }
        for (k, row) in self.rows().into_iter().enumerate() {
            let r = self.row_rect(view, k);
            if !r.contains(x, y) {
                continue;
            }
            self.focus = k;
            let i = match row {
                Row::Fur => {
                    self.fur_open = !self.fur_open;
                    self.clamp_scroll(view);
                    return (true, None);
                }
                Row::Random => {
                    self.random_open = !self.random_open;
                    self.clamp_scroll(view);
                    return (true, None);
                }
                Row::Keys => {
                    self.keys_open = !self.keys_open;
                    self.clamp_scroll(view);
                    return (true, None);
                }
                Row::Key(a) => return (true, Some(Act::Rebind(a))),
                Row::Opt(i) => i,
            };
            return (true, click_step(r, i, x, y).map(|d| Act::Step(i, d)));
        }
        (false, None)
    }

    pub fn key(&mut self, view: Rect, k: Key) -> bool {
        let (used, act) = self.key_on(view, k);
        if let Some(a) = act {
            apply(a);
        }
        used
    }

    pub fn update(&mut self, view: Rect, mouse: Option<(f32, f32)>, click: bool, wheel: f32) -> bool {
        let (used, act) = self.pointer_on(view, mouse, click, wheel);
        if let Some(a) = act {
            apply(a);
        }
        used
    }

    /// `pad`: the pad / keyboard is the active device, so the focus ring shows.
    pub fn draw(&self, g: &mut Gfx, view: Rect, pad: bool) {
        let (vals, _) = ms::snapshot();
        self.draw_values(g, view, pad, &vals);
    }

    fn draw_values(&self, g: &mut Gfx, view: Rect, pad: bool, vals: &Values) {
        g.clip(view);
        g.text_in("Changes apply at once and are kept for the next game.", Rect::new(view.x + PAD, view.y + 6.0, view.w - 2.0 * PAD, 48.0), T_BODY - 2.0, Weight::Regular, MIST_DIM, Align::Left);
        let top = Self::list_top(view);
        g.clip(Rect::new(view.x, top, view.w, view.bottom() - top));
        for (k, row) in self.rows().into_iter().enumerate() {
            let r = self.row_rect(view, k);
            if r.bottom() < top || r.y > view.bottom() {
                continue;
            }
            let text_w = r.w - 24.0 - (BTN_W * 2.0 + VAL_W + 24.0);
            let k_opt = match row {
                Row::Key(a) => {
                    let r = Rect::new(r.x + 24.0, r.y, r.w - 24.0, r.h);
                    draw_key(g, r, a);
                    if pad && k == self.focus {
                        g.stroke(r.inset(-3.0), RADIUS + 3.0, 3.0, CHAMPAGNE_HI);
                    }
                    continue;
                }
                Row::Fur | Row::Random | Row::Keys => {
                    let (label, help, open) = match row {
                        Row::Fur => (FUR_LABEL, FUR_HELP, self.fur_open),
                        Row::Random => (RANDOM_LABEL, RANDOM_HELP, self.random_open),
                        _ => (KEYS_LABEL, KEYS_HELP, self.keys_open),
                    };
                    g.rrect(r, RADIUS, STEEL);
                    g.text_in(label, Rect::new(r.x + 18.0, r.y + 6.0, text_w, 40.0), T_BODY, Weight::Semibold, CHAMPAGNE, Align::Left);
                    g.text_in(help, Rect::new(r.x + 18.0, r.y + 42.0, text_w, 34.0), T_CAPTION, Weight::Regular, MIST_DIM, Align::Left);
                    let tag = if open { "Hide  \u{25B4}" } else { "Show  \u{25BE}" };
                    g.text_in(tag, Rect::new(r.right() - 12.0 - 160.0, r.y, 160.0, r.h), T_BODY, Weight::Semibold, CHAMPAGNE, Align::Right);
                    if pad && k == self.focus {
                        g.stroke(r.inset(-3.0), RADIUS + 3.0, 3.0, CHAMPAGNE_HI);
                    }
                    continue;
                }
                Row::Opt(i) => i,
            };
            let r = if is_fur(k_opt) || is_random(k_opt) { Rect::new(r.x + 24.0, r.y, r.w - 24.0, r.h) } else { r };
            draw_option(g, r, k_opt, vals.get(k_opt));
            if pad && k == self.focus {
                g.stroke(r.inset(-3.0), RADIUS + 3.0, 3.0, CHAMPAGNE_HI);
            }
        }
        g.unclip();
        g.unclip();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cac_core::menu_settings::{NPC, NPC_RADIUS, POLICE};

    /// The page's rows depend on the shared settings (the built-in Protagonist Swap's rows): one test at a time.
    static ROWS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn view() -> Rect {
        Rect::new(0.0, 0.0, 700.0, 1000.0)
    }

    #[test]
    fn character_tab_options_are_not_settings_rows_and_the_story_ones_follow_the_swap() {
        let _rows = ROWS.lock().unwrap_or_else(|e| e.into_inner());
        let has = || character_options().contains(&ms::STORY_SWAP_PLACES);
        assert!(!has(), "hidden while it does not run (an external Protagonist Swap has its own menu)");
        assert_eq!(character_options(), vec![ms::KEEP_WEAR_LOOK, ms::KEEP_IT_ON, ms::MATCH_BODY]);
        ms::show_story(true, [0, 2]);
        assert!(has());
        assert!(ms::snapshot().0.on(ms::STORY_SWAP_PLACES));
        assert_eq!(character_options().len(), 6);
        for i in character_options() {
            assert!(!SettingsPanel::new().rows().contains(&Row::Opt(i)), "option {i} is not on the Settings page");
        }
        ms::lock().story = false;
    }

    /// Opens Furry Settings with the pad.
    fn open_fur(p: &mut SettingsPanel, v: Rect) {
        while p.focus() != Row::Fur {
            p.key_on(v, Key::Down);
        }
        assert_eq!(p.key_on(v, Key::Accept), (true, None), "A opens Furry Settings");
    }

    #[test]
    fn furry_settings_start_closed_and_open_on_click() {
        let _rows = ROWS.lock().unwrap_or_else(|e| e.into_inner());
        let mut p = SettingsPanel::new();
        let v = view();
        assert!(!p.rows().contains(&Row::Opt(NPC)), "closed by default");
        assert!(p.option_rect(v, NPC).is_none());
        let k = p.rows().iter().position(|r| *r == Row::Fur).unwrap();
        let h = p.row_rect(v, k);
        assert_eq!(p.pointer_on(v, Some((h.x + 40.0, h.y + 10.0)), true, 0.0), (true, None));
        assert!(p.rows().contains(&Row::Opt(NPC)), "a click opens it");
        assert_eq!(p.pointer_on(v, Some((h.x + 40.0, h.y + 10.0)), true, 0.0), (true, None));
        assert!(!p.rows().contains(&Row::Opt(NPC)), "a second click closes it");
    }

    #[test]
    fn pad_moves_and_steps() {
        let _rows = ROWS.lock().unwrap_or_else(|e| e.into_inner());
        let mut p = SettingsPanel::new();
        let v = view();
        open_fur(&mut p, v);
        p.key_on(v, Key::Down);
        assert_eq!(p.focus(), Row::Opt(NPC));
        assert_eq!(p.key_on(v, Key::Accept), (true, Some(Act::Step(NPC, 1))), "A flips a toggle");
        assert_eq!(p.key_on(v, Key::Down), (true, None));
        assert_eq!(p.focus(), Row::Opt(NPC_RADIUS));
        assert_eq!(p.key_on(v, Key::Accept), (true, None), "A on a value does nothing");
        assert_eq!(p.key_on(v, Key::Right), (true, Some(Act::Step(NPC_RADIUS, 1))));
        assert_eq!(p.key_on(v, Key::Left), (true, Some(Act::Step(NPC_RADIUS, -1))));
        p.key_on(v, Key::Down);
        assert_eq!(p.key_on(v, Key::Left), (true, Some(Act::Step(POLICE, -1))));
        for _ in 0..20 {
            p.key_on(v, Key::Down);
        }
        assert_eq!(p.focus(), *p.rows().last().unwrap(), "stops at the last row");
        assert_eq!(p.key_on(v, Key::Back), (false, None), "B goes on to the app");
        assert_eq!(p.key_on(v, Key::TabNext), (false, None));
    }

    #[test]
    fn mouse_toggles_and_buttons() {
        let _rows = ROWS.lock().unwrap_or_else(|e| e.into_inner());
        let mut p = SettingsPanel::new();
        // tall enough that the Furry rows sit inside the view without scrolling (the studio rows, 12-20, pushed the
        // NPC row below a 900 px view, where a click is rightly ignored)
        let v = Rect::new(0.0, 0.0, 700.0, 1400.0);
        open_fur(&mut p, v);
        let r0 = p.option_rect(v, NPC).unwrap();
        assert_eq!(p.pointer_on(v, Some((r0.x + 40.0, r0.y + 10.0)), true, 0.0), (true, Some(Act::Step(NPC, 1))));
        let r1 = p.option_rect(v, NPC_RADIUS).unwrap();
        let (m, pl) = SettingsPanel::minus_plus(r1);
        assert_eq!(p.pointer_on(v, Some((m.x + 5.0, m.y + 5.0)), true, 0.0), (true, Some(Act::Step(NPC_RADIUS, -1))));
        assert_eq!(p.pointer_on(v, Some((pl.x + 5.0, pl.y + 5.0)), true, 0.0), (true, Some(Act::Step(NPC_RADIUS, 1))));
        assert_eq!(p.focus(), Row::Opt(NPC_RADIUS));
        assert_eq!(p.pointer_on(v, Some((r1.x + 20.0, r1.y + 20.0)), true, 0.0), (true, None), "the label of a value row");
        assert_eq!(p.pointer_on(v, Some((r1.x + 20.0, r1.y + 20.0)), false, 0.0), (false, None), "hover only");
        assert_eq!(p.pointer_on(v, Some((v.right() + 50.0, 10.0)), true, 0.0), (false, None), "outside");
    }

    #[test]
    fn closed_page_fits_the_view() {
        let _rows = ROWS.lock().unwrap_or_else(|e| e.into_inner());
        let mut p = SettingsPanel::new();
        let v = view();
        // the list scrolls: every row is reachable, and the first rows fit unscrolled
        p.scroll = 1e6;
        p.clamp_scroll(v);
        let last = p.rows().len() - 1;
        assert!(p.row_rect(v, last).bottom() <= v.bottom(), "the last row fits when scrolled to the end");
        p.scroll = 0.0;
        assert!(p.row_rect(v, p.rows().iter().position(|r| *r == Row::Fur).unwrap()).bottom() <= v.bottom() + 1.0, "Furry Settings header in view");
    }
}
