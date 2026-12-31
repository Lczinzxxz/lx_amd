//! The Studio panel (UI-SPEC 10b, 10c): the environment selection and, beside it, a WORLD STATUS section that shows
//! what the game ACTUALLY reports, never what the studio assumes.
//!
//! The panel is a widget over plain input (`WorldStatusView`, `EntryRefusal`): it depends on no game code and never
//! acts by itself. Every click or key press that means something returns a `PanelAction`; the caller decides what
//! to do. Discard needs a confirm step inside the panel. Locked environments can be focused and show their reason,
//! but never become the selection and never raise `Enter`.
//!
//! Layout is two columns on a wide area (environments left, status right) and one scrolling column on a narrow one.

use cac_core::Environment;

use crate::canvas::Rect;
use crate::environment::{draw_refusal_banner, refusal_height, CardView, EntryState, EnvironmentScreen, Role};
use crate::gfx::{Align, Gfx};
use crate::icons::{icon, Icon};
use crate::text::Weight;
use crate::theme::*;
use crate::world_status::*;

/// What the panel asks the caller to do. Nothing happens until the caller acts on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelAction {
    SelectEnvironment(Environment),
    Enter,
    Leave,
    RetryRecovery,
    DiscardRecovery,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelKey {
    Up,
    Down,
    Accept,
    Back,
}

/// A focusable thing, in keyboard order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Card(Environment),
    Primary,
    Retry,
    Discard,
    ConfirmKeep,
    ConfirmDiscard,
}

pub const DISCARD_WARNING: &str = "Discard the saved world record? The settings listed above will not be put back, and the game may stay changed.";
/// Used when no setting is listed (the record could not be read or checked): it must not point at a list.
pub const DISCARD_WARNING_UNLISTED: &str = "Discard the saved world record? It could not be checked, so nothing will be put back, and the game may stay changed.";

pub fn discard_warning(r: &RecoveryView) -> &'static str {
    if r.unresolved.is_empty() {
        DISCARD_WARNING_UNLISTED
    } else {
        DISCARD_WARNING
    }
}

/// The primary button's label while the studio failed to put the world back (the action is `Leave`, which closes
/// the studio and so tries the restore again).
pub const RETRY_RESTORE_LABEL: &str = "Retry putting the world back";
/// The recovery card's two buttons. Different words, different order (Retry first), different colour role (Retry is the
/// constructive champagne button, Discard the danger one), and Discard is never the default focus.
pub const RETRY_LABEL: &str = "Retry restore";
pub const DISCARD_LABEL: &str = "Discard record...";
pub const CONFIRM_KEEP_LABEL: &str = "Keep the record";
pub const CONFIRM_DISCARD_LABEL: &str = "Yes, discard it";
/// The entry button while the world refused entry: the reason follows.
pub const ENTRY_BLOCKED_PREFIX: &str = "Entry blocked: ";
pub const WIDE_MIN: f32 = 1000.0;
/// A pointer click on "Yes, discard it" is ignored until the confirm has been open this long (milliseconds of the
/// panel's own dt accumulation, `StudioPanel::advance`). A double click on "Discard record..." must never discard.
pub const CONFIRM_CLICK_GUARD_MS: u32 = 600;
pub const CARD_H_PANEL: f32 = 156.0;
const GAP: f32 = 10.0;
const BTN_H: f32 = 56.0;
const FACET_BASE_H: f32 = 118.0;

#[derive(Clone, Debug, Default)]
pub struct PanelLayout {
    pub area: Rect,
    pub banner: Option<Rect>,
    pub cards: Vec<(Environment, Rect)>,
    pub primary: Rect,
    pub phase: Rect,
    pub facets: Vec<(FacetName, Rect)>,
    pub notes: Option<Rect>,
    pub recovery: Option<Rect>,
    pub retry: Option<Rect>,
    pub discard: Option<Rect>,
    pub keep: Option<Rect>,
    pub confirm_discard: Option<Rect>,
    pub content_h: f32,
}

impl PanelLayout {
    pub fn rect_of(&self, t: Target) -> Option<Rect> {
        match t {
            Target::Card(e) => self.cards.iter().find(|(x, _)| *x == e).map(|(_, r)| *r),
            Target::Primary => Some(self.primary),
            Target::Retry => self.retry,
            Target::Discard => self.discard,
            Target::ConfirmKeep => self.keep,
            Target::ConfirmDiscard => self.confirm_discard,
        }
    }
}

/// The widget state: the chosen environment, keyboard focus, the pending discard confirm and the scroll offset.
#[derive(Clone, Debug)]
pub struct StudioPanel {
    env: EnvironmentScreen,
    focus: Target,
    confirming: bool,
    /// Milliseconds the discard confirm has been open (0 when it just opened; only counted while confirming).
    confirm_age_ms: u32,
    pub scroll: f32,
    /// Show the focus ring (set by keys and pad, cleared by a click).
    pub focus_visible: bool,
}

impl Default for StudioPanel {
    fn default() -> Self {
        StudioPanel::new(None)
    }
}

fn lines(g: Option<&Gfx<'_>>, s: &str, w: f32, size: f32, wt: Weight, max: usize) -> usize {
    g.map_or_else(|| ((s.len() as f32 * size * 0.55 / w.max(1.0)).ceil() as usize).clamp(1, max), |g| g.wrapped_lines(s, w.max(1.0), size, wt, max)).max(1)
}

fn detail_of(f: &FacetStatusView) -> String {
    let restorable = f.restorable_text();
    f.availability.reason().into_iter().chain(f.note.as_deref()).chain((!restorable.is_empty()).then_some(restorable)).collect::<Vec<_>>().join(". ")
}

impl StudioPanel {
    pub fn new(remembered: Option<Environment>) -> StudioPanel {
        let env = EnvironmentScreen::new(remembered);
        let focus = Target::Card(env.selected());
        StudioPanel { env, focus, confirming: false, confirm_age_ms: 0, scroll: 0.0, focus_visible: false }
    }

    pub fn selected(&self) -> Environment {
        self.env.selected()
    }
    pub fn focus(&self) -> Target {
        self.focus
    }
    pub fn confirming(&self) -> bool {
        self.confirming
    }
    /// Advances the panel's own clock (the App calls this every update with the frame's dt). Only the confirm's age
    /// uses it; it never reads wall time.
    pub fn advance(&mut self, dt_ms: u32) {
        if self.confirming {
            self.confirm_age_ms = self.confirm_age_ms.saturating_add(dt_ms);
        }
    }
    /// A pointer click on "Yes, discard it" would be ignored right now (the confirm just opened).
    pub fn confirm_click_guarded(&self) -> bool {
        self.confirming && self.confirm_age_ms < CONFIRM_CLICK_GUARD_MS
    }
    /// Back has nowhere left to go inside the panel: no discard is being confirmed and the focus is already on the
    /// chosen environment. The app then closes the panel (it never lets this Back reach the browser).
    pub fn at_top(&self) -> bool {
        !self.confirming && self.focus == Target::Card(self.env.selected())
    }

    fn confirm_active(&self, v: &WorldStatusView) -> bool {
        self.confirming && v.recovery.as_ref().is_some_and(|r| r.can_discard)
    }

    /// Chooses `e` (the host's availability decides). False when it is locked or the phase does not allow it.
    pub fn select(&mut self, v: &WorldStatusView, e: Environment) -> bool {
        if v.env_lock(e).is_some() || !v.phase.can_select() {
            return false;
        }
        self.env.force_select(e);
        true
    }

    /// What the primary button does right now, or why it cannot.
    pub fn primary(&self, v: &WorldStatusView) -> Result<PanelAction, String> {
        self.primary_n(&v.normalized())
    }

    fn selected_ok(&self, v: &WorldStatusView) -> bool {
        v.env_lock(self.env.selected()).is_none()
    }

    fn primary_n(&self, v: &WorldStatusView) -> Result<PanelAction, String> {
        if v.phase.can_leave() || v.phase.can_retry_close() {
            return Ok(PanelAction::Leave);
        }
        if v.recovery_pending() {
            return Err("Resolve the world recovery first".into());
        }
        if !v.phase.can_enter() {
            return Err(format!("Studio is {}", v.phase.label().to_lowercase()));
        }
        if !self.selected_ok(v) {
            return Err("Choose an available environment".into());
        }
        // the world refused (or entry could not be verified): the button never claims entry is possible
        if let Some(r) = &v.refusal {
            return Err(format!("{ENTRY_BLOCKED_PREFIX}{}", r.button_reason()));
        }
        Ok(PanelAction::Enter)
    }

    fn primary_text(&self, v: &WorldStatusView) -> String {
        match self.primary_n(v) {
            Ok(PanelAction::Leave) if v.phase.can_retry_close() => RETRY_RESTORE_LABEL.into(),
            Ok(PanelAction::Leave) => "Leave Wardrobe Studio".into(),
            Ok(_) => format!("Enter Wardrobe Studio: {}", self.env.selected().name()),
            Err(why) => why,
        }
    }

    /// Focus order for the current state. While a discard is being confirmed only the two confirm buttons exist.
    pub fn targets(&self, v: &WorldStatusView) -> Vec<Target> {
        self.targets_n(&v.normalized())
    }

    fn targets_n(&self, v: &WorldStatusView) -> Vec<Target> {
        if self.confirm_active(v) {
            return vec![Target::ConfirmKeep, Target::ConfirmDiscard];
        }
        let mut t: Vec<Target> = Environment::ALL.iter().map(|e| Target::Card(*e)).collect();
        t.push(Target::Primary);
        if let Some(r) = &v.recovery {
            // a disabled button is drawn but never focusable
            if r.can_retry {
                t.push(Target::Retry);
            }
            if r.can_discard {
                t.push(Target::Discard);
            }
        }
        t
    }

    fn sync(&mut self, v: &WorldStatusView) {
        if self.confirming && !self.confirm_active(v) {
            self.confirming = false;
        }
        // the host's availability may have changed under the choice: never keep a locked environment selected
        if v.phase.can_select() && !self.selected_ok(v) {
            if let Some(e) = Environment::ALL.iter().copied().find(|e| v.env_lock(*e).is_none()) {
                self.env.force_select(e);
            }
        }
        if !self.targets_n(v).contains(&self.focus) {
            self.focus = if self.confirming { Target::ConfirmKeep } else { Target::Card(self.env.selected()) };
        }
    }

    fn move_focus(&mut self, v: &WorldStatusView, d: isize) -> Option<PanelAction> {
        let t = self.targets_n(v);
        let i = t.iter().position(|x| *x == self.focus).unwrap_or(0) as isize;
        let n = t.len() as isize;
        self.focus = t[((i + d).rem_euclid(n)) as usize];
        if let Target::Card(e) = self.focus {
            self.env.set_focus(e);
            // moving over an available card chooses it, like the plain environment screen
            return self.choose(v, e);
        }
        None
    }

    fn choose(&mut self, v: &WorldStatusView, e: Environment) -> Option<PanelAction> {
        if !v.phase.can_select() || v.env_lock(e).is_some() || e == self.env.selected() {
            return None;
        }
        self.env.force_select(e);
        Some(PanelAction::SelectEnvironment(e))
    }

    fn activate(&mut self, v: &WorldStatusView, t: Target) -> Option<PanelAction> {
        match t {
            // a card only SELECTS its environment; `Enter` is raised only from the primary button, so opening the panel
            // and pressing Accept once (or clicking the chosen card) can never queue an entry
            Target::Card(e) => {
                self.env.set_focus(e);
                self.choose(v, e)
            }
            Target::Primary => self.primary_n(v).ok(),
            Target::Retry => v.recovery.as_ref().filter(|r| r.can_retry).map(|_| PanelAction::RetryRecovery),
            Target::Discard => {
                if v.recovery.as_ref().is_some_and(|r| r.can_discard) {
                    self.confirming = true;
                    self.confirm_age_ms = 0;
                    self.focus = Target::ConfirmKeep;
                }
                None
            }
            Target::ConfirmKeep => {
                self.confirming = false;
                self.focus = Target::Discard;
                None
            }
            Target::ConfirmDiscard => {
                if self.confirm_active(v) {
                    self.confirming = false;
                    self.focus = Target::Primary;
                    Some(PanelAction::DiscardRecovery)
                } else {
                    None
                }
            }
        }
    }

    /// Keyboard and controller.
    pub fn key(&mut self, v: &WorldStatusView, k: PanelKey) -> Option<PanelAction> {
        let nv = v.normalized();
        let v = &*nv;
        self.sync(v);
        self.focus_visible = true;
        match k {
            PanelKey::Up => self.move_focus(v, -1),
            PanelKey::Down => self.move_focus(v, 1),
            PanelKey::Accept => {
                let t = self.focus;
                self.activate(v, t)
            }
            PanelKey::Back => {
                if self.confirming {
                    self.confirming = false;
                    self.focus = Target::Discard;
                } else if self.focus != Target::Card(self.env.selected()) {
                    // one step back inside the panel: to the chosen environment (the app closes the panel on a
                    // Back that has nowhere left to go, see `at_top`)
                    self.focus = Target::Card(self.env.selected());
                }
                None
            }
        }
    }

    /// A click at a canvas point (design units), against a layout from `layout`/`draw` with the same view.
    pub fn click(&mut self, v: &WorldStatusView, l: &PanelLayout, x: f32, y: f32) -> Option<PanelAction> {
        let nv = v.normalized();
        let v = &*nv;
        self.sync(v);
        self.focus_visible = false;
        if !l.area.contains(x, y) {
            return None;
        }
        let hit = self.targets_n(v).into_iter().find(|t| l.rect_of(*t).is_some_and(|r| r.contains(x, y)))?;
        // a click that lands right after the confirm opened (a double click) never discards; the focus stays on Keep
        if hit == Target::ConfirmDiscard && self.confirm_click_guarded() {
            return None;
        }
        self.focus = hit;
        self.activate(v, hit)
    }

    pub fn scroll_by(&mut self, dy: f32) {
        self.scroll = (self.scroll + dy).max(0.0);
    }

    // ---- layout ----------------------------------------------------------------------------------------------

    fn facet_h(g: Option<&Gfx<'_>>, f: &FacetStatusView, w: f32) -> f32 {
        let detail = detail_of(f);
        let n = if detail.is_empty() { 0 } else { lines(g, &detail, w - 32.0, T_CAPTION, Weight::Regular, 3) };
        FACET_BASE_H + n as f32 * T_CAPTION * 1.3
    }

    fn notes_h(g: Option<&Gfx<'_>>, notes: &[String], w: f32) -> f32 {
        if notes.is_empty() {
            return 0.0;
        }
        32.0 + notes.iter().map(|n| lines(g, n, w - 56.0, T_CAPTION + 1.0, Weight::Regular, 3) as f32 * (T_CAPTION + 1.0) * 1.3 + 6.0).sum::<f32>() + 8.0
    }

    fn recovery_h(g: Option<&Gfx<'_>>, r: &RecoveryView, w: f32, confirm: bool) -> f32 {
        let tw = w - 56.0;
        let head = lines(g, &r.headline(), tw, T_CAPTION + 4.0, Weight::Semibold, 3) as f32 * (T_CAPTION + 4.0) * 1.3;
        let msg = if r.message.is_empty() { 0.0 } else { lines(g, &r.message, tw, T_CAPTION + 1.0, Weight::Regular, 4) as f32 * (T_CAPTION + 1.0) * 1.3 + 6.0 };
        let warn = if confirm { lines(g, discard_warning(r), tw, T_CAPTION + 1.0, Weight::Regular, 4) as f32 * (T_CAPTION + 1.0) * 1.3 + 8.0 } else { 0.0 };
        let note = match r.retry_note.as_deref() {
            Some(n) if !n.is_empty() && !confirm => lines(g, n, tw, T_CAPTION + 1.0, Weight::Semibold, 3) as f32 * (T_CAPTION + 1.0) * 1.3 + 6.0,
            _ => 0.0,
        };
        14.0 + head + 6.0 + msg + note + warn + 14.0 + BTN_H + 14.0
    }

    pub fn layout(&self, g: Option<&Gfx<'_>>, v: &WorldStatusView, area: Rect) -> PanelLayout {
        self.layout_n(g, &v.normalized(), area)
    }

    fn layout_n(&self, g: Option<&Gfx<'_>>, v: &WorldStatusView, area: Rect) -> PanelLayout {
        let wide = area.w >= WIDE_MIN;
        let inner = (area.w - 2.0 * PAD).max(40.0);
        let (lw, rw, rx) = if wide {
            let c = ((inner - PAD) / 2.0).max(40.0);
            (c, c, area.x + PAD + c + PAD)
        } else {
            (inner, inner, area.x + PAD)
        };
        let lx = area.x + PAD;
        let top = area.y + 96.0;
        let mut l = PanelLayout { area, ..Default::default() };
        let mut y = top;
        let bh = refusal_height(v.refusal.as_ref(), g, lw + 2.0 * PAD);
        if bh > 0.0 {
            l.banner = Some(Rect::new(lx, y, lw, bh));
            y += bh + GAP;
        }
        for e in Environment::ALL {
            l.cards.push((e, Rect::new(lx, y, lw, CARD_H_PANEL)));
            y += CARD_H_PANEL + GAP;
        }
        l.primary = Rect::new(lx, y + 4.0, lw, 64.0);
        let left_end = y + 4.0 + 64.0 + 28.0;
        let mut y2 = if wide { top - 20.0 } else { left_end + 12.0 };
        y2 += 44.0; // section title
        l.phase = Rect::new(rx, y2, rw, 52.0);
        y2 += 52.0 + GAP;
        for f in &v.facets {
            let h = Self::facet_h(g, f, rw);
            l.facets.push((f.facet, Rect::new(rx, y2, rw, h)));
            y2 += h + GAP;
        }
        if v.facets.is_empty() {
            y2 += 40.0;
        }
        let nh = Self::notes_h(g, &v.notes, rw);
        if nh > 0.0 {
            l.notes = Some(Rect::new(rx, y2, rw, nh));
            y2 += nh + GAP;
        }
        if let Some(r) = &v.recovery {
            let confirm = self.confirm_active(v);
            let mut h = Self::recovery_h(g, r, rw, confirm);
            if confirm {
                // the confirm buttons sit a full button row BELOW where Retry / Discard were, so a second click on the
                // pixels of "Discard record..." can never land on a confirm button
                h = h.max(Self::recovery_h(g, r, rw, false) + BTN_H + GAP);
            }
            let b = Rect::new(rx, y2, rw, h);
            l.recovery = Some(b);
            let half = ((rw - 28.0 - 12.0) / 2.0).max(1.0);
            let by = b.bottom() - 14.0 - BTN_H;
            let (b1, b2) = (Rect::new(b.x + 14.0, by, half, BTN_H), Rect::new(b.x + 14.0 + half + 12.0, by, half, BTN_H));
            if confirm {
                l.keep = Some(b1);
                l.confirm_discard = Some(b2);
            } else {
                l.retry = Some(b1);
                if r.can_discard {
                    l.discard = Some(b2);
                }
            }
            y2 += h + GAP;
        }
        l.content_h = (if wide { left_end.max(y2) } else { y2 }) + PAD - area.y;
        let dy = -self.scroll;
        if let Some(b) = l.banner.as_mut() {
            b.y += dy;
        }
        for (_, r) in l.cards.iter_mut() {
            r.y += dy;
        }
        for (_, r) in l.facets.iter_mut() {
            r.y += dy;
        }
        for r in [l.notes.as_mut(), l.recovery.as_mut(), l.retry.as_mut(), l.discard.as_mut(), l.keep.as_mut(), l.confirm_discard.as_mut()].into_iter().flatten() {
            r.y += dy;
        }
        l.primary.y += dy;
        l.phase.y += dy;
        l
    }

    pub fn max_scroll(&self, g: Option<&Gfx<'_>>, v: &WorldStatusView, area: Rect) -> f32 {
        let mut p = self.clone();
        p.scroll = 0.0;
        (p.layout_n(g, &v.normalized(), area).content_h - area.h).max(0.0)
    }

    // ---- drawing ---------------------------------------------------------------------------------------------

    pub fn draw(&mut self, g: &mut Gfx, v: &WorldStatusView, area: Rect, hover: Option<(f32, f32)>) -> PanelLayout {
        let nv = v.normalized();
        let v = &*nv;
        self.sync(v);
        let max = self.max_scroll(Some(&*g), v, area);
        self.scroll = self.scroll.clamp(0.0, max);
        let mut l = self.layout_n(Some(&*g), v, area);
        // keep the focused item on screen
        if let Some(r) = l.rect_of(self.focus) {
            let (top, bot) = (area.y + 8.0, area.bottom() - 8.0);
            let d = if r.y < top { r.y - top } else if r.bottom() > bot { r.bottom() - bot } else { 0.0 };
            if d != 0.0 {
                self.scroll = (self.scroll + d).clamp(0.0, max);
                l = self.layout_n(Some(&*g), v, area);
            }
        }
        g.clip(area);
        self.draw_all(g, v, &l, hover);
        g.unclip();
        l
    }

    fn ring(&self, t: Target) -> bool {
        self.focus_visible && self.focus == t
    }

    fn draw_all(&self, g: &mut Gfx, v: &WorldStatusView, l: &PanelLayout, hover: Option<(f32, f32)>) {
        let area = l.area;
        let wide = area.w >= WIDE_MIN;
        let inner = (area.w - 2.0 * PAD).max(40.0);
        let colw = if wide { ((inner - PAD) / 2.0).max(40.0) } else { inner };
        let ys = -self.scroll;
        let lx = area.x + PAD;
        let rx = if wide { lx + colw + PAD } else { lx };
        g.text_in("Environment", Rect::new(lx, area.y + 20.0 + ys, colw, 40.0), T_TITLE, Weight::Semibold, IVORY, Align::Left);
        g.text_in("Where the studio stages your character.", Rect::new(lx, area.y + 58.0 + ys, colw, 28.0), T_CAPTION + 2.0, Weight::Regular, MIST_DIM, Align::Left);
        if let (Some(b), Some(r)) = (l.banner, &v.refusal) {
            draw_refusal_banner(g, b, r);
        }
        let hov = |r: &Rect| hover.is_some_and(|(x, y)| r.contains(x, y));
        for (e, r) in l.cards.iter() {
            let dim = !v.phase.can_select() && self.env.selected() != *e;
            let card = CardView { env: *e, role: Role::of(*e), lock: v.env_lock(*e), entry: EntryState::from_host(v.entry_available) };
            self.env.draw_card_view(g, *r, &card, hov(r) && !dim, self.ring(Target::Card(*e)));
            if dim {
                g.rrect(*r, RADIUS, GRAPHITE.with_alpha(90));
            }
        }
        let p = self.primary_n(v);
        let (fill, fg) = match p {
            Err(_) => (STEEL, MIST_DIM),
            Ok(PanelAction::Leave) => (DANGER.faded(0.85), IVORY),
            Ok(_) => (CHAMPAGNE, GRAPHITE),
        };
        g.rrect(l.primary, RADIUS, fill);
        if self.ring(Target::Primary) {
            g.stroke(l.primary, RADIUS, 3.0, IVORY);
        }
        g.text_in(&self.primary_text(v), l.primary, T_BODY, Weight::Semibold, fg, Align::Center);

        // WORLD STATUS
        let sy = l.phase.y - 44.0;
        g.text_in("WORLD STATUS", Rect::new(rx, sy, colw, 40.0), T_SECTION, Weight::Semibold, IVORY, Align::Left);
        draw_phase(g, l.phase, v);
        for ((_, r), f) in l.facets.iter().zip(&v.facets) {
            draw_facet(g, *r, f);
        }
        if v.facets.is_empty() {
            g.text_in("No world settings have been reported.", Rect::new(rx, l.phase.bottom() + GAP, colw, 32.0), T_CAPTION + 2.0, Weight::Regular, MIST_DIM, Align::Left);
        }
        if let Some(r) = l.notes {
            g.rrect(r, RADIUS, SLATE);
            g.text_in("Notes", Rect::new(r.x + 18.0, r.y + 6.0, r.w - 36.0, 26.0), T_CAPTION + 1.0, Weight::Semibold, MIST, Align::Left);
            let mut y = r.y + 32.0;
            for n in &v.notes {
                g.circle(r.x + 24.0, y + 10.0, 3.0, MIST_DIM);
                let h = g.paragraph(n, Rect::new(r.x + 40.0, y, r.w - 56.0, 80.0), T_CAPTION + 1.0, Weight::Regular, MIST, 3);
                y += h + 6.0;
            }
        }
        if let (Some(b), Some(rec)) = (l.recovery, &v.recovery) {
            self.draw_recovery(g, b, rec, l);
        }
    }

    fn draw_recovery(&self, g: &mut Gfx, b: Rect, rec: &RecoveryView, l: &PanelLayout) {
        g.rrect(b, RADIUS, DANGER.faded(0.16));
        g.stroke(b, RADIUS, 2.0, DANGER);
        icon(g, Icon::Lock, b.x + 30.0, b.y + 30.0, 26.0, DANGER);
        let tw = (b.w - 56.0).max(1.0);
        let mut y = b.y + 14.0;
        let h = g.paragraph(&rec.headline(), Rect::new(b.x + 50.0, y, (tw - 22.0).max(1.0), 90.0), T_CAPTION + 4.0, Weight::Semibold, IVORY, 3);
        y += h + 6.0;
        if !rec.message.is_empty() {
            let h = g.paragraph(&rec.message, Rect::new(b.x + 28.0, y, tw, 100.0), T_CAPTION + 1.0, Weight::Regular, MIST, 4);
            y += h + 6.0;
        }
        if let (Some(n), None) = (rec.retry_note.as_deref().filter(|n| !n.is_empty()), l.keep) {
            let h = g.paragraph(n, Rect::new(b.x + 28.0, y, tw, 100.0), T_CAPTION + 1.0, Weight::Semibold, WARNING, 3);
            y += h + 6.0;
        }
        if let (Some(keep), Some(yes)) = (l.keep, l.confirm_discard) {
            g.paragraph(discard_warning(rec), Rect::new(b.x + 28.0, y, tw, 100.0), T_CAPTION + 1.0, Weight::Regular, WARNING, 4);
            button(g, keep, CONFIRM_KEEP_LABEL, true, self.ring(Target::ConfirmKeep), false);
            button(g, yes, CONFIRM_DISCARD_LABEL, true, self.ring(Target::ConfirmDiscard), true);
        } else {
            if let Some(r) = l.retry {
                // constructive role: the champagne fill of the other safe primary action (Discard is the danger colour)
                let (fill, fg) = if rec.can_retry { (CHAMPAGNE, GRAPHITE) } else { (STEEL, MIST_DIM) };
                g.rrect(r, RADIUS, fill);
                if self.ring(Target::Retry) {
                    g.stroke(r, RADIUS, 3.0, IVORY);
                }
                g.text_in(RETRY_LABEL, r, T_BODY, Weight::Semibold, fg, Align::Center);
            }
            if let Some(r) = l.discard {
                button(g, r, DISCARD_LABEL, rec.can_discard, self.ring(Target::Discard), true);
            }
        }
    }
}

fn draw_phase(g: &mut Gfx, r: Rect, v: &WorldStatusView) {
    g.rrect(r, RADIUS, SLATE);
    let c = v.phase.colour();
    g.circle(r.x + 26.0, r.y + r.h / 2.0, 7.0, c);
    let lab = format!("Studio: {}", v.phase.label());
    g.text_in(&lab, Rect::new(r.x + 44.0, r.y, r.w * 0.5, r.h), T_BODY, Weight::Semibold, c, Align::Left);
    g.text_in("Only read-back values count", Rect::new(r.x + r.w * 0.5, r.y, r.w * 0.5 - 18.0, r.h), T_CAPTION, Weight::Regular, MIST_DIM, Align::Right);
}

fn button(g: &mut Gfx, r: Rect, text: &str, enabled: bool, ring: bool, danger: bool) {
    let (fill, fg) = if !enabled { (STEEL, MIST_DIM) } else if danger { (DANGER.faded(0.8), IVORY) } else { (STEEL_HI, IVORY) };
    g.rrect(r, RADIUS, fill);
    if ring {
        g.stroke(r, RADIUS, 3.0, CHAMPAGNE);
    }
    g.text_in(text, r, T_BODY, Weight::Semibold, fg, Align::Center);
}

fn verdict_colour(v: Verdict) -> crate::canvas::Color {
    match v {
        Verdict::Matches => SUCCESS,
        Verdict::Differs => DANGER,
        Verdict::NotVerified => WARNING,
    }
}

fn draw_facet(g: &mut Gfx, r: Rect, f: &FacetStatusView) {
    let v = f.verdict();
    g.rrect(r, RADIUS, if v == Verdict::Differs { DANGER.faded(0.16) } else { SLATE });
    if v == Verdict::Differs {
        g.stroke(r, RADIUS, 2.0, DANGER);
    }
    let pad = 16.0;
    g.text_in(f.facet.label(), Rect::new(r.x + pad, r.y + 8.0, r.w * 0.4, 30.0), T_SECTION - 2.0, Weight::Semibold, IVORY, Align::Left);
    let al = f.availability.label();
    let aw = g.text_w(al, T_CAPTION, Weight::Semibold) + 26.0;
    let pill = Rect::new(r.right() - aw - pad, r.y + 10.0, aw, 28.0);
    let ac = f.availability.colour();
    g.rrect(pill, 14.0, ac.faded(0.2));
    g.text_in(al, pill, T_CAPTION, Weight::Semibold, ac, Align::Center);
    let cw = (r.w - 2.0 * pad) / 3.0;
    let vals = [("ORIGINAL", f.original_text(), f.original.is_some()), ("STUDIO", f.studio_text(), f.studio.is_some()), ("ACTUAL", f.actual_text(), v != Verdict::NotVerified)];
    for (i, (cap, val, known)) in vals.iter().enumerate() {
        let x = r.x + pad + i as f32 * cw;
        g.text_in(cap, Rect::new(x, r.y + 42.0, cw - 8.0, 20.0), T_CAPTION - 2.0, Weight::Semibold, MIST_DIM, Align::Left);
        let c = if i == 2 {
            verdict_colour(v)
        } else if *known {
            IVORY
        } else {
            MIST_DIM
        };
        g.text_in(val, Rect::new(x, r.y + 62.0, cw - 8.0, 28.0), T_BODY, Weight::Semibold, c, Align::Left);
    }
    g.text_in(f.verdict_text(), Rect::new(r.x + pad, r.y + 90.0, r.w - 2.0 * pad, 24.0), T_CAPTION, Weight::Semibold, verdict_colour(v), Align::Left);
    let detail = detail_of(f);
    if !detail.is_empty() {
        g.paragraph(&detail, Rect::new(r.x + pad, r.y + FACET_BASE_H - 2.0, (r.w - 2.0 * pad).max(1.0), 80.0), T_CAPTION, Weight::Regular, MIST_DIM, 3);
    }
}
