//! State shared by the UI (overlay thread) and the DLL tick (game script thread). One process, one copy: both crates
//! link this one. The UI writes choices; the DLL reads them, applies them, and publishes what it found (own values,
//! availability, controls let go).

use std::sync::{Mutex, MutexGuard};

use crate::{set_position, set_size, Kind, Overrides};

/// A character's own body, read from the title before any write of ours.
#[derive(Clone, Debug, PartialEq)]
pub struct Body {
    pub model: u64,
    /// `None` = not known.
    pub female: Option<bool>,
    pub base: Vec<(u32, f32)>,
    pub size: Option<f32>,
}

pub struct Shared {
    /// The feature is on (config) and every game Site matched. False: the UI keeps its locked rows.
    pub enabled: bool,
    /// Why not enabled / not ready, for the UI banner and the log.
    pub reason: String,
    /// A target ped stands and its store was found: the sliders work.
    pub ready: bool,
    /// The character the choices belong to (model key), 0 = none yet.
    pub model: u64,
    /// That character's sex, `None` = not known.
    pub female: Option<bool>,
    /// The own body of every character that stood in the menu this session.
    pub bodies: Vec<Body>,
    /// The character's own DOF values (read from the target before any write of ours).
    pub base: Vec<(u32, f32)>,
    pub own_size: Option<f32>,
    pub ov: Overrides,
    /// Bumped by every UI change; the DLL compares to know the file needs saving and the hold needs a retry.
    pub rev: u64,
    /// DOF ids moved by the UI since the DLL looked (the DLL resets their hold, "retry").
    pub moved: Vec<u32>,
    /// Controls the hold let go (published by the DLL).
    pub let_go: Vec<u32>,
    /// The choices changed from outside the UI (a file loaded): the UI redraws.
    pub loaded_rev: u64,
    /// A chosen size below the floor shows at the floor for now: why, for the size row (published by the DLL).
    pub size_held: Option<&'static str>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    enabled: false,
    reason: String::new(),
    ready: false,
    model: 0,
    female: None,
    bodies: Vec::new(),
    base: Vec::new(),
    own_size: None,
    ov: Overrides::new(),
    rev: 0,
    moved: Vec::new(),
    let_go: Vec::new(),
    loaded_rev: 0,
    size_held: None,
});

/// Locks the state (a poisoned lock is taken over: the data is plain values).
pub fn lock() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(|e| e.into_inner())
}

/// For the UI: sliders are live.
pub fn available() -> bool {
    let s = lock();
    s.enabled && s.ready
}

pub fn base_value(s: &Shared, id: u32) -> f32 {
    s.base.iter().find(|(i, _)| *i == id).map_or(0.0, |(_, v)| *v)
}

/// For the tests that touch the one state.
#[cfg(test)]
pub(crate) static TEST_LOCK: Mutex<()> = Mutex::new(());

/// The own body of character `model`, once they stood in the menu.
pub fn body_of(model: u64) -> Option<Body> {
    lock().bodies.iter().find(|b| b.model == model).cloned()
}

/// UI: moves slider `idx` of `crate::SLIDERS` to `pos` (delta from the character's own value).
pub fn ui_set_slider(idx: usize, pos: f32) -> bool {
    let Some(sl) = crate::SLIDERS.get(idx) else { return false };
    let mut g = lock();
    if !(g.enabled && g.ready) {
        return false;
    }
    let base: Vec<(u32, f32)> = g.base.clone();
    let Some(kind) = crate::on_body(sl.kind, &base) else { return false };
    let b = move |id: u32| base.iter().find(|(i, _)| *i == id).map_or(0.0, |(_, v)| *v);
    let ok = set_position(kind, &b, &mut g.ov, pos);
    if ok {
        g.rev += 1;
        let ids = sl.kind.ids();
        g.moved.extend(ids);
    }
    ok
}

/// UI: every fat or every muscle slider at once (`pos`: their average, 0 = the character's own).
pub fn ui_set_mass(mass: crate::Mass, pos: f32) -> bool {
    let mut g = lock();
    if !(g.enabled && g.ready) {
        return false;
    }
    let base = g.base.clone();
    let ok = crate::set_mass(mass, &base, &mut g.ov, pos);
    if ok {
        g.rev += 1;
        g.moved.extend(crate::SLIDERS.iter().filter(|s| mass.has(s)).flat_map(|s| s.kind.ids()));
    }
    ok
}

/// UI: whole-body size (`None` = the character's own).
pub fn ui_set_size(v: Option<f32>) -> bool {
    let mut g = lock();
    if !(g.enabled && g.ready) {
        return false;
    }
    let own = g.own_size;
    let ok = set_size(&mut g.ov, v, own);
    if ok {
        g.rev += 1;
    }
    ok
}

/// UI: every slider and the size back to the character's own.
pub fn ui_reset_all() {
    let mut g = lock();
    if !(g.enabled && g.ready) {
        return;
    }
    let ids: Vec<u32> = g.ov.ctl.iter().map(|(i, _)| *i).collect();
    g.ov = Overrides::new();
    g.moved.extend(ids);
    g.rev += 1;
}

/// UI: puts the choices of a body preset in place of the current ones. A value the character has anyway is no choice.
/// Controls the preset leaves out go back to the character's own (and are let go of, "retry").
pub fn ui_apply(ov: &Overrides) -> bool {
    let mut g = lock();
    if !(g.enabled && g.ready) {
        return false;
    }
    let mut next = Overrides::new();
    // the files keep four decimals
    let same = |a: f32, b: f32| (a - b).abs() <= 2e-4;
    for (id, v) in &ov.ctl {
        if !same(*v, base_value(&g, *id)) {
            next.set(*id, Some(*v));
        }
    }
    let own = g.own_size;
    set_size(&mut next, ov.size.filter(|v| !own.is_some_and(|o| same(o, *v))), own);
    let ids: Vec<u32> = g.ov.ctl.iter().chain(next.ctl.iter()).map(|(i, _)| *i).collect();
    g.moved.extend(ids);
    g.ov = next;
    g.rev += 1;
    true
}

/// A slider's position and range for drawing: `(pos, lo, hi)`.
pub fn slider_view(s: &Shared, kind: Kind) -> (f32, f32, f32) {
    let b = |id: u32| base_value(s, id);
    let (lo, hi) = crate::range(kind, &b);
    (crate::position(kind, &b, &s.ov), lo, hi)
}
