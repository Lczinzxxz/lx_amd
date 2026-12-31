//! The wardrobe engine: turns a request (wear a piece, take one off, apply a whole look) into small
//! steps against a `Game`, one phase per frame, so the game thread is never blocked.
//!
//! Rules that keep the character safe:
//! - Only pieces the catalog knows are ever taken off by the engine. The body, head and base
//!   components the game keeps in the same list are not in the catalog, so they are never removed
//!   (the invisible-player bug of the Vicky mod came from losing exactly those). A piece the catalog
//!   does not know is put on but never replaced or removed by the engine.
//! - Make before break: a new piece is loaded first, then put on, and only when it shows as worn is what
//!   it replaces taken off. If it never loads, or the equip fails, the old piece was never touched, so a
//!   category is never bare, not even for a frame (the one exception is the same item id in another
//!   pack: the game removes by item id, so the old one has to go first).
//! - A task can be cancelled (`Task::cancel_handle`) until it has made its first visible change, that is
//!   while it is only loading; after that it runs to the end, a few frames.
//! - Wearing a piece takes off what the player wears of the same non-empty catalog category;
//!   applying a look takes off only what the look does not have.
//! - A fault from the game aborts the task at once with no further call (the first fault of
//!   `body`/`worn` counts, even when the other call answers differently).
//! - `NotReady` from the game is waited out, not treated as a failure.
//! - One failed piece does not stop the others; every failure is reported with its reason.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::appearance::Appearance;
use crate::catalog::{Catalog, Gender};
use crate::game::{Game, GameError};
use crate::jobs::Step;
use crate::outfit::{Outfit, Piece};

/// Frames to wait for a piece's files (6 s at 60 fps; Kerosene gives up at the same time).
pub const LOAD_FRAMES: u32 = 360;
/// Frames between asking the game again while a piece has not loaded.
pub const REREQUEST_EVERY: u32 = 60;
/// Frames for a change to show in the worn list.
pub const SETTLE_FRAMES: u32 = 180;
/// Refusals of one equip call before giving up.
pub const EQUIP_TRIES: u32 = 3;

#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Wear(Piece),
    TakeOff(u32),
    Apply(Appearance),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subject {
    Item(u32),
    Slider(u32),
    Height,
    Model,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    Game(GameError),
    /// The piece's files did not load in time.
    NotLoaded,
    /// The game took the piece but it did not show up as worn.
    NotWorn,
    /// The piece is still worn after the game was asked to remove it.
    StillWorn,
    /// The engine only removes pieces the catalog knows.
    NotInCatalog,
    /// The piece is made for the other body.
    WrongGender,
    /// This engine does not handle it yet.
    Ignored,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub subject: Subject,
    pub why: Why,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub removed: Vec<u32>,
    pub worn: Vec<Piece>,
    pub failed: Vec<Failure>,
    /// A fault from the game stopped the task; the caller should switch the feature off.
    pub aborted: bool,
    /// The task was cancelled before it changed anything visible.
    pub cancelled: bool,
    /// The plan found the character already wearing everything wanted: no piece was loaded, put on or
    /// taken off. (Sliders and height do not count: they are not pieces.) Together with no failures this
    /// is the engine's "the game matches" answer, which the try-on session uses to verify a restore.
    pub unchanged: bool,
    /// How long the game took, in frames of the caller's pump, from the request to the effect being seen: the
    /// measurement the grace period of the try-on session should be based on once the real game is observed.
    pub latencies: Vec<Latency>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Latency {
    pub item: u32,
    pub kind: LatencyKind,
    pub frames: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LatencyKind {
    /// Equip accepted until the piece shows as worn.
    EquipToWorn,
    /// Take-off accepted until the piece is gone.
    RemoveToAbsent,
    /// Request until the piece is resident.
    Load,
}

#[derive(Debug)]
enum Action {
    /// Ask for the piece's files and wait until they are loaded.
    Load { piece: Piece, asked: bool, frames: u32, group: u32 },
    /// Take a known piece off, then wait until it is gone. `group` 0 = independent.
    TakeOff { item: u32, asked: bool, frames: u32, group: u32 },
    /// Put a loaded piece on, then wait until it shows as worn.
    /// `unless`: skip when that piece is already worn; set only on a rollback, which puts the old piece back
    /// when its replacement did not arrive (and then reports nothing as worn).
    Equip { piece: Piece, equipped: bool, refused: u32, frames: u32, group: u32, unless: Option<Piece> },
    Slider(u32, f32),
    Height(f32),
}

impl Action {
    fn group(&self) -> u32 {
        match self {
            Action::Load { group, .. } | Action::TakeOff { group, .. } | Action::Equip { group, .. } => *group,
            _ => 0,
        }
    }
}

#[derive(Debug)]
struct Run {
    actions: VecDeque<Action>,
    report: Report,
    /// An action that changes the character has begun: from here the task runs to its end.
    visible: bool,
}

/// One request and, once it has started, its progress.
#[derive(Debug)]
pub struct Task {
    request: Option<Request>,
    run: Option<Run>,
    cancel: Arc<AtomicBool>,
}

/// Cancels its task from any thread; idempotent. Honoured only before the task's first visible change.
#[derive(Clone, Debug)]
pub struct CancelHandle(Arc<AtomicBool>);

impl CancelHandle {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl Task {
    pub fn new(request: Request) -> Task {
        Task { request: Some(request), run: None, cancel: Arc::new(AtomicBool::new(false)) }
    }

    pub fn cancel_handle(&self) -> CancelHandle {
        CancelHandle(self.cancel.clone())
    }
}

pub struct Engine {
    catalog: Arc<Catalog>,
}

/// What a frame of one action decided.
enum Frame {
    /// Waiting on the game; same action next frame.
    Wait,
    /// A step finished; same action, next step, next frame.
    Phase,
    /// The action is finished (or failed); the next one starts next frame.
    Next,
    /// The action failed and the rest of its group depends on it: drop them.
    Abandon,
}

fn load(piece: Piece, group: u32) -> Action {
    Action::Load { piece, asked: false, frames: 0, group }
}

fn equip(piece: Piece, group: u32) -> Action {
    Action::Equip { piece, equipped: false, refused: 0, frames: 0, group, unless: None }
}

fn take_off(item: u32, group: u32) -> Action {
    Action::TakeOff { item, asked: false, frames: 0, group }
}

/// The first fault wins, then any other error.
fn worse(a: GameError, b: GameError) -> GameError {
    if matches!(b, GameError::Fault(_)) && !matches!(a, GameError::Fault(_)) {
        b
    } else {
        a
    }
}

impl Engine {
    pub fn new(catalog: Arc<Catalog>) -> Engine {
        Engine { catalog }
    }

    /// The catalog category of a known item; `None` for unknown items and empty categories.
    fn category(&self, item: u32) -> Option<&str> {
        self.catalog.get(item).map(|i| i.category.as_str()).filter(|c| !c.is_empty())
    }

    /// Runs one frame of `task`. Call from the game thread (`Executor::pump`).
    pub fn step(&self, game: &mut dyn Game, task: &mut Task) -> Step<Report> {
        if task.cancel.load(Ordering::SeqCst) && task.run.as_ref().is_none_or(|r| !r.visible) {
            // Nothing visible has happened yet (the task never started, or is only loading): drop it.
            let mut report = task.run.take().map(|r| r.report).unwrap_or_default();
            report.cancelled = true;
            task.request = None;
            return Step::Done(report);
        }
        if task.run.is_none() {
            let request = task.request.take().expect("a task has a request until it starts");
            task.run = Some(self.plan(game, request));
        }
        let run = task.run.as_mut().expect("just planned");
        if run.report.aborted {
            return Step::Done(std::mem::take(&mut run.report));
        }
        let Some(action) = run.actions.front_mut() else {
            return Step::Done(std::mem::take(&mut run.report));
        };
        let group = action.group();
        if !matches!(action, Action::Load { .. }) {
            run.visible = true;
        }
        let result = match action {
            Action::TakeOff { item, asked, frames, .. } => Self::take_off_frame(game, &mut run.report, *item, asked, frames),
            Action::Load { piece, asked, frames, .. } => Self::load_frame(game, &mut run.report, *piece, asked, frames),
            Action::Equip { piece, equipped, refused, frames, unless, .. } => {
                Self::equip_frame(game, &mut run.report, *piece, equipped, refused, frames, *unless)
            }
            Action::Slider(id, v) => {
                if let Err(e) = game.set_body_slider(*id, *v) {
                    Self::fail(&mut run.report, Subject::Slider(*id), e);
                }
                Frame::Next
            }
            Action::Height(cm) => {
                if let Err(e) = game.set_height(*cm) {
                    Self::fail(&mut run.report, Subject::Height, e);
                }
                Frame::Next
            }
        };
        match result {
            Frame::Wait => Step::Wait,
            Frame::Phase => Step::Progress,
            Frame::Next => {
                run.actions.pop_front();
                Step::Progress
            }
            Frame::Abandon => {
                run.actions.pop_front();
                if group != 0 {
                    run.actions.retain(|a| a.group() != group);
                }
                Step::Progress
            }
        }
    }

    fn fail(report: &mut Report, subject: Subject, e: GameError) {
        if matches!(e, GameError::Fault(_)) {
            report.aborted = true;
        }
        report.failed.push(Failure { subject, why: Why::Game(e) });
    }

    fn plan(&self, game: &mut dyn Game, request: Request) -> Run {
        let run = Run { actions: VecDeque::new(), report: Report::default(), visible: false };
        // Both are asked, so that a fault in either is seen; the worse error is reported.
        let (body, worn) = (game.body(), game.worn());
        let (body, worn) = match (body, worn) {
            (Ok(b), Ok(w)) => (b, w),
            (Err(a), Err(b)) => return self.plan_failed(run, &request, worse(a, b)),
            (Err(e), _) | (_, Err(e)) => return self.plan_failed(run, &request, e),
        };
        let mut run = self.plan_request(game, request, body, worn, run);
        // Failures that are not about pieces (the model or sliders are not supported yet) do not make the
        // character "changed"; a refused or failed piece does.
        run.report.unchanged = run.report.failed.iter().all(|f| matches!(f.why, Why::Ignored) || matches!(f.subject, Subject::Slider(_) | Subject::Height))
            && !run.actions.iter().any(|a| matches!(a, Action::Load { .. } | Action::TakeOff { .. } | Action::Equip { .. }));
        run
    }

    fn plan_request(&self, _game: &mut dyn Game, request: Request, body: Gender, worn: Vec<Piece>, mut run: Run) -> Run {
        match request {
            Request::Wear(piece) => match self.catalog.get(piece.item) {
                Some(item) if !item.gender.fits(body) => {
                    run.report.failed.push(Failure { subject: Subject::Item(piece.item), why: Why::WrongGender });
                }
                known => {
                    if worn.contains(&piece) {
                        run.report.worn.push(piece);
                        return run;
                    }
                    let category = known.and_then(|_| self.category(piece.item));
                    let mut candidates: Vec<u32> = Vec::new();
                    for w in &worn {
                        let Some(entry) = self.catalog.get(w.item) else { continue }; // never an unknown piece
                        let same = w.item == piece.item || category.is_some_and(|c| entry.category == c);
                        if same && !candidates.contains(&w.item) {
                            candidates.push(w.item);
                        }
                    }
                    run.actions.push_back(load(piece, 1));
                    self.swap_in(&mut run.actions, piece, 1, &mut candidates, &worn);
                }
            },
            Request::TakeOff(item) => {
                if self.catalog.get(item).is_none() {
                    run.report.failed.push(Failure { subject: Subject::Item(item), why: Why::NotInCatalog });
                } else if worn.iter().any(|w| w.item == item) {
                    run.actions.push_back(take_off(item, 0));
                }
            }
            Request::Apply(look) => {
                let mut target = Vec::new();
                // Categories of pieces refused for the other body: what is worn there stays (a refused
                // piece must never cost the character the piece it was to replace).
                let mut refused_categories: Vec<&str> = Vec::new();
                for p in look.outfit.pieces() {
                    match self.catalog.get(p.item) {
                        Some(i) if !i.gender.fits(body) => {
                            run.report.failed.push(Failure { subject: Subject::Item(p.item), why: Why::WrongGender });
                            if !i.category.is_empty() {
                                refused_categories.push(i.category.as_str());
                            }
                        }
                        _ => target.push(*p),
                    }
                }
                let mut diff = Outfit::from_pieces(worn.clone()).diff_to(&Outfit::from_pieces(target.clone()));
                // The game removes by item id: a wanted piece worn next to another pack of the same item
                // would go with it, so it is put on again after the take-off.
                for p in &target {
                    if worn.contains(p) && worn.iter().any(|w| w.item == p.item && w != p) && !diff.add.contains(p) {
                        diff.add.push(*p);
                    }
                }
                let mut rem: Vec<u32> = Vec::new();
                for p in &diff.remove {
                    let kept = self.category(p.item).is_some_and(|c| refused_categories.contains(&c));
                    if self.catalog.get(p.item).is_some() && !kept && !rem.contains(&p.item) {
                        rem.push(p.item);
                    }
                }
                // Make before break: every new piece is loaded first; then, piece by piece, it is put
                // on and what it replaces is taken off; takeoffs no piece replaces come last.
                for (i, p) in diff.add.iter().enumerate() {
                    run.actions.push_back(load(*p, i as u32 + 1));
                }
                for (i, p) in diff.add.iter().enumerate() {
                    self.swap_in(&mut run.actions, *p, i as u32 + 1, &mut rem, &worn);
                }
                for item in rem {
                    run.actions.push_back(take_off(item, 0));
                }
                for (id, v) in look.sliders() {
                    run.actions.push_back(Action::Slider(*id, *v));
                }
                if let Some(cm) = look.height_cm {
                    run.actions.push_back(Action::Height(cm));
                }
                if look.model.is_some() {
                    run.report.failed.push(Failure { subject: Subject::Model, why: Why::Ignored });
                }
            }
        }
        run
    }

    /// Queues the put-on of `piece` and the take-off of what it replaces among `candidates` (which loses
    /// the items it claims). The same item id in another pack comes off before, everything else after,
    /// and only if the put-on worked (the group is dropped when it fails).
    fn swap_in(&self, actions: &mut VecDeque<Action>, piece: Piece, group: u32, candidates: &mut Vec<u32>, worn: &[Piece]) {
        let category = self.category(piece.item);
        let mut after = Vec::new();
        let mut rollback: Option<Piece> = None;
        candidates.retain(|&c| {
            if c == piece.item {
                actions.push_back(take_off(c, group));
                rollback = worn.iter().find(|w| w.item == c && **w != piece).copied();
                false
            } else if category.is_some_and(|k| self.category(c) == Some(k)) {
                after.push(c);
                false
            } else {
                true
            }
        });
        actions.push_back(equip(piece, group));
        for item in after {
            actions.push_back(take_off(item, group));
        }
        // The same item in another pack had to come off before the new one went on (the game removes by
        // item id). The new piece is resident already (loaded first), so the bare time is the take-off
        // and the equip only; and if the equip fails, the old pack's piece is put back.
        if let Some(old) = rollback {
            actions.push_back(Action::Equip { piece: old, equipped: false, refused: 0, frames: 0, group: 0, unless: Some(piece) });
        }
    }

    fn plan_failed(&self, mut run: Run, request: &Request, e: GameError) -> Run {
        let subject = match request {
            Request::Wear(p) => Subject::Item(p.item),
            Request::TakeOff(i) => Subject::Item(*i),
            Request::Apply(_) => Subject::Model,
        };
        Self::fail(&mut run.report, subject, e);
        run
    }

    fn take_off_frame(game: &mut dyn Game, report: &mut Report, item: u32, asked: &mut bool, frames: &mut u32) -> Frame {
        let subject = Subject::Item(item);
        if !*asked {
            return match game.unequip(item) {
                Ok(()) => {
                    *asked = true;
                    Frame::Phase
                }
                Err(GameError::NotReady) => Frame::Wait,
                Err(e) => {
                    Self::fail(report, subject, e);
                    Frame::Next
                }
            };
        }
        match game.worn() {
            Ok(w) if !w.iter().any(|p| p.item == item) => {
                report.removed.push(item);
                report.latencies.push(Latency { item, kind: LatencyKind::RemoveToAbsent, frames: *frames + 1 });
                Frame::Next
            }
            Ok(_) | Err(GameError::NotReady) => {
                *frames += 1;
                if *frames > SETTLE_FRAMES {
                    report.failed.push(Failure { subject, why: Why::StillWorn });
                    Frame::Next
                } else {
                    Frame::Wait
                }
            }
            Err(e) if matches!(e, GameError::Fault(_)) => {
                Self::fail(report, subject, e);
                Frame::Next
            }
            Err(_) => {
                // Asked to take it off but the game would not say whether it went: it may still go.
                report.failed.push(Failure { subject, why: Why::StillWorn });
                Frame::Next
            }
        }
    }

    fn load_frame(game: &mut dyn Game, report: &mut Report, piece: Piece, asked: &mut bool, frames: &mut u32) -> Frame {
        let subject = Subject::Item(piece.item);
        if !*asked {
            return match game.request(piece) {
                Ok(()) => {
                    *asked = true;
                    Frame::Phase
                }
                Err(GameError::NotReady) => Frame::Wait,
                Err(e) => {
                    Self::fail(report, subject, e);
                    Frame::Abandon
                }
            };
        }
        match game.resident(piece) {
            Ok(true) => {
                report.latencies.push(Latency { item: piece.item, kind: LatencyKind::Load, frames: *frames + 1 });
                Frame::Next
            }
            Ok(false) | Err(GameError::NotReady) => {
                *frames += 1;
                if *frames > LOAD_FRAMES {
                    report.failed.push(Failure { subject, why: Why::NotLoaded });
                    return Frame::Abandon;
                }
                if *frames % REREQUEST_EVERY == 0 {
                    if let Err(e) = game.request(piece) {
                        if !matches!(e, GameError::NotReady) {
                            Self::fail(report, subject, e);
                            return Frame::Abandon;
                        }
                    }
                }
                Frame::Wait
            }
            Err(e) => {
                Self::fail(report, subject, e);
                Frame::Abandon
            }
        }
    }

    fn equip_frame(
        game: &mut dyn Game,
        report: &mut Report,
        piece: Piece,
        equipped: &mut bool,
        refused: &mut u32,
        frames: &mut u32,
        unless: Option<Piece>,
    ) -> Frame {
        let subject = Subject::Item(piece.item);
        if !*equipped {
            if let Some(wanted) = unless {
                // A rollback: only needed if the replacement is not on the character.
                match game.worn() {
                    // Not needed when the replacement is on, and not wanted when the old piece is still on (its
                    // take-off never ran, because the new piece failed to load): never equip a worn piece.
                    Ok(w) if w.contains(&wanted) || w.contains(&piece) => return Frame::Next,
                    Ok(_) => {}
                    Err(GameError::NotReady) => return Frame::Wait,
                    Err(e) => {
                        Self::fail(report, subject, e);
                        return Frame::Next;
                    }
                }
            }
            return match game.equip(piece) {
                Ok(()) => {
                    *equipped = true;
                    Frame::Phase
                }
                Err(GameError::Refused(_)) | Err(GameError::NotReady) => {
                    *refused += 1;
                    if *refused >= EQUIP_TRIES {
                        Self::fail(report, subject, GameError::Refused("equip refused"));
                        Frame::Abandon
                    } else {
                        Frame::Wait
                    }
                }
                Err(e) => {
                    Self::fail(report, subject, e);
                    Frame::Abandon
                }
            };
        }
        match game.worn() {
            Ok(w) if w.iter().any(|p| p.item == piece.item) => {
                if unless.is_none() {
                    report.worn.push(piece);
                    report.latencies.push(Latency { item: piece.item, kind: LatencyKind::EquipToWorn, frames: *frames + 1 });
                }
                Frame::Next
            }
            Ok(_) | Err(GameError::NotReady) => {
                *frames += 1;
                if *frames > SETTLE_FRAMES {
                    report.failed.push(Failure { subject, why: Why::NotWorn });
                    Frame::Abandon
                } else {
                    Frame::Wait
                }
            }
            Err(e) if matches!(e, GameError::Fault(_)) => {
                Self::fail(report, subject, e);
                Frame::Abandon
            }
            Err(_) => {
                // The equip was accepted but the game would not say whether it showed: it may still land.
                report.failed.push(Failure { subject, why: Why::NotWorn });
                Frame::Abandon
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Gender;
    use crate::jobs::{Executor, Outcome};

    /// A game that loads after `load_polls` polls and shows an equipped piece after `settle` worn() calls.
    struct Mock {
        body: Gender,
        worn: Vec<Piece>,
        pending: Vec<(Piece, u32)>,
        polls: std::collections::HashMap<u32, u32>,
        never_loads: Vec<u32>,
        load_polls: u32,
        settle: u32,
        refuse: u32,
        fault_on_request: bool,
        log: Vec<String>,
    }

    impl Mock {
        fn new() -> Mock {
            Mock {
                body: Gender::Female,
                worn: Vec::new(),
                pending: Vec::new(),
                polls: Default::default(),
                never_loads: Vec::new(),
                load_polls: 2,
                settle: 1,
                refuse: 0,
                fault_on_request: false,
                log: Vec::new(),
            }
        }
        fn wearing(mut self, items: &[u32]) -> Mock {
            self.worn = items.iter().map(|&i| Piece::new(i)).collect();
            self
        }
    }

    impl Game for Mock {
        fn body(&mut self) -> Result<Gender, GameError> {
            Ok(self.body)
        }
        fn worn(&mut self) -> Result<Vec<Piece>, GameError> {
            let mut landed = Vec::new();
            self.pending.retain_mut(|(p, n)| {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    landed.push(*p);
                }
                *n > 0
            });
            self.worn.extend(landed);
            Ok(self.worn.clone())
        }
        fn request(&mut self, p: Piece) -> Result<(), GameError> {
            self.log.push(format!("request {}", p.item));
            if self.fault_on_request {
                return Err(GameError::Fault("boom"));
            }
            Ok(())
        }
        fn resident(&mut self, p: Piece) -> Result<bool, GameError> {
            if self.never_loads.contains(&p.item) {
                return Ok(false);
            }
            let n = self.polls.entry(p.item).or_insert(0);
            *n += 1;
            Ok(*n > self.load_polls)
        }
        fn equip(&mut self, p: Piece) -> Result<(), GameError> {
            if self.refuse > 0 {
                self.refuse -= 1;
                return Err(GameError::Refused("busy"));
            }
            self.log.push(format!("equip {}", p.item));
            self.pending.push((p, self.settle));
            Ok(())
        }
        fn unequip(&mut self, item: u32) -> Result<(), GameError> {
            self.log.push(format!("unequip {item}"));
            self.worn.retain(|p| p.item != item);
            Ok(())
        }
    }

    // Catalog: 1,2 hats (any), 3 skirt (female), 4 trousers (male); 0x999 is a body piece, not in it.
    fn engine() -> Engine {
        let c = Catalog::from_tsv("1\tU\thats\tA\n2\tU\thats\tB\n3\tF\tskirts\tC\n4\tM\tpants\tD\n5\tU\trings\tE\n6\tU\trings\tF\n").unwrap();
        Engine::new(Arc::new(c))
    }

    fn run(e: &Engine, g: &mut Mock, req: Request) -> Report {
        let ex: Executor<Task, Report> = Executor::new(4, 1000, 4);
        let t = ex.submit(Task::new(req)).unwrap();
        for _ in 0..2000 {
            ex.pump(1, |task| e.step(g, task));
            if let Some(o) = ex.take(t) {
                return match o {
                    Outcome::Done(r) => r,
                    other => panic!("{other:?}"),
                };
            }
        }
        panic!("never finished");
    }

    #[test]
    fn wear_requests_waits_equips_and_settles() {
        let mut g = Mock::new();
        let r = run(&engine(), &mut g, Request::Wear(Piece::new(1)));
        assert_eq!(r.worn, vec![Piece::new(1)]);
        assert!(r.failed.is_empty() && !r.aborted);
        assert_eq!(g.log, vec!["request 1", "equip 1"]);
        assert!(g.worn.contains(&Piece::new(1)));
    }

    #[test]
    fn wear_replaces_the_same_category_and_keeps_body_pieces() {
        let mut g = Mock::new().wearing(&[0x999, 1, 3]); // body piece, hat A, skirt
        let r = run(&engine(), &mut g, Request::Wear(Piece::new(2)));
        assert_eq!(r.removed, vec![1]);
        assert_eq!(r.worn, vec![Piece::new(2)]);
        assert_eq!(g.log, vec!["request 2", "equip 2", "unequip 1"]); // loaded, put on, and only then the old one off
        let items: Vec<u32> = g.worn.iter().map(|p| p.item).collect();
        assert!(items.contains(&0x999) && items.contains(&3) && items.contains(&2) && !items.contains(&1));
    }

    #[test]
    fn wearing_what_is_already_worn_calls_nothing() {
        let mut g = Mock::new().wearing(&[1]);
        let r = run(&engine(), &mut g, Request::Wear(Piece::new(1)));
        assert_eq!(r.worn, vec![Piece::new(1)]);
        assert!(g.log.is_empty());
    }

    #[test]
    fn engine_never_takes_off_a_piece_the_catalog_does_not_know() {
        let mut g = Mock::new().wearing(&[0x999]);
        let r = run(&engine(), &mut g, Request::TakeOff(0x999));
        assert_eq!(r.failed, vec![Failure { subject: Subject::Item(0x999), why: Why::NotInCatalog }]);
        assert!(g.log.is_empty() && g.worn.len() == 1);
    }

    #[test]
    fn take_off_a_worn_known_piece() {
        let mut g = Mock::new().wearing(&[1, 0x999]);
        let r = run(&engine(), &mut g, Request::TakeOff(1));
        assert_eq!(r.removed, vec![1]);
        assert_eq!(g.log, vec!["unequip 1"]);
        let r = run(&engine(), &mut g, Request::TakeOff(1)); // not worn any more: nothing to do
        assert!(r.removed.is_empty() && r.failed.is_empty());
    }

    #[test]
    fn a_piece_for_the_other_body_is_refused_before_any_call() {
        let mut g = Mock::new(); // female body
        let r = run(&engine(), &mut g, Request::Wear(Piece::new(4)));
        assert_eq!(r.failed, vec![Failure { subject: Subject::Item(4), why: Why::WrongGender }]);
        assert!(g.log.is_empty());
    }

    #[test]
    fn a_piece_that_never_loads_fails_and_the_next_one_still_goes_on() {
        let mut g = Mock::new();
        g.never_loads = vec![1];
        let mut look = Appearance::new();
        look.outfit = Outfit::from_pieces([Piece::new(1), Piece::new(5)]);
        let r = run(&engine(), &mut g, Request::Apply(look));
        assert_eq!(r.failed, vec![Failure { subject: Subject::Item(1), why: Why::NotLoaded }]);
        assert_eq!(r.worn, vec![Piece::new(5)]);
        // Asked again every REREQUEST_EVERY frames while waiting; never put on.
        assert!(g.log.iter().filter(|l| *l == "request 1").count() > 3);
        assert!(!g.log.contains(&"equip 1".to_string()));
    }

    #[test]
    fn refused_equip_is_retried_then_given_up() {
        let mut g = Mock::new();
        g.refuse = 2;
        let r = run(&engine(), &mut g, Request::Wear(Piece::new(1)));
        assert_eq!(r.worn, vec![Piece::new(1)]);
        let mut g = Mock::new();
        g.refuse = 3;
        let r = run(&engine(), &mut g, Request::Wear(Piece::new(1)));
        assert_eq!(r.failed, vec![Failure { subject: Subject::Item(1), why: Why::Game(GameError::Refused("equip refused")) }]);
        assert!(r.worn.is_empty());
    }

    #[test]
    fn a_piece_that_never_shows_up_is_reported_not_worn() {
        let mut g = Mock::new();
        g.settle = u32::MAX;
        let r = run(&engine(), &mut g, Request::Wear(Piece::new(1)));
        assert_eq!(r.failed, vec![Failure { subject: Subject::Item(1), why: Why::NotWorn }]);
    }

    #[test]
    fn apply_changes_only_the_difference() {
        let mut g = Mock::new().wearing(&[0x999, 1, 2, 3]); // body, hat A, hat B, skirt
        let mut look = Appearance::new();
        look.outfit = Outfit::from_pieces([2, 3, 5].map(Piece::new)); // keep hat B and skirt, drop hat A, add ring
        look.set_slider(0x2a, 0.5);
        look.set_height(170.0);
        look.model = Some("cs_vicki".into());
        let r = run(&engine(), &mut g, Request::Apply(look));
        assert_eq!(r.removed, vec![1]);
        assert_eq!(r.worn, vec![Piece::new(5)]);
        assert_eq!(g.log, vec!["request 5", "equip 5", "unequip 1"]); // no piece replaces hat A: its take-off comes last
        // Sliders, height and model are not supported yet: reported, not hidden, not fatal.
        assert_eq!(
            r.failed,
            vec![
                Failure { subject: Subject::Model, why: Why::Ignored },
                Failure { subject: Subject::Slider(0x2a), why: Why::Game(GameError::Unsupported) },
                Failure { subject: Subject::Height, why: Why::Game(GameError::Unsupported) },
            ]
        );
        assert!(!r.aborted);
    }

    #[test]
    fn apply_drops_pieces_for_the_other_body_and_keeps_unknown_ones() {
        let mut g = Mock::new();
        let mut look = Appearance::new();
        look.outfit = Outfit::from_pieces([4, 0x777].map(Piece::new)); // male trousers, unknown piece
        let r = run(&engine(), &mut g, Request::Apply(look));
        assert_eq!(r.failed, vec![Failure { subject: Subject::Item(4), why: Why::WrongGender }]);
        assert_eq!(r.worn, vec![Piece::new(0x777)]);
    }

    #[test]
    fn a_fault_aborts_the_task_with_no_further_game_call() {
        let mut g = Mock::new();
        g.fault_on_request = true;
        let mut look = Appearance::new();
        look.outfit = Outfit::from_pieces([1, 5].map(Piece::new));
        let r = run(&engine(), &mut g, Request::Apply(look));
        assert!(r.aborted);
        assert_eq!(g.log, vec!["request 1"]);
    }

    #[test]
    fn a_game_that_is_not_ready_fails_the_task_without_acting() {
        struct Loading;
        impl Game for Loading {
            fn body(&mut self) -> Result<Gender, GameError> { Err(GameError::NotReady) }
            fn worn(&mut self) -> Result<Vec<Piece>, GameError> { Err(GameError::NotReady) }
            fn request(&mut self, _: Piece) -> Result<(), GameError> { unreachable!() }
            fn resident(&mut self, _: Piece) -> Result<bool, GameError> { unreachable!() }
            fn equip(&mut self, _: Piece) -> Result<(), GameError> { unreachable!() }
            fn unequip(&mut self, _: u32) -> Result<(), GameError> { unreachable!() }
        }
        let e = engine();
        let mut task = Task::new(Request::Wear(Piece::new(1)));
        match e.step(&mut Loading, &mut task) {
            Step::Done(r) => assert_eq!(r.failed, vec![Failure { subject: Subject::Item(1), why: Why::Game(GameError::NotReady) }]),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_replacement_that_never_loads_leaves_the_old_piece_on() {
        let mut g = Mock::new().wearing(&[1]);
        g.never_loads = vec![2];
        let r = run(&engine(), &mut g, Request::Wear(Piece::new(2))); // hat B replaces hat A
        assert_eq!(r.failed, vec![Failure { subject: Subject::Item(2), why: Why::NotLoaded }]);
        assert!(r.removed.is_empty());
        assert!(g.worn.contains(&Piece::new(1)));
        assert!(!g.log.iter().any(|l| l.starts_with("unequip") || l.starts_with("equip")));
    }

    #[test]
    fn an_unknown_piece_is_never_replaced_even_by_the_same_item() {
        let mut g = Mock::new().wearing(&[0x99]);
        let r = run(&engine(), &mut g, Request::Wear(Piece { item: 0x99, pack: 7 }));
        assert!(!g.log.iter().any(|l| l.starts_with("unequip")), "{:?}", g.log);
        assert_eq!(r.worn, vec![Piece { item: 0x99, pack: 7 }]);
    }

    #[test]
    fn empty_category_is_not_a_category() {
        let c = Catalog::from_tsv("7\tU\t\tx\n8\tU\t\ty\n").unwrap();
        let e = Engine::new(Arc::new(c));
        let mut g = Mock::new().wearing(&[7]);
        let r = run(&e, &mut g, Request::Wear(Piece::new(8)));
        assert!(r.removed.is_empty());
        assert!(g.worn.iter().any(|p| p.item == 7) && g.worn.iter().any(|p| p.item == 8));
    }

    #[test]
    fn the_same_item_listed_twice_is_taken_off_once() {
        let mut g = Mock::new();
        g.worn = vec![Piece::new(1), Piece { item: 1, pack: 9 }];
        let r = run(&engine(), &mut g, Request::Wear(Piece::new(2)));
        assert_eq!(g.log.iter().filter(|l| *l == "unequip 1").count(), 1);
        assert_eq!(r.removed, vec![1]);
    }

    #[test]
    fn a_fault_in_either_planning_call_aborts_even_if_the_other_is_not_ready() {
        struct Odd(bool);
        impl Game for Odd {
            fn body(&mut self) -> Result<Gender, GameError> { Err(if self.0 { GameError::NotReady } else { GameError::Fault("b") }) }
            fn worn(&mut self) -> Result<Vec<Piece>, GameError> { Err(if self.0 { GameError::Fault("w") } else { GameError::NotReady }) }
            fn request(&mut self, _: Piece) -> Result<(), GameError> { unreachable!() }
            fn resident(&mut self, _: Piece) -> Result<bool, GameError> { unreachable!() }
            fn equip(&mut self, _: Piece) -> Result<(), GameError> { unreachable!() }
            fn unequip(&mut self, _: u32) -> Result<(), GameError> { unreachable!() }
        }
        for first in [true, false] {
            let mut task = Task::new(Request::Wear(Piece::new(1)));
            match engine().step(&mut Odd(first), &mut task) {
                Step::Done(r) => assert!(r.aborted, "{r:?}"),
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn a_transient_not_ready_is_waited_out_in_every_phase() {
        struct Blink { inner: Mock, blink: bool }
        impl Game for Blink {
            fn body(&mut self) -> Result<Gender, GameError> { self.inner.body() }
            fn worn(&mut self) -> Result<Vec<Piece>, GameError> {
                self.blink = !self.blink;
                if self.blink { Err(GameError::NotReady) } else { self.inner.worn() }
            }
            fn request(&mut self, p: Piece) -> Result<(), GameError> { self.inner.request(p) }
            fn resident(&mut self, p: Piece) -> Result<bool, GameError> { self.inner.resident(p) }
            fn equip(&mut self, p: Piece) -> Result<(), GameError> { self.inner.equip(p) }
            fn unequip(&mut self, i: u32) -> Result<(), GameError> { self.inner.unequip(i) }
        }
        // Planning needs a worn() answer: start with `blink` true so the second call is the first to fail.
        let mut g = Blink { inner: Mock::new().wearing(&[1]), blink: true };
        let r = run_dyn(&engine(), &mut g, Request::Wear(Piece::new(2)));
        assert_eq!(r.worn, vec![Piece::new(2)], "{r:?}");
        assert!(r.failed.is_empty(), "{r:?}");
    }

    fn run_dyn(e: &Engine, g: &mut dyn Game, req: Request) -> Report {
        let ex: Executor<Task, Report> = Executor::new(4, 1000, 4);
        let t = ex.submit(Task::new(req)).unwrap();
        for _ in 0..4000 {
            ex.pump(1, |task| e.step(g, task));
            if let Some(o) = ex.take(t) {
                return match o {
                    Outcome::Done(r) => r,
                    other => panic!("{other:?}"),
                };
            }
        }
        panic!("never finished");
    }

    #[test]
    fn a_wrong_gender_replacement_never_costs_the_character_its_piece() {
        // Female body wears hat A (1); skirt 3 is female-only, trousers 4 male-only. Try trousers over... pants category.
        let c = Catalog::from_tsv("1\tU\thats\tA\n3\tF\tskirts\tC\n4\tM\tskirts\tD\n").unwrap();
        let e = Engine::new(Arc::new(c));
        let mut g = Mock::new().wearing(&[3]);
        let mut look = Appearance::new();
        look.outfit = Outfit::from_pieces([Piece::new(4)]); // male skirt-category piece; the skirt 3 is not in the look
        let r = run(&e, &mut g, Request::Apply(look));
        assert_eq!(r.failed, vec![Failure { subject: Subject::Item(4), why: Why::WrongGender }]);
        assert!(g.worn.iter().any(|p| p.item == 3), "skirt kept: {:?} log {:?}", g.worn, g.log);
        assert!(!g.log.iter().any(|l| l.starts_with("unequip")), "{:?}", g.log);
    }

    #[test]
    fn a_failed_equip_leaves_the_replaced_piece_on() {
        let mut g = Mock::new().wearing(&[1]);
        g.refuse = 3;
        let r = run(&engine(), &mut g, Request::Wear(Piece::new(2)));
        assert_eq!(r.failed.len(), 1);
        assert!(!g.log.iter().any(|l| l.starts_with("unequip")), "{:?}", g.log);
        assert!(g.worn.contains(&Piece::new(1)) && !g.worn.contains(&Piece::new(2)));
        // And a piece that equips but never shows up does not cost the old piece either.
        let mut g = Mock::new().wearing(&[1]);
        g.settle = u32::MAX;
        run(&engine(), &mut g, Request::Wear(Piece::new(2)));
        assert!(!g.log.iter().any(|l| l.starts_with("unequip")), "{:?}", g.log);
    }

    #[test]
    fn the_same_item_in_another_pack_has_to_come_off_first() {
        let mut g = Mock::new();
        g.worn = vec![Piece { item: 1, pack: 9 }];
        let r = run(&engine(), &mut g, Request::Wear(Piece::new(1)));
        assert_eq!(g.log, vec!["request 1", "unequip 1", "equip 1"]);
        assert_eq!(r.worn, vec![Piece::new(1)]);
    }

    #[test]
    fn apply_swaps_each_replacement_before_its_own_takeoff() {
        // Worn: hat A (1), ring E (5). Target: hat B (2), ring F (6). Each new piece goes on, then its old one off.
        let mut g = Mock::new().wearing(&[1, 5]);
        let mut look = Appearance::new();
        look.outfit = Outfit::from_pieces([2, 6].map(Piece::new));
        let r = run(&engine(), &mut g, Request::Apply(look));
        assert!(r.failed.is_empty(), "{r:?}");
        assert_eq!(g.log, vec!["request 2", "request 6", "equip 2", "unequip 1", "equip 6", "unequip 5"]);
    }

    #[test]
    fn a_task_cancelled_while_loading_changes_nothing() {
        let mut g = Mock::new().wearing(&[1]);
        g.never_loads = vec![2];
        let e = engine();
        let mut task = Task::new(Request::Wear(Piece::new(2)));
        let handle = task.cancel_handle();
        for _ in 0..5 {
            assert!(matches!(e.step(&mut g, &mut task), Step::Progress | Step::Wait));
        }
        handle.cancel();
        handle.cancel(); // idempotent
        match e.step(&mut g, &mut task) {
            Step::Done(r) => assert!(r.cancelled && r.worn.is_empty() && r.removed.is_empty()),
            other => panic!("{other:?}"),
        }
        assert!(!g.log.iter().any(|l| l.starts_with("equip") || l.starts_with("unequip")), "{:?}", g.log);
        assert!(g.worn.contains(&Piece::new(1)));
    }

    #[test]
    fn a_task_cancelled_before_it_runs_never_calls_the_game() {
        let mut g = Mock::new();
        let e = engine();
        let mut task = Task::new(Request::Wear(Piece::new(1)));
        task.cancel_handle().cancel();
        match e.step(&mut g, &mut task) {
            Step::Done(r) => assert!(r.cancelled),
            other => panic!("{other:?}"),
        }
        assert!(g.log.is_empty());
    }

    #[test]
    fn a_task_cancelled_after_its_first_visible_change_runs_to_the_end() {
        let mut g = Mock::new().wearing(&[1]);
        let e = engine();
        let mut task = Task::new(Request::Wear(Piece::new(2)));
        let handle = task.cancel_handle();
        let mut cancelled_at_equip = false;
        let r = loop {
            if !cancelled_at_equip && g.log.iter().any(|l| l == "equip 2") {
                handle.cancel(); // the put-on has been asked: too late to stop
                cancelled_at_equip = true;
            }
            match e.step(&mut g, &mut task) {
                Step::Done(r) => break r,
                _ => {}
            }
        };
        assert!(cancelled_at_equip && !r.cancelled, "{r:?}");
        assert_eq!(r.worn, vec![Piece::new(2)]);
        assert_eq!(r.removed, vec![1]);
    }

    #[test]
    fn unchanged_is_reported_when_the_character_already_matches() {
        let e = engine();
        let mut g = Mock::new().wearing(&[1, 5, 0x999]);
        let mut look = Appearance::new();
        look.outfit = Outfit::from_pieces([1, 5].map(Piece::new));
        look.set_slider(0x2a, 0.5); // unsupported, but sliders are not pieces: not a reason to look changed
        let r = run(&e, &mut g, Request::Apply(look.clone()));
        assert!(r.unchanged, "{r:?}");
        assert!(g.log.is_empty());
        let mut g = Mock::new().wearing(&[1, 5, 0x999]);
        look.outfit = Outfit::from_pieces([2, 5].map(Piece::new));
        let r = run(&e, &mut g, Request::Apply(look));
        assert!(!r.unchanged);
        // A refused piece is a failure, never "unchanged".
        let mut g = Mock::new();
        let r = run(&e, &mut g, Request::Wear(Piece::new(4)));
        assert!(!r.unchanged);
    }

    #[test]
    fn same_item_other_pack_is_put_back_when_the_new_pack_fails_to_equip() {
        let mut g = Mock::new();
        let old = Piece { item: 1, pack: 9 };
        g.worn = vec![old];
        g.refuse = 3; // the equip of the new pack is refused three times
        let r = run(&engine(), &mut g, Request::Wear(Piece::new(1)));
        assert_eq!(r.failed.len(), 1, "{r:?}");
        assert!(g.worn.contains(&old), "the old pack's piece is back: {:?} log {:?}", g.worn, g.log);
        assert!(r.worn.is_empty());
        // And on success nothing is put back.
        let mut g = Mock::new();
        g.worn = vec![old];
        let r = run(&engine(), &mut g, Request::Wear(Piece::new(1)));
        assert_eq!(r.worn, vec![Piece::new(1)]);
        assert_eq!(g.log, vec!["request 1", "unequip 1", "equip 1"]);
        assert!(!g.worn.contains(&old));
    }

    #[test]
    fn rollback_does_not_run_when_the_new_piece_never_loaded() {
        let mut g = Mock::new();
        let old = Piece { item: 1, pack: 9 };
        g.worn = vec![old];
        g.never_loads = vec![1];
        let r = run(&engine(), &mut g, Request::Wear(Piece::new(1)));
        assert_eq!(r.failed.iter().filter(|f| f.why == Why::NotLoaded).count(), 1, "{r:?}");
        assert!(!g.log.iter().any(|l| l == "equip 1" || l == "unequip 1"), "the old piece was never touched: {:?}", g.log);
        assert_eq!(g.worn, vec![old]);
    }

    #[test]
    fn a_model_in_the_look_does_not_stop_it_from_being_verified() {
        let mut g = Mock::new().wearing(&[1, 5]);
        let mut look = Appearance::new();
        look.outfit = Outfit::from_pieces([1, 5].map(Piece::new));
        look.model = Some("cs_vicki".into()); // not supported yet: ignored, reported, but it is not a piece
        let r = run(&engine(), &mut g, Request::Apply(look));
        assert!(r.unchanged, "{r:?}");
    }
}
