//! Try-on: hover or focus an item and the character wears it, leaving restores, A keeps it, B drops it,
//! holding X shows the look from before. A transactional session that holds three separate things:
//!
//! - **committed**: the working appearance (what the player has chosen so far);
//! - **preview**: a temporary look built from the committed one plus the piece being tried, never part of
//!   the committed look until it is committed;
//! - **flights**: the requests in progress in the game, each with a generation number.
//!
//! The session is a pure state machine. It never calls the game: input events and completions go in,
//! `Command`s come out (`Show` a look, `Cancel` a request, `Prefetch` pieces) and the host (the UI and the
//! DLL, or the tests' mock host) carries them out. Time is passed in as milliseconds.
//!
//! Three appearances, never interchangeable:
//! - **committed**: what the player has accepted (`committed()`);
//! - **displayed**: what the player is trying on (the preview look, `wanted()` while it is shown);
//! - **actual**: what the game has confirmed is worn. The session only ever *believes* this (`shown`), and
//!   believes it only from a result that is not stale; after anything that can leave it unknown (a timeout, a
//!   late or unmatched completion, an equip that never showed up) the belief is dropped and the session is
//!   *uncertain*: new previews, commits and saves are refused until the actual appearance has been verified
//!   against the committed look (`QUIET_MS` apart, `VERIFY_CLEAN` audits in a row that find nothing to do).
//!
//! Guarantees (each has tests):
//! - Debounce: a hover or hover-end takes effect after `DEBOUNCE_MS` without a newer one; only the newest
//!   counts. A and B act at once.
//! - The look on the character is always a complete look: a `Show` is an `Apply` of a whole appearance, which
//!   the engine runs make-before-break (load, put on, then take off what it replaces), so browsing quickly
//!   never leaves a category bare; the previous piece stays until the new one is confirmed worn.
//! - Stale results never apply: completions carry the generation of their request; one that is older than a
//!   newer result, or unknown, never becomes the believed state, and the believed state is then re-checked
//!   against the game with a fresh `Show` (an `Apply` is a diff against what is really worn, so it repairs).
//! - A request the host never answers is uncertain after `FLIGHT_TIMEOUT_MS` (checked in `tick`).
//! - A rejected try-on: a piece the catalog does not know is never previewed.
//! - A commits the displayed preview only; with none (or only a hover still in its debounce) it does nothing.
//! - Cancellation is idempotent and works while a request is queued or loading; a request that has begun
//!   to change the character finishes (the engine rules); the next `Show` then corrects the difference.
//! - Interrupts (menu closed, saving, loading, model change, fault) drop the preview and restore the
//!   committed look; `safe_to_save` says when the character is back to it.

use std::collections::VecDeque;
use std::sync::Arc;

use crate::appearance::Appearance;
use crate::catalog::Catalog;
use crate::engine::{Report, Subject, Why};
use crate::outfit::Piece;

/// A hover must stay this long before it is tried on.
pub const DEBOUNCE_MS: u64 = 120;
/// Pieces asked for ahead per `Page` input.
pub const PREFETCH_MAX: usize = 8;
const REMEMBER: usize = 64;
/// Restores of the committed look tried before giving up.
pub const RESTORE_TRIES: u32 = 3;
/// A request the host never answers is treated as failed after this long (the executor's own limit is shorter).
pub const FLIGHT_TIMEOUT_MS: u64 = 30_000;
/// After an uncertainty the first audit waits this long: the engine already waited 180 frames for the piece, and
/// a late equip landing after verification is the one thing a finite window cannot exclude, so the window is
/// wide (found by adversarial testing: with 700 ms a piece landing about 4.5 s late was missed).
pub const GRACE_MS: u64 = 6_000;
/// Each next audit follows the previous one after this long.
pub const QUIET_MS: u64 = 700;
/// Audits in a row that must find the character already matching the committed look.
pub const VERIFY_CLEAN: u32 = 2;
/// Audits (clean ones included) before the session stays unverified until B, a closed menu or a loading screen restarts them.
pub const AUDIT_LIMIT: u32 = 8;
/// Generations remembered as finished, to tell a duplicate completion from a late one.
const FINISHED_KEEP: usize = 256;

#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Hover(Piece),
    HoverEnd,
    /// A.
    Commit,
    /// B.
    Discard,
    /// X pressed.
    PeekDown,
    /// X released.
    PeekUp,
    /// The pieces now visible in the catalog page.
    Page(Vec<Piece>),
    Interrupt(Interrupt),
    /// Loading or the model change is over.
    Resume,
    /// The game's save is finished.
    SaveDone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interrupt {
    MenuClosed,
    /// A loading screen starts: nothing can be restored until `Resume`.
    Loading,
    ModelChanged,
    /// The game is about to save: wait for `safe_to_save` before letting it.
    Saving,
    /// The game faulted: the host has switched Villain Wear off; a restore is still asked, best effort.
    Fault,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Make the character look like this (an `Apply` request); answer with `completed(gen, ..)`.
    Show { generation: u64, look: Appearance },
    /// Stop request `gen` if it has not begun to change the character (a no-op otherwise).
    Cancel { generation: u64 },
    /// Ask the game to load these pieces ahead.
    Prefetch(Vec<Piece>),
}

/// How a `Show` ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Every piece of the look that matters is worn.
    Applied,
    /// Applied, and the plan found nothing to do: the character already matched. What verification counts.
    Clean,
    /// The request ran out of time or its result is not trusted (an equip that never showed, a piece still
    /// worn after its take-off, an executor timeout): the game may still change on its own.
    Uncertain,
    Failed,
    /// The only failures are pieces the character can never wear (not in the catalog, the other body's): all else
    /// that could be worn is. For a preview that is a failed try-on; for the committed look it is as good as it
    /// gets, and asking again changes nothing (the "couldn't put your look back" loop).
    Refused,
    /// Stopped before it changed anything.
    Cancelled,
    /// The game faulted.
    Faulted,
}

impl Outcome {
    /// What the executor says about a finished job, as the session must hear it. The mapping is part of the
    /// safety argument and must not be left to the host: a job the executor gave up on (`TimedOut`) or dropped
    /// (`cancel_all`) may have been running, so it is `Uncertain`; only the engine itself says `Cancelled`
    /// (a task stopped before it changed anything), through the report.
    pub fn from_job(o: &crate::jobs::Outcome<Report>) -> Outcome {
        match o {
            crate::jobs::Outcome::Done(r) => Outcome::from_report(r),
            crate::jobs::Outcome::TimedOut | crate::jobs::Outcome::Cancelled => Outcome::Uncertain,
        }
    }

    /// An engine report as an outcome. Failures of sliders, height or model are not piece failures: a try-on
    /// is about pieces.
    pub fn from_report(r: &Report) -> Outcome {
        if r.aborted {
            Outcome::Faulted
        } else if r.cancelled {
            Outcome::Cancelled
        } else if r.failed.iter().any(|f| matches!(f.why, Why::NotWorn | Why::StillWorn)) {
            Outcome::Uncertain
        } else if r.failed.iter().any(|f| matches!(f.subject, Subject::Item(_)) || (f.subject == Subject::Model && matches!(f.why, Why::Game(_)))) {
            let permanent = |f: &crate::engine::Failure| matches!(f.why, Why::WrongGender | Why::NotInCatalog);
            let piece_failures = r.failed.iter().filter(|f| matches!(f.subject, Subject::Item(_)) || (f.subject == Subject::Model && matches!(f.why, Why::Game(_))));
            if piece_failures.clone().all(|f| matches!(f.subject, Subject::Item(_)) && permanent(f)) {
                Outcome::Refused
            } else {
                Outcome::Failed
            }
        } else if r.unchanged {
            Outcome::Clean
        } else {
            Outcome::Applied
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Idle,
    /// A hover is waiting out its debounce.
    Waiting(Piece),
    /// The piece is loading or being put on; the previous look stays on the character meanwhile.
    Loading(Piece),
    Previewing(Piece),
    /// The piece could not be shown; the committed look is back.
    Failed(Piece),
    /// X is held: the look from before is shown.
    Peeking,
    /// The committed look is being put back.
    Restoring,
    /// The committed look could not be put back after `RESTORE_TRIES` tries.
    RestoreFailed,
    /// The actual appearance is unknown (a timeout or a late result): it is being checked against the committed look.
    Verifying,
    /// Verification gave up after `AUDIT_LIMIT` audits: saving stays disabled; B, closing the menu or a loading screen tries again.
    Unverified,
    /// A loading screen or model change: no game calls until `Resume`.
    Suspended,
    Saving,
    Faulted,
}

impl Status {
    /// What to tell the player, in plain words: no queues, streaming or item ids. `None` when there is
    /// nothing to say. A temporarily bare category (a delayed take-off) shows up as `Restoring`/`Verifying`:
    /// the character is never presented as finished while that is under way.
    pub fn label(&self) -> Option<&'static str> {
        Some(match self {
            Status::Idle | Status::Previewing(_) => return None,
            Status::Waiting(_) => return None,
            Status::Loading(_) => "Trying it on...",
            Status::Failed(_) => "Couldn't try that on. Your look is unchanged.",
            Status::Peeking => "Showing your look from before",
            Status::Restoring => "Putting your look back...",
            Status::RestoreFailed => "Couldn't put your look back. Press B to try again.",
            Status::Verifying => "Making sure your character matches your look...",
            Status::Unverified => "Couldn't confirm your look. Press B to try again.",
            Status::Suspended => "Waiting for the game...",
            Status::Saving => "Getting ready to save...",
            Status::Faulted => "Villain Wear stopped after an error. Your look is as the game left it.",
        })
    }
}

/// Why a save may not go ahead yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveWait {
    /// The committed look is being put back or verified.
    NotReady,
    /// The game's worn list differs from the committed look: verification starts.
    Mismatch,
    Faulted,
}

/// A permission to save, valid only while nothing about the look has changed since it was issued.
#[derive(Clone, Debug, PartialEq)]
pub struct SaveToken {
    next_gen: u64,
    last_done: u64,
    committed: Appearance,
}

#[derive(Debug, PartialEq)]
pub enum SaveGate {
    Go(SaveToken),
    Wait(SaveWait),
}

#[derive(Debug)]
struct Preview {
    piece: Piece,
    look: Appearance,
    failed: bool,
    /// A was pressed before the look was on the character: it becomes committed when it is.
    commit: bool,
}

#[derive(Debug)]
struct Desired {
    piece: Option<Piece>,
    since: u64,
}

#[derive(Debug)]
struct Flight {
    generation: u64,
    target: Appearance,
    cancel_sent: bool,
    started: u64,
}

#[derive(Debug)]
pub struct TryOn {
    catalog: Arc<Catalog>,
    committed: Appearance,
    desired: Option<Desired>,
    preview: Option<Preview>,
    peeking: bool,
    suspended: bool,
    saving: bool,
    faulted: bool,
    flights: Vec<Flight>,
    next_gen: u64,
    /// The highest generation that has ended with a result that changed (or tried to change) the game.
    last_done: u64,
    /// What the character is believed to look like; `None` when that is not known.
    shown: Option<Appearance>,
    restore_failures: u32,
    prefetched: VecDeque<Piece>,
    /// The latest time the host passed in.
    now: u64,
    /// The actual appearance is unknown and has not been verified yet.
    uncertain: bool,
    /// When the next audit may start, and how many in a row found nothing to do.
    verify_at: u64,
    clean_streak: u32,
    audits: u32,
    /// Generations that ended normally (a repeat of one is a duplicate, not news).
    finished: VecDeque<u64>,
    /// Generations given up on (timed out): their real completion may still come and is then news.
    abandoned: Vec<u64>,
    /// Generations up to this one were issued before the latest uncertainty: their results do not count as audits.
    epoch: u64,
    /// A pending A was dropped by an interruption or an uncertainty; `take_commit_lost` tells the UI once.
    commit_lost: bool,
    /// A save token is out: no request may be issued to the game until `end_save`.
    save_lock: bool,
}

impl TryOn {
    /// `committed` is the look the character has now.
    pub fn new(catalog: Arc<Catalog>, committed: Appearance) -> TryOn {
        TryOn {
            catalog,
            shown: Some(committed.clone()),
            committed,
            desired: None,
            preview: None,
            peeking: false,
            suspended: false,
            saving: false,
            faulted: false,
            flights: Vec::new(),
            next_gen: 0,
            last_done: 0,
            restore_failures: 0,
            prefetched: VecDeque::new(),
            now: 0,
            uncertain: false,
            verify_at: 0,
            clean_streak: 0,
            audits: 0,
            finished: VecDeque::new(),
            abandoned: Vec::new(),
            epoch: 0,
            commit_lost: false,
            save_lock: false,
        }
    }

    pub fn committed(&self) -> &Appearance {
        &self.committed
    }

    /// The piece being tried (loading, shown or failed), if any.
    pub fn preview_piece(&self) -> Option<Piece> {
        self.preview.as_ref().map(|p| p.piece)
    }

    /// True once after a commit that had not landed yet was dropped (an uncertainty, a loading screen, a model
    /// change, a menu close): the UI should say that the choice was not kept.
    pub fn take_commit_lost(&mut self) -> bool {
        std::mem::take(&mut self.commit_lost)
    }

    /// A request newer than every result so far is in the game. Older ones that have not ended yet are
    /// stale: they may still land, but they are not what the character is going to look like.
    fn busy(&self) -> bool {
        self.flights.iter().any(|f| f.generation > self.last_done)
    }

    /// The character is back to the committed look and nothing is in progress: a save may go on.
    pub fn safe_to_save(&self) -> bool {
        !self.faulted
            && !self.uncertain
            && self.flights.is_empty()
            && self.preview.is_none()
            && self.desired.is_none()
            && !self.peeking
            && self.shown.as_ref() == Some(&self.committed)
    }

    /// The host's last check before it lets a save through: `worn` is the game's own worn list, read just now.
    /// If the character wears a different set of catalogued pieces than the committed look, the belief was wrong:
    /// the session goes uncertain (a preview dropped, audits scheduled) and the save must wait. This is the
    /// only place the session looks at the *actual* appearance directly; everything else is a belief built from
    /// results. Uncatalogued (body, base) pieces are not compared. Returns `safe_to_save()` as it stands afterwards.
    pub fn observed(&mut self, worn: &[Piece]) -> (bool, Vec<Command>) {
        if self.faulted {
            return (false, Vec::new());
        }
        let known = |p: &&Piece| self.catalog.get(p.item).is_some();
        let mut actual: Vec<u32> = worn.iter().filter(known).map(|p| p.item).collect();
        let mut wanted: Vec<u32> = self.committed.outfit.pieces().iter().filter(known).map(|p| p.item).collect();
        actual.sort_unstable();
        actual.dedup();
        wanted.sort_unstable();
        wanted.dedup();
        let mut out = Vec::new();
        if actual != wanted && !self.suspended && !self.uncertain && self.flights.is_empty() && self.preview.is_none() {
            out = self.mark_uncertain();
        }
        (self.safe_to_save(), out)
    }

    /// The authoritative save barrier. `worn` is a fresh read of the game's worn list. Returns `Go(token)` only if
    /// the session is verified, the game's list matches the committed look right now, and nothing is in flight;
    /// then no request is issued to the game until `end_save`, so no wardrobe operation can interleave with the
    /// save. Otherwise `Wait(..)` and the commands to run (audits, a restore); ask again later. `safe_to_save()`
    /// alone is only an indication; this is the gate. Calling it again with a token out replaces the token.
    pub fn request_save(&mut self, worn: &[Piece], now: u64) -> (SaveGate, Vec<Command>) {
        self.now = self.now.max(now);
        self.save_lock = false;
        if self.faulted {
            return (SaveGate::Wait(SaveWait::Faulted), Vec::new());
        }
        let mut out = Vec::new();
        if !self.saving {
            out.extend(self.interrupt(Interrupt::Saving)); // drops the preview, restores, blocks new previews
        }
        out.extend(self.audit());
        if self.faulted {
            return (SaveGate::Wait(SaveWait::Faulted), out);
        }
        let was_uncertain = self.uncertain;
        let (ok, more) = self.observed(worn);
        out.extend(more);
        if !ok {
            let why = if self.uncertain && !was_uncertain { SaveWait::Mismatch } else { SaveWait::NotReady };
            return (SaveGate::Wait(why), out);
        }
        self.save_lock = true;
        let token = SaveToken { next_gen: self.next_gen, last_done: self.last_done, committed: self.committed.clone() };
        (SaveGate::Go(token), out)
    }

    /// The save is over: true if the token is still valid, meaning nothing changed while it ran (so what was
    /// saved is the committed look). False means a late result arrived meanwhile: the session is uncertain
    /// again and the save should be repeated once it is verified. Either way the lock is released.
    pub fn end_save(&mut self, token: SaveToken) -> bool {
        let valid = !self.faulted
            && !self.uncertain
            && token.next_gen == self.next_gen
            && token.last_done == self.last_done
            && token.committed == self.committed;
        self.save_lock = false;
        self.saving = false;
        valid
    }

    /// Gives up a save without finishing it (the host decided not to save after all).
    pub fn abort_save(&mut self) {
        self.save_lock = false;
        self.saving = false;
    }

    pub fn status(&self) -> Status {
        if self.faulted {
            return Status::Faulted;
        }
        if self.suspended {
            return Status::Suspended;
        }
        if self.saving {
            return Status::Saving;
        }
        if self.restore_failures >= RESTORE_TRIES && self.shown.as_ref() != Some(&self.committed) {
            return Status::RestoreFailed;
        }
        if self.uncertain {
            return if self.audits >= AUDIT_LIMIT { Status::Unverified } else { Status::Verifying };
        }
        if let Some(p) = &self.preview {
            if self.peeking {
                return Status::Peeking;
            }
            if p.failed {
                return Status::Failed(p.piece);
            }
            return if self.shown.as_ref() == Some(&p.look) && !self.busy() { Status::Previewing(p.piece) } else { Status::Loading(p.piece) };
        }
        if let Some(Desired { piece: Some(p), .. }) = &self.desired {
            return Status::Waiting(*p);
        }
        if self.busy() || self.shown.as_ref() != Some(&self.committed) {
            return Status::Restoring;
        }
        Status::Idle
    }

    /// The look the character should have right now.
    fn wanted(&self) -> &Appearance {
        match &self.preview {
            Some(p) if !p.failed && !self.peeking && !self.faulted => &p.look,
            _ => &self.committed,
        }
    }

    fn candidate(&self, piece: Piece) -> Appearance {
        let mut look = self.committed.clone();
        look.outfit.put_on(&self.catalog, piece);
        look
    }

    /// Commands that bring the game to `wanted()`, if it is not there or on its way.
    fn reconcile(&mut self) -> Vec<Command> {
        if self.suspended || self.faulted || self.uncertain || self.save_lock {
            return Vec::new();
        }
        let want = self.wanted().clone();
        let newest = self.flights.iter().filter(|f| f.generation > self.last_done).max_by_key(|f| f.generation);
        if newest.is_some_and(|f| f.target == want) {
            return Vec::new(); // already on its way
        }
        if newest.is_none() && self.shown.as_ref() == Some(&want) {
            return Vec::new();
        }
        if want == self.committed && self.restore_failures >= RESTORE_TRIES {
            return Vec::new(); // gave up; `status()` says RestoreFailed
        }
        let mut out = Vec::new();
        for f in self.flights.iter_mut().filter(|f| !f.cancel_sent) {
            f.cancel_sent = true;
            out.push(Command::Cancel { generation: f.generation });
        }
        self.next_gen += 1;
        let generation = self.next_gen;
        self.flights.push(Flight { generation, target: want.clone(), cancel_sent: false, started: self.now });
        out.push(Command::Show { generation, look: want });
        out
    }

    /// An explicit B, a closed menu or a loading screen's end tries a stuck restore or a stuck verification
    /// again. It does nothing while verification is merely under way, so pressing B fast cannot keep resetting
    /// the clean count.
    fn retry_recovery(&mut self) {
        if self.restore_failures >= RESTORE_TRIES {
            self.restore_failures = 0;
        }
        if self.uncertain && self.audits >= AUDIT_LIMIT {
            self.audits = 0;
            self.clean_streak = 0;
            self.verify_at = self.now;
        }
    }

    /// Drops the preview and everything pending (the part of every interrupt that is the same).
    fn clear_preview(&mut self) {
        if self.preview.as_ref().is_some_and(|p| p.commit) {
            self.commit_lost = true;
        }
        self.desired = None;
        self.preview = None;
        self.peeking = false;
    }

    pub fn input(&mut self, input: Input, now: u64) -> Vec<Command> {
        self.now = self.now.max(now);
        match input {
            Input::Interrupt(kind) => return self.interrupt(kind),
            Input::Resume => {
                self.suspended = false;
                self.restore_failures = 0;
                if self.uncertain {
                    // The game is back (a new world): audit at once, and start the count and the limit afresh.
                    self.audits = 0;
                    self.clean_streak = 0;
                    self.epoch = self.next_gen;
                    self.verify_at = self.now;
                    return self.audit();
                }
                return self.reconcile();
            }
            Input::SaveDone => {
                self.saving = false;
                return Vec::new();
            }
            _ => {}
        }
        if self.faulted || self.suspended || self.saving {
            return Vec::new();
        }
        if self.uncertain && !matches!(input, Input::Discard | Input::Page(_)) {
            return Vec::new(); // no previews, commits or peeks until the actual appearance is verified
        }
        match input {
            Input::Hover(piece) if self.catalog.get(piece.item).is_none() => {
                // An uncatalogued piece cannot be reliably reversed (the engine never takes one off): never
                // previewed. The pointer is on something that cannot be tried, which is like leaving the card.
                if self.preview.is_some() || self.desired.is_some() {
                    self.desired = Some(Desired { piece: None, since: now });
                }
                Vec::new()
            }
            Input::Hover(piece) => {
                let same_as_preview = self.preview.as_ref().is_some_and(|p| p.piece == piece);
                let same_as_pending = self.desired.as_ref().is_some_and(|d| d.piece == Some(piece));
                if same_as_preview {
                    self.desired = None; // already shown (or failed: it is not retried until the hover has left)
                } else if !same_as_pending {
                    self.desired = Some(Desired { piece: Some(piece), since: now });
                }
                Vec::new()
            }
            Input::HoverEnd => {
                let pending_none = self.desired.as_ref().is_some_and(|d| d.piece.is_none());
                if self.preview.is_some() || self.desired.is_some() {
                    if !pending_none {
                        self.desired = Some(Desired { piece: None, since: now });
                    }
                }
                Vec::new()
            }
            Input::Commit => {
                self.commit();
                self.reconcile()
            }
            Input::Discard => {
                self.clear_preview();
                self.retry_recovery();
                let a = self.audit();
                if !a.is_empty() {
                    return a;
                }
                self.reconcile()
            }
            Input::PeekDown => {
                self.peeking = true;
                self.reconcile()
            }
            Input::PeekUp => {
                self.peeking = false;
                self.reconcile()
            }
            Input::Page(pieces) => {
                let mut fresh: Vec<Piece> = Vec::new();
                for p in pieces {
                    if fresh.len() < PREFETCH_MAX && !self.prefetched.contains(&p) && !fresh.contains(&p) {
                        fresh.push(p);
                    }
                }
                if fresh.is_empty() {
                    return Vec::new();
                }
                for p in &fresh {
                    self.prefetched.push_back(*p);
                }
                while self.prefetched.len() > REMEMBER {
                    self.prefetched.pop_front();
                }
                vec![Command::Prefetch(fresh)]
            }
            Input::Interrupt(_) | Input::Resume | Input::SaveDone => unreachable!("handled above"),
        }
    }

    /// A: the previewed piece (or the hovered one whose debounce has not run out) becomes committed, once it
    /// is on the character.
    fn commit(&mut self) {
        // A commits what is displayed (or on its way to the character), never a card whose hover has not
        // finished its debounce: that one has not appeared on the character, so committing it would be an
        // invisible change. Any newer pending hover is dropped; with no preview A does nothing.
        self.desired = None;
        self.peeking = false;
        let ready = self.shown.as_ref().is_some_and(|s| self.preview.as_ref().is_some_and(|p| *s == p.look)) && !self.busy();
        let Some(p) = &mut self.preview else { return };
        if p.failed {
            return;
        }
        if ready {
            self.committed = p.look.clone();
            self.preview = None;
        } else {
            p.commit = true; // committed the moment it is on the character; until then it is only a preview
        }
    }

    /// Call every frame (or at least every few ms): runs out the debounce.
    pub fn tick(&mut self, now: u64) -> Vec<Command> {
        self.now = self.now.max(now);
        if self.faulted {
            return Vec::new();
        }
        // A request the host never answered must not hold the session (and a save) forever.
        let overdue: Vec<u64> = self.flights.iter().filter(|f| now.saturating_sub(f.started) >= FLIGHT_TIMEOUT_MS).map(|f| f.generation).collect();
        let mut out = Vec::new();
        for generation in overdue {
            out.extend(self.completed(generation, Outcome::Uncertain, now)); // the host never answered: it may still be running
        }
        out.extend(self.audit());
        if self.suspended || self.saving {
            return out;
        }
        // While a commit waits for its piece to arrive, the next hover waits too.
        if self.preview.as_ref().is_some_and(|p| p.commit) {
            return out;
        }
        let Some(d) = &self.desired else { return out };
        if now.saturating_sub(d.since) < DEBOUNCE_MS {
            return out;
        }
        let d = self.desired.take().expect("checked above");
        match d.piece {
            Some(piece) => {
                let look = self.candidate(piece);
                self.preview = Some(Preview { piece, look, failed: false, commit: false });
            }
            None => self.preview = None,
        }
        out.extend(self.reconcile());
        out
    }

    fn remember_finished(&mut self, generation: u64) {
        self.finished.push_back(generation);
        while self.finished.len() > FINISHED_KEEP {
            self.finished.pop_front();
        }
    }

    /// The actual appearance can no longer be trusted: drop the preview and every belief, cancel what can be
    /// cancelled, refuse new previews, commits and saves, and schedule the audits that verify the character
    /// against the committed look (the first one `QUIET_MS` from now, so a late equip has landed).
    fn mark_uncertain(&mut self) -> Vec<Command> {
        let mut out = Vec::new();
        self.uncertain = true;
        self.clear_preview();
        for f in self.flights.iter_mut().filter(|f| !f.cancel_sent) {
            f.cancel_sent = true;
            out.push(Command::Cancel { generation: f.generation });
        }
        self.shown = None;
        self.clean_streak = 0;
        self.epoch = self.next_gen;
        self.verify_at = self.now.saturating_add(GRACE_MS);
        out
    }

    /// Starts the next audit if one is due: a request to make the character match the committed look, which
    /// the engine plans against what is really worn, so a piece that landed late is found and taken off.
    fn audit(&mut self) -> Vec<Command> {
        if !self.uncertain || self.suspended || self.faulted || self.save_lock || self.now < self.verify_at || self.audits >= AUDIT_LIMIT {
            return Vec::new();
        }
        if self.flights.iter().any(|f| f.generation > self.last_done) {
            return Vec::new(); // an audit (or a newer request) is already in the game
        }
        self.audits += 1;
        self.next_gen += 1;
        let generation = self.next_gen;
        let look = self.committed.clone();
        self.flights.push(Flight { generation, target: look.clone(), cancel_sent: false, started: self.now });
        vec![Command::Show { generation, look }]
    }

    /// A completion for a request that is not in flight: a duplicate (ignored), one never issued (ignored), or
    /// a late result of a request that was dropped (by a loading screen, say) or that the host gave up on.
    /// The latter may have changed the character, so it never counts as news about the look: it makes the
    /// session uncertain and brings the audits.
    fn late(&mut self, generation: u64, outcome: Outcome) -> Vec<Command> {
        if generation == 0 || generation > self.next_gen || self.faulted {
            return Vec::new();
        }
        let was_abandoned = self.abandoned.iter().position(|g| *g == generation).map(|i| self.abandoned.swap_remove(i)).is_some();
        if !was_abandoned && self.finished.contains(&generation) {
            return Vec::new();
        }
        match outcome {
            Outcome::Cancelled => Vec::new(),
            _ => {
                self.remember_finished(generation);
                self.mark_uncertain()
            }
        }
    }

    /// Request `gen` ended.
    pub fn completed(&mut self, generation: u64, outcome: Outcome, now: u64) -> Vec<Command> {
        self.now = self.now.max(now);
        let Some(pos) = self.flights.iter().position(|f| f.generation == generation) else { return self.late(generation, outcome) };
        let flight = self.flights.remove(pos);
        if outcome == Outcome::Uncertain {
            self.abandoned.push(generation);
            if self.abandoned.len() > FINISHED_KEEP {
                self.abandoned.remove(0);
            }
        } else {
            self.remember_finished(generation);
        }
        let newest_in_flight = self.flights.iter().all(|f| f.generation < generation);
        let clean = outcome == Outcome::Clean || (outcome == Outcome::Refused && flight.target == self.committed);
        // a committed look with pieces that can never be worn is shown as far as it can be: not a failure to retry
        let outcome = if outcome == Outcome::Refused && flight.target == self.committed { Outcome::Applied } else if outcome == Outcome::Refused { Outcome::Failed } else { outcome };
        match outcome {
            Outcome::Faulted => {
                if self.faulted {
                    return Vec::new();
                }
                // Same as `Interrupt::Fault`: cancel the rest, give up, and ask one best-effort restore
                // (the host has switched the game side off and will probably refuse it).
                let mut out: Vec<Command> = self.flights.drain(..).map(|f| Command::Cancel { generation: f.generation }).collect();
                self.clear_preview();
                self.shown = None;
                self.faulted = true;
                self.next_gen += 1;
                out.push(Command::Show { generation: self.next_gen, look: self.committed.clone() });
                return out;
            }
            Outcome::Cancelled => {} // nothing changed
            Outcome::Uncertain => {
                self.last_done = self.last_done.max(generation);
                let mut out = self.mark_uncertain();
                if !flight.cancel_sent {
                    out.push(Command::Cancel { generation }); // the host may still be running it: stop it if it can
                }
                return out;
            }
            Outcome::Applied | Outcome::Clean if self.uncertain => {
                // An audit. Only one that targeted the committed look, was the newest, and found nothing to do
                // counts toward verification; anything else means the game was not as believed: look again.
                let counts = generation > self.last_done && newest_in_flight && flight.target == self.committed && generation > self.epoch;
                self.last_done = self.last_done.max(generation);
                self.shown = None;
                if counts && clean {
                    self.clean_streak += 1;
                    if self.clean_streak >= VERIFY_CLEAN {
                        self.uncertain = false;
                        self.clean_streak = 0;
                        self.audits = 0;
                        self.restore_failures = 0;
                        self.shown = Some(flight.target);
                    } else {
                        self.verify_at = self.now.saturating_add(QUIET_MS);
                    }
                } else {
                    self.clean_streak = 0;
                    self.verify_at = self.now.saturating_add(QUIET_MS);
                }
                return if self.uncertain { Vec::new() } else { self.reconcile() };
            }
            Outcome::Applied | Outcome::Clean => {
                if generation > self.last_done && newest_in_flight {
                    self.shown = Some(flight.target.clone());
                    self.restore_failures = 0;
                    if self.preview.as_ref().is_some_and(|p| p.commit && p.look == flight.target) {
                        self.committed = flight.target.clone();
                        self.preview = None;
                    }
                } else {
                    // Stale: it ran after (or before) something newer; what is worn now is not known.
                    self.shown = None;
                }
                self.last_done = self.last_done.max(generation);
            }
            Outcome::Failed | Outcome::Refused => {
                self.shown = None; // part of it may have happened
                if self.uncertain {
                    self.last_done = self.last_done.max(generation);
                    self.clean_streak = 0;
                    self.verify_at = self.now.saturating_add(QUIET_MS);
                    return Vec::new();
                }
                if generation > self.last_done && newest_in_flight {
                    if let Some(p) = self.preview.as_mut().filter(|p| p.look == flight.target) {
                        p.failed = true;
                        p.commit = false;
                    } else if flight.target == self.committed {
                        self.restore_failures += 1;
                    }
                }
                self.last_done = self.last_done.max(generation);
            }
        }
        self.reconcile()
    }

    /// The host could not even submit request `gen` (the creator is off, the queue is full).
    pub fn refused(&mut self, generation: u64, now: u64) -> Vec<Command> {
        self.now = self.now.max(now);
        let Some(pos) = self.flights.iter().position(|f| f.generation == generation) else { return Vec::new() };
        let flight = self.flights.remove(pos);
        self.remember_finished(generation);
        if self.uncertain {
            self.clean_streak = 0;
            self.verify_at = self.now.saturating_add(QUIET_MS);
            return Vec::new();
        }
        // Nothing reached the game, so what is believed to be worn is unchanged.
        if let Some(p) = self.preview.as_mut().filter(|p| p.look == flight.target) {
            p.failed = true;
            p.commit = false;
        } else if flight.target == self.committed {
            self.restore_failures += 1;
        }
        self.reconcile()
    }

    fn interrupt(&mut self, kind: Interrupt) -> Vec<Command> {
        if self.faulted {
            return Vec::new(); // idempotent: already off
        }
        match kind {
            Interrupt::MenuClosed => {
                self.clear_preview();
                self.retry_recovery();
                let a = self.audit();
                if !a.is_empty() {
                    return a;
                }
                self.reconcile()
            }
            Interrupt::Saving => {
                self.clear_preview();
                self.retry_recovery();
                self.saving = true;
                self.reconcile()
            }
            Interrupt::Loading | Interrupt::ModelChanged => {
                self.clear_preview();
                let out: Vec<Command> = self
                    .flights
                    .iter_mut()
                    .filter(|f| !f.cancel_sent)
                    .map(|f| {
                        f.cancel_sent = true;
                        Command::Cancel { generation: f.generation }
                    })
                    .collect();
                self.flights.clear(); // their completions, if they come, are unknown and ignored
                self.shown = None;
                self.prefetched.clear();
                self.restore_failures = 0;
                self.clean_streak = 0;
                self.audits = 0;
                self.suspended = true;
                out
            }
            Interrupt::Fault => {
                let mut out: Vec<Command> = self.flights.drain(..).map(|f| Command::Cancel { generation: f.generation }).collect();
                self.clear_preview();
                self.faulted = true;
                self.next_gen += 1;
                // Best effort: the host has switched the game side off and will probably refuse it.
                out.push(Command::Show { generation: self.next_gen, look: self.committed.clone() });
                out
            }
        }
    }

    /// The working look changed from outside (a slider, a loaded slot): the preview is dropped and the
    /// character follows the new look.
    pub fn set_committed(&mut self, look: Appearance) -> Vec<Command> {
        self.committed = look;
        self.clear_preview();
        self.restore_failures = 0;
        self.clean_streak = 0;
        self.reconcile()
    }
}

#[cfg(test)]
mod refused_tests {
    use super::*;
    use crate::engine::Failure;
    use crate::GameError;

    fn report(failed: Vec<Failure>) -> Report {
        Report { failed, ..Report::default() }
    }

    #[test]
    fn only_permanent_refusals_are_refused() {
        let wrong = Failure { subject: Subject::Item(1), why: Why::WrongGender };
        let missing = Failure { subject: Subject::Item(2), why: Why::NotInCatalog };
        assert_eq!(Outcome::from_report(&report(vec![wrong.clone(), missing])), Outcome::Refused);
        let game = Failure { subject: Subject::Item(3), why: Why::Game(GameError::NotReady) };
        assert_eq!(Outcome::from_report(&report(vec![wrong, game])), Outcome::Failed);
    }

    #[test]
    fn committed_look_with_unwearable_piece_is_not_asked_again() {
        let mut s = TryOn::new(Arc::new(Catalog::default()), Appearance::new());
        let mut look = Appearance::new();
        look.outfit.put_on(&Catalog::default(), Piece::new(7));
        let mut cmds = s.set_committed(look.clone());
        let mut asked = 0;
        for t in 0..40u64 {
            for c in std::mem::take(&mut cmds) {
                if let Command::Show { generation, .. } = c {
                    asked += 1;
                    cmds.extend(s.completed(generation, Outcome::Refused, t * 1000));
                }
            }
            cmds.extend(s.tick(t * 1000 + 500));
        }
        assert_eq!(asked, 1, "a look the game can only wear in part is shown once, not retried");
        assert_ne!(s.status(), Status::RestoreFailed);
    }
}
