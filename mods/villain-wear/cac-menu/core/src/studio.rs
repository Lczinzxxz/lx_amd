//! The host of the try-on session: everything between the interface and the game that is not the game itself.
//! The UI sends `TryOnInput`s and reads `status()`/`committed()`; the game thread calls `frame()` once per frame.
//! Studio owns the session (`TryOn`), the engine and the job executor, turns the session's commands into engine
//! requests, turns finished jobs back into the session's outcomes (`ShowOutcome::from_job`: a timeout or a dropped
//! job is *uncertain*, never "failed" or "cancelled"), prefetches pieces, and gates saving (`request_save` reads
//! the game's own worn list and hands out a token valid only while nothing changes).
//!
//! It speaks to the game only through the `Game` trait and runs no game call outside `frame` and `request_save`,
//! which are for the game thread. Everything here is host-tested with a mock game; the DLL adds the thread and
//! fault-guard around `frame`.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use crate::appearance::Appearance;
use crate::catalog::Catalog;
use crate::engine::{CancelHandle, Engine, Report, Request, Task};
use crate::game::Game;
use crate::jobs::{Executor, Ticket};
use crate::outfit::Piece;
use crate::tryon::{Command, Input, Outcome, SaveGate, SaveToken, Status, TryOn};

/// Requests that may wait in the executor.
const CAPACITY: usize = 64;
/// Frames a job may wait without progress, then it is abandoned (uncertain). 10 s at 60 fps.
const MAX_WAIT_FRAMES: u32 = 600;
const KEEP: usize = 64;
/// Prefetch requests sent to the game per frame.
const PREFETCH_PER_FRAME: usize = 2;
/// Prefetch requests waiting; older ones are dropped (the visible page changed).
const PREFETCH_QUEUE: usize = 64;

pub struct Studio {
    session: TryOn,
    engine: Engine,
    ex: Executor<Task, Report>,
    flights: HashMap<u64, (Ticket, CancelHandle)>,
    prefetch: VecDeque<Piece>,
    /// A fault was reported: nothing more is sent to the game.
    off: bool,
    /// Latencies seen so far (equip to worn, remove to absent, load), for the grace period's calibration.
    latencies: Vec<crate::engine::Latency>,
}

impl Studio {
    /// `committed` is the look the character has now.
    pub fn new(catalog: Arc<Catalog>, committed: Appearance) -> Studio {
        Studio {
            session: TryOn::new(catalog.clone(), committed),
            engine: Engine::new(catalog),
            ex: Executor::new(CAPACITY, MAX_WAIT_FRAMES, KEEP),
            flights: HashMap::new(),
            prefetch: VecDeque::new(),
            off: false,
            latencies: Vec::new(),
        }
    }

    pub fn status(&self) -> Status {
        self.session.status()
    }

    pub fn committed(&self) -> &Appearance {
        self.session.committed()
    }

    pub fn preview_piece(&self) -> Option<Piece> {
        self.session.preview_piece()
    }

    pub fn take_commit_lost(&mut self) -> bool {
        self.session.take_commit_lost()
    }

    /// The session, for read-only questions.
    pub fn session(&self) -> &TryOn {
        &self.session
    }

    /// Everything the engine measured so far (never cleared by the studio).
    pub fn latencies(&self) -> &[crate::engine::Latency] {
        &self.latencies
    }

    pub fn is_off(&self) -> bool {
        self.off
    }

    /// An input from the interface (or an interruption from the game side).
    pub fn input(&mut self, input: Input, now: u64) {
        let cmds = self.session.input(input, now);
        self.run(cmds, now);
    }

    /// Replaces the working look (a slider, a loaded slot).
    pub fn set_committed(&mut self, look: Appearance, now: u64) {
        let cmds = self.session.set_committed(look);
        self.run(cmds, now);
    }

    fn run(&mut self, cmds: Vec<Command>, now: u64) {
        for c in cmds {
            match c {
                Command::Show { generation, look } => {
                    if self.off {
                        let more = self.session.refused(generation, now);
                        self.run(more, now);
                        continue;
                    }
                    let task = Task::new(Request::Apply(look));
                    let handle = task.cancel_handle();
                    match self.ex.submit(task) {
                        Ok(ticket) => {
                            self.flights.insert(generation, (ticket, handle));
                        }
                        Err(_) => {
                            let more = self.session.refused(generation, now);
                            self.run(more, now);
                        }
                    }
                }
                Command::Cancel { generation } => {
                    if let Some((_, handle)) = self.flights.get(&generation) {
                        handle.cancel();
                    }
                }
                Command::Prefetch(pieces) => {
                    for p in pieces {
                        if self.prefetch.len() >= PREFETCH_QUEUE {
                            self.prefetch.pop_front();
                        }
                        self.prefetch.push_back(p);
                    }
                }
            }
        }
    }

    /// One frame, on the game thread: the debounce clock, a few prefetch requests, one step of one job, and
    /// the results of finished jobs.
    pub fn frame(&mut self, game: &mut dyn Game, now: u64) {
        let cmds = self.session.tick(now);
        self.run(cmds, now);
        if !self.off {
            for _ in 0..PREFETCH_PER_FRAME {
                let Some(p) = self.prefetch.pop_front() else { break };
                let _ = game.request(p); // a failed prefetch is only a missed head start
            }
            let engine = &self.engine;
            self.ex.pump(1, |task| engine.step(game, task));
        }
        let gens: Vec<u64> = self.flights.keys().copied().collect();
        for generation in gens {
            let ticket = self.flights[&generation].0;
            let Some(done) = self.ex.take(ticket) else { continue };
            self.flights.remove(&generation);
            if let crate::jobs::Outcome::Done(r) = &done {
                self.latencies.extend(r.latencies.iter().copied());
            }
            let outcome = Outcome::from_job(&done);
            if outcome == Outcome::Faulted {
                self.off = true;
                self.ex.close();
            }
            let more = self.session.completed(generation, outcome, now);
            self.run(more, now);
        }
    }

    /// The save barrier, on the game thread. Reads the game's worn list itself (fresh), asks the session, and
    /// returns `Go(token)` only if the look is verified right now. While a token is out nothing is sent to the
    /// game: call `end_save` when the save is over.
    pub fn request_save(&mut self, game: &mut dyn Game, now: u64) -> SaveGate {
        let worn = match game.worn() {
            Ok(w) => w,
            Err(crate::game::GameError::Fault(_)) => {
                self.off = true;
                self.ex.close();
                let cmds = self.session.input(Input::Interrupt(crate::tryon::Interrupt::Fault), now);
                self.run(cmds, now);
                return SaveGate::Wait(crate::tryon::SaveWait::Faulted);
            }
            Err(_) => return SaveGate::Wait(crate::tryon::SaveWait::NotReady), // cannot see the game: not safe
        };
        let (gate, cmds) = self.session.request_save(&worn, now);
        self.run(cmds, now);
        gate
    }

    pub fn end_save(&mut self, token: SaveToken) -> bool {
        self.session.end_save(token)
    }

    pub fn abort_save(&mut self) {
        self.session.abort_save();
    }
}
