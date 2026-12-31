//! The environment selector of the Wardrobe Studio (UI-SPEC 10b): which staging place the player picks, with an
//! evidence-based availability for each, and the fail-closed message when entry is refused.
//!
//! Availability comes from `cac_core::Environment::availability()` (the single source of truth); this module adds
//! only presentation (role, purpose, layout). A locked entry shows its reason and can be focused but never
//! selected, and no coordinates or places are invented here. The refusal is a plain input struct
//! (`EntryRefusal`): this file does not depend on how the gate decides.

use cac_core::{Availability, Environment};

use crate::canvas::Rect;
use crate::gfx::{Align, Gfx};
use crate::icons::{icon, Icon};
use crate::text::Weight;
use crate::theme::*;

/// The fail-closed entry message, verbatim.
pub const REFUSAL_MESSAGE: &str = "Unable to enter Wardrobe Studio: game state could not be verified.";

/// What the environment is FOR, shown as a small pill. Fixed per environment (UI-SPEC 10b table).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    PreferredDefault,
    Scenic,
    NeutralStage,
    Fallback,
    DevelopmentOnly,
}

impl Role {
    pub fn of(e: Environment) -> Role {
        match e {
            Environment::DressingRoom => Role::PreferredDefault,
            Environment::DogIsland => Role::Scenic,
            Environment::CharacterStudio => Role::NeutralStage,
            Environment::FloatingPlatform => Role::Fallback,
            Environment::CurrentLocation => Role::DevelopmentOnly,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Role::PreferredDefault => "Preferred default",
            Role::Scenic => "Scenic",
            Role::NeutralStage => "Neutral stage",
            Role::Fallback => "Fallback",
            Role::DevelopmentOnly => "Temporary, development",
        }
    }
}

/// One line of what the place is for, from the spec table.
pub fn purpose(e: Environment) -> &'static str {
    match e {
        Environment::DressingRoom => "Mirrors, neutral walls, warm light. Clothing and details without distraction.",
        Environment::DogIsland => "Sunny beach at noon. How clothing and skin look outdoors.",
        Environment::CharacterStudio => "Neutral stage with controlled lighting. Proportions, face shape, skin tone.",
        Environment::FloatingPlatform => "Clean floor and neutral background, no traffic. Fallback only.",
        Environment::CurrentLocation => "Stage where you stand. Freezes the clock; time of day unchanged. A development option, not the finished experience.",
    }
}

/// One selectable row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnvEntry {
    pub env: Environment,
    pub role: Role,
    pub availability: Availability,
}

impl EnvEntry {
    pub fn available(&self) -> bool {
        self.availability == Availability::Available
    }
    pub fn reason(&self) -> Option<&'static str> {
        match self.availability {
            Availability::Locked(r) => Some(r),
            Availability::Available => None,
        }
    }
}

/// All environments in priority order, with the availability the evidence supports today.
pub fn entries() -> Vec<EnvEntry> {
    Environment::ALL.iter().map(|e| EnvEntry { env: *e, role: Role::of(*e), availability: e.availability() }).collect()
}

/// A game-state signal the gate could not verify (a plain name such as "player present", with an optional why).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnverifiedSignal {
    pub name: String,
    pub detail: Option<String>,
}

/// What kind of refusal this is. The wording differs: a KNOWN-unsafe state is a plain reason the player can fix;
/// an UNVERIFIED state is the fail-closed message with the list of what could not be checked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RefusalKind {
    /// Game state could not be verified (the fail-closed default): headline plus the signal list.
    #[default]
    Unverified,
    /// A known reason (in a vehicle, earlier session not put back, record not saved...): only the reason is shown.
    Unsafe,
}

/// Shown for an `Unsafe` refusal that came without a reason.
pub const UNSAFE_FALLBACK: &str = "Cannot enter Wardrobe Studio right now.";

/// Why entry was refused. `reason` is the gate's own plain sentence; `signals` are the signals it could not
/// verify (used only for `Unverified`). All come from the caller.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EntryRefusal {
    pub kind: RefusalKind,
    pub reason: String,
    pub signals: Vec<UnverifiedSignal>,
}

impl EntryRefusal {
    /// A known-unsafe refusal: shows only `reason`.
    pub fn unsafe_state(reason: &str) -> EntryRefusal {
        EntryRefusal { kind: RefusalKind::Unsafe, reason: reason.to_string(), signals: vec![] }
    }
    /// An unverified refusal: the fail-closed headline, an optional reason and the signal list.
    pub fn unverified(reason: &str, signals: Vec<UnverifiedSignal>) -> EntryRefusal {
        EntryRefusal { kind: RefusalKind::Unverified, reason: reason.to_string(), signals }
    }
    /// The short reason the entry button shows after "Entry blocked: ": the gate's own reason for an Unsafe refusal, the
    /// first gate that could not be verified (and how many more) for an Unverified one.
    pub fn button_reason(&self) -> String {
        match (self.kind, self.signals.split_first()) {
            (RefusalKind::Unsafe, _) => self.headline().to_string(),
            (RefusalKind::Unverified, Some((first, []))) => format!("{} not verified", first.name),
            (RefusalKind::Unverified, Some((first, rest))) => format!("{} not verified (and {} more)", first.name, rest.len()),
            (RefusalKind::Unverified, None) => "game state not verified".to_string(),
        }
    }
    /// The big first line of the banner.
    pub fn headline(&self) -> &str {
        match self.kind {
            RefusalKind::Unverified => REFUSAL_MESSAGE,
            RefusalKind::Unsafe if self.reason.is_empty() => UNSAFE_FALLBACK,
            RefusalKind::Unsafe => &self.reason,
        }
    }
}

/// What the host knows about entering the selected environment right now (card-level, UI-SPEC 10b).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryState {
    /// The plain environment screen: no host information, the legacy "Available. Selected" line.
    Plain,
    /// The host has not verified game state: "Entry not verified".
    NotVerified,
    /// The host says entry will be refused.
    WillBeRefused,
    /// The host verified game state: entry is expected to work.
    Verified,
}

impl EntryState {
    /// From the host's `entry_available` (`None` = not verified).
    pub fn from_host(v: Option<bool>) -> EntryState {
        match v {
            None => EntryState::NotVerified,
            Some(false) => EntryState::WillBeRefused,
            Some(true) => EntryState::Verified,
        }
    }
}

/// The status line of an available card. Only a host that verified game state gets the plain "Available. Selected";
/// otherwise the selected card says what is not known (UI-SPEC 10b).
pub fn card_status(chosen: bool, entry: EntryState) -> &'static str {
    match (chosen, entry) {
        (false, _) => "Available",
        (true, EntryState::Plain | EntryState::Verified) => "Available. Selected",
        (true, EntryState::NotVerified) => "Selected. Entry not verified: game state has not been checked yet",
        (true, EntryState::WillBeRefused) => "Selected. Enter will be refused until game state can be verified",
    }
}

/// One card to draw: like `EnvEntry`, but the lock reason may be the host's own text, and the selected card can
/// carry the host's entry state.
#[derive(Clone, Debug)]
pub struct CardView {
    pub env: Environment,
    pub role: Role,
    /// `Some(reason)` when locked.
    pub lock: Option<String>,
    pub entry: EntryState,
}

impl CardView {
    pub fn from_entry(e: &EnvEntry) -> CardView {
        CardView { env: e.env, role: e.role, lock: e.reason().map(str::to_string), entry: EntryState::Plain }
    }
}

/// The most signals listed before "and N more".
pub const MAX_SIGNALS_SHOWN: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvKey {
    Up,
    Down,
    Accept,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvEvent {
    /// The choice changed (and is to be remembered by the caller).
    Selected(Environment),
    /// The player asked to enter the chosen environment.
    Enter(Environment),
    /// A locked entry was focused or clicked: nothing changed; the reason is on screen.
    LockedFocus(Environment),
}

#[derive(Clone, Debug, Default)]
pub struct EnvLayout {
    pub banner: Option<Rect>,
    pub cards: Vec<(Environment, Rect)>,
    pub enter: Rect,
    pub area: Rect,
}

impl EnvLayout {
    pub fn card_at(&self, x: f32, y: f32) -> Option<Environment> {
        self.cards.iter().find(|(_, r)| r.contains(x, y)).map(|(e, _)| *e)
    }
}

pub const CARD_H: f32 = 144.0;
pub const CARD_GAP: f32 = 12.0;
const BANNER_LINE: f32 = 28.0;

/// The selector's state: the chosen environment (always an available one), the focused row and a pending refusal.
#[derive(Clone, Debug)]
pub struct EnvironmentScreen {
    selected: Environment,
    focus: usize,
    pub refusal: Option<EntryRefusal>,
}

impl Default for EnvironmentScreen {
    fn default() -> Self {
        EnvironmentScreen::new(None)
    }
}

impl EnvironmentScreen {
    /// `remembered` is the player's last choice; it is honoured only while that environment is still available,
    /// otherwise the first available one (in priority order) is chosen.
    pub fn new(remembered: Option<Environment>) -> EnvironmentScreen {
        let all = entries();
        let pick = remembered
            .filter(|e| e.availability() == Availability::Available)
            .or_else(|| all.iter().find(|e| e.available()).map(|e| e.env))
            .unwrap_or(Environment::CurrentLocation);
        let focus = all.iter().position(|e| e.env == pick).unwrap_or(0);
        EnvironmentScreen { selected: pick, focus, refusal: None }
    }

    pub fn selected(&self) -> Environment {
        self.selected
    }

    /// Moves the focus to `e` without choosing it (a locked card can be focused).
    pub fn set_focus(&mut self, e: Environment) {
        if let Some(i) = Environment::ALL.iter().position(|x| *x == e) {
            self.focus = i;
        }
    }

    pub fn focused(&self) -> Environment {
        Environment::ALL[self.focus.min(Environment::ALL.len() - 1)]
    }

    pub fn can_enter(&self) -> bool {
        self.selected.availability() == Availability::Available
    }

    /// Chooses an environment. A locked one is refused with its reason and nothing changes.
    pub fn select(&mut self, e: Environment) -> Result<(), &'static str> {
        match e.availability() {
            Availability::Available => {
                self.selected = e;
                self.focus = Environment::ALL.iter().position(|x| *x == e).unwrap_or(self.focus);
                Ok(())
            }
            Availability::Locked(r) => Err(r),
        }
    }

    /// Chooses `e` without consulting core's static table (the host's availability decides; see the studio panel).
    pub fn force_select(&mut self, e: Environment) {
        self.selected = e;
        self.focus = Environment::ALL.iter().position(|x| *x == e).unwrap_or(self.focus);
    }

    /// Records a refused entry (or clears it with `None`). Choosing another environment also clears it.
    pub fn set_refusal(&mut self, r: Option<EntryRefusal>) {
        self.refusal = r;
    }

    fn event_for_focus(&mut self, accept: bool) -> Option<EnvEvent> {
        let e = self.focused();
        match self.select(e) {
            Ok(()) => {
                self.refusal = None;
                Some(if accept { EnvEvent::Enter(e) } else { EnvEvent::Selected(e) })
            }
            Err(_) => Some(EnvEvent::LockedFocus(e)),
        }
    }

    /// Keyboard and controller: up and down move the focus (and choose an available entry as they pass it, so a
    /// controller needs no extra press), Accept enters the chosen environment.
    pub fn key(&mut self, k: EnvKey) -> Option<EnvEvent> {
        let n = Environment::ALL.len();
        match k {
            EnvKey::Up => {
                self.focus = (self.focus + n - 1) % n;
                self.event_for_focus(false)
            }
            EnvKey::Down => {
                self.focus = (self.focus + 1) % n;
                self.event_for_focus(false)
            }
            EnvKey::Accept => {
                if self.focused() != self.selected {
                    // accept on a different row chooses it first; entering is a second, deliberate press
                    return self.event_for_focus(false);
                }
                if self.can_enter() {
                    Some(EnvEvent::Enter(self.selected))
                } else {
                    Some(EnvEvent::LockedFocus(self.selected))
                }
            }
        }
    }

    /// A click at a point of the canvas (design units).
    pub fn click(&mut self, l: &EnvLayout, x: f32, y: f32) -> Option<EnvEvent> {
        if l.enter.contains(x, y) && self.can_enter() {
            return Some(EnvEvent::Enter(self.selected));
        }
        let e = l.card_at(x, y)?;
        self.focus = Environment::ALL.iter().position(|v| *v == e).unwrap_or(self.focus);
        self.event_for_focus(false)
    }

    /// Height the refusal banner needs (design units), 0 without a refusal. `g` measures wrapping; without it a
    /// fixed estimate is used.
    fn banner_h(&self, g: Option<&Gfx<'_>>, area_w: f32) -> f32 {
        refusal_height(self.refusal.as_ref(), g, area_w)
    }

    pub fn layout(&self, g: Option<&Gfx<'_>>, area: Rect) -> EnvLayout {
        let top = area.y + 96.0;
        let bh = self.banner_h(g, area.w);
        let mut y = top;
        let banner = if bh > 0.0 {
            let r = Rect::new(area.x + PAD, y, area.w - 2.0 * PAD, bh);
            y += bh + CARD_GAP;
            Some(r)
        } else {
            None
        };
        let mut cards = vec![];
        for e in Environment::ALL {
            cards.push((e, Rect::new(area.x + PAD, y, area.w - 2.0 * PAD, CARD_H)));
            y += CARD_H + CARD_GAP;
        }
        let enter = Rect::new(area.x + PAD, y + 4.0, area.w - 2.0 * PAD, 64.0);
        EnvLayout { banner, cards, enter, area }
    }

    pub fn draw(&self, g: &mut Gfx, area: Rect, hover: Option<Environment>, pad: bool) -> EnvLayout {
        let l = self.layout(Some(&*g), area);
        g.text_in("Environment", Rect::new(area.x + PAD, area.y + 20.0, area.w - 2.0 * PAD, 40.0), T_TITLE, Weight::Semibold, IVORY, Align::Left);
        g.text_in("Where the studio stages your character. Your choice is remembered.", Rect::new(area.x + PAD, area.y + 58.0, area.w - 2.0 * PAD, 28.0), T_CAPTION + 2.0, Weight::Regular, MIST_DIM, Align::Left);
        if let (Some(b), Some(r)) = (l.banner, &self.refusal) {
            self.draw_banner(g, b, r);
        }
        for ((e, r), entry) in l.cards.iter().zip(entries()) {
            self.draw_card(g, *r, &entry, hover == Some(*e), pad);
        }
        // the enter button
        let ok = self.can_enter();
        let (fill, fg) = if ok { (CHAMPAGNE, GRAPHITE) } else { (STEEL, MIST_DIM) };
        g.rrect(l.enter, RADIUS, fill);
        let txt = if ok { format!("Enter Wardrobe Studio: {}", self.selected.name()) } else { "Choose an available environment".to_string() };
        g.text_in(&txt, l.enter, T_BODY, Weight::Semibold, fg, Align::Center);
        if pad {
            g.text_in("A  choose / enter     B  back", Rect::new(area.x, l.enter.bottom() + 8.0, area.w, 24.0), T_CAPTION, Weight::Regular, MIST_DIM, Align::Center);
        }
        l
    }

    fn draw_banner(&self, g: &mut Gfx, b: Rect, r: &EntryRefusal) {
        draw_refusal_banner(g, b, r);
    }

    fn draw_card(&self, g: &mut Gfx, r: Rect, e: &EnvEntry, hover: bool, pad: bool) {
        self.draw_card_ring(g, r, e, hover, e.env == self.focused() && pad);
    }

    /// Draws one card; `ring` draws the focus ring (the caller decides when focus is visible).
    pub fn draw_card_ring(&self, g: &mut Gfx, r: Rect, e: &EnvEntry, hover: bool, ring: bool) {
        self.draw_card_view(g, r, &CardView::from_entry(e), hover, ring);
    }

    /// Draws a card from a `CardView` (the host's availability and entry state).
    pub fn draw_card_view(&self, g: &mut Gfx, r: Rect, e: &CardView, hover: bool, ring: bool) {
        let chosen = e.env == self.selected;
        let avail = e.lock.is_none();
        g.shadow(r, RADIUS, 12.0, 4.0, GRAPHITE.with_alpha(110));
        g.rrect(r, RADIUS, if chosen { SLATE_HI } else if hover && avail { STEEL } else { SLATE });
        if chosen {
            g.stroke(r, RADIUS, 2.0, CHAMPAGNE);
        } else if ring {
            g.stroke(r, RADIUS, 3.0, CHAMPAGNE.faded(0.7));
        } else if hover {
            g.stroke(r, RADIUS, 1.5, STEEL_HI);
        }
        let (name_c, body_c) = if avail { (IVORY, MIST) } else { (MIST, MIST_DIM) };
        let role = e.role.label();
        let rw = g.text_w(role, T_CAPTION, Weight::Semibold) + 28.0;
        let pill = Rect::new(r.right() - rw - 20.0, r.y + 16.0, rw, 30.0);
        let (pf, pc) = match e.role {
            Role::PreferredDefault => (CHAMPAGNE.faded(0.2), CHAMPAGNE_HI),
            Role::DevelopmentOnly => (WARNING.faded(0.18), WARNING),
            _ => (STEEL, MIST),
        };
        g.rrect(pill, 15.0, pf);
        g.text_in(role, pill, T_CAPTION, Weight::Semibold, pc, Align::Center);
        g.text_in(e.env.name(), Rect::new(r.x + 24.0, r.y + 12.0, r.w - rw - 70.0, 38.0), T_SECTION, Weight::Semibold, name_c, Align::Left);
        g.paragraph(purpose(e.env), Rect::new(r.x + 24.0, r.y + 52.0, r.w - 48.0, 44.0), T_CAPTION + 1.0, Weight::Regular, body_c, 2);
        // status line: availability with its reason, and for the selected card what the host knows about entry
        let plain = e.entry == EntryState::Plain;
        let sy = if plain { r.bottom() - 34.0 } else { r.y + 100.0 };
        match &e.lock {
            None => {
                let txt = card_status(chosen, e.entry);
                let (dot, col) = if chosen && matches!(e.entry, EntryState::NotVerified | EntryState::WillBeRefused) { (WARNING, WARNING) } else { (SUCCESS, SUCCESS) };
                g.circle(r.x + 34.0, sy + 13.0, 6.0, dot);
                if plain {
                    g.text_in(txt, Rect::new(r.x + 50.0, sy, r.w - 70.0, 26.0), T_CAPTION + 1.0, Weight::Semibold, col, Align::Left);
                } else {
                    g.paragraph(txt, Rect::new(r.x + 50.0, sy + 3.0, r.w - 70.0, 44.0), T_CAPTION, Weight::Semibold, col, 2);
                }
            }
            Some(reason) => {
                icon(g, Icon::Lock, r.x + 34.0, sy + 13.0, 18.0, WARNING);
                let lw = g.text_w("Locked", T_CAPTION + 1.0, Weight::Semibold) + 14.0;
                g.text_in("Locked", Rect::new(r.x + 50.0, sy, lw, 26.0), T_CAPTION + 1.0, Weight::Semibold, WARNING, Align::Left);
                g.text_in(reason, Rect::new(r.x + 50.0 + lw, sy, r.w - 70.0 - lw, 26.0), T_CAPTION + 1.0, Weight::Regular, MIST_DIM, Align::Left);
            }
        }
    }
}

/// Height a refusal banner needs (design units), 0 without a refusal. `g` measures wrapping; without it a fixed
/// estimate is used.
pub fn refusal_height(r: Option<&EntryRefusal>, g: Option<&Gfx<'_>>, area_w: f32) -> f32 {
    let Some(r) = r else { return 0.0 };
    let text_w = area_w - 2.0 * PAD - 90.0;
    let lines = |s: &str, size: f32, w: Weight, max: usize| g.map_or(2, |g| g.wrapped_lines(s, text_w, size, w, max));
    let msg = lines(r.headline(), T_CAPTION + 4.0, Weight::Semibold, 3) as f32 * (T_CAPTION + 4.0) * 1.3;
    if r.kind == RefusalKind::Unsafe {
        return 14.0 + msg.max(BANNER_LINE) + 14.0;
    }
    let reason = if r.reason.is_empty() { 0.0 } else { lines(&r.reason, T_CAPTION + 2.0, Weight::Regular, 3) as f32 * (T_CAPTION + 2.0) * 1.3 + 6.0 };
    let shown = r.signals.len().min(MAX_SIGNALS_SHOWN);
    let more = usize::from(r.signals.len() > MAX_SIGNALS_SHOWN);
    let list = if r.signals.is_empty() { 1 } else { shown + more + 1 };
    14.0 + msg.max(BANNER_LINE) + 4.0 + reason + list as f32 * 26.0 + 14.0
}

/// The danger-coloured entry banner. Known-unsafe: just the reason. Unverified: the fixed headline, the gate's
/// reason and the signals it could not verify.
pub fn draw_refusal_banner(g: &mut Gfx, b: Rect, r: &EntryRefusal) {
    g.rrect(b, RADIUS, DANGER.faded(0.16));
    g.stroke(b, RADIUS, 2.0, DANGER);
    icon(g, Icon::Lock, b.x + 34.0, b.y + 34.0, 28.0, DANGER);
    let tx = Rect::new(b.x + 70.0, b.y + 14.0, b.w - 90.0, 80.0);
    let used = g.paragraph(r.headline(), tx, T_CAPTION + 4.0, Weight::Semibold, IVORY, 3);
    if r.kind == RefusalKind::Unsafe {
        return;
    }
    let mut y = b.y + 14.0 + used.max(BANNER_LINE) + 4.0;
    if !r.reason.is_empty() {
        let h = g.paragraph(&r.reason, Rect::new(b.x + 70.0, y, b.w - 90.0, 78.0), T_CAPTION + 2.0, Weight::Regular, MIST, 3);
        y += h + 6.0;
    }
    if r.signals.is_empty() {
        g.text_in("No signal list was given.", Rect::new(b.x + 70.0, y, b.w - 90.0, 24.0), T_CAPTION + 1.0, Weight::Regular, MIST_DIM, Align::Left);
        return;
    }
    g.text_in("Could not be verified:", Rect::new(b.x + 70.0, y, b.w - 90.0, 24.0), T_CAPTION + 1.0, Weight::Semibold, WARNING, Align::Left);
    y += 26.0;
    for s in r.signals.iter().take(MAX_SIGNALS_SHOWN) {
        g.circle(b.x + 82.0, y + 12.0, 3.0, WARNING);
        let line = match &s.detail {
            Some(d) if !d.is_empty() => format!("{}: {}", s.name, d),
            _ => s.name.clone(),
        };
        g.text_in(&line, Rect::new(b.x + 96.0, y, b.w - 116.0, 24.0), T_CAPTION + 1.0, Weight::Regular, MIST, Align::Left);
        y += 26.0;
    }
    if r.signals.len() > MAX_SIGNALS_SHOWN {
        let n = r.signals.len() - MAX_SIGNALS_SHOWN;
        g.text_in(&format!("and {n} more"), Rect::new(b.x + 96.0, y, b.w - 116.0, 24.0), T_CAPTION + 1.0, Weight::Regular, MIST_DIM, Align::Left);
    }
}
