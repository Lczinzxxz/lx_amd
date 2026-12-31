//! A bounded job queue between the UI thread (submits, polls) and the game thread (runs jobs, once
//! per frame). A job that cannot finish yet answers `Step::Wait` and is run again next frame, up to
//! a frame limit, so a multi-frame operation (ask the game for a piece, wait for it to load, put it on)
//! never blocks the game thread. Nothing here knows the game.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ticket(pub u64);

/// What a job answers when it is run for a frame.
#[derive(Debug, PartialEq, Eq)]
pub enum Step<R> {
    Done(R),
    /// Run me again next frame; I am waiting on the game (counts toward the frame limit).
    Wait,
    /// Run me again next frame; I made progress (starts the frame limit over).
    Progress,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome<R> {
    Done(R),
    /// Still waiting after the frame limit.
    TimedOut,
    /// Dropped by `cancel_all` before it finished.
    Cancelled,
}

/// Why a job was not queued.
#[derive(Debug, PartialEq, Eq)]
pub enum SubmitError {
    /// `capacity` jobs already wait.
    Full,
    /// `close` was called: no job is accepted any more.
    Closed,
}

struct Entry<J> {
    ticket: Ticket,
    job: J,
    /// Frames waited since the last progress.
    waited: u32,
    /// Frames since it was queued, whatever it answered.
    age: u32,
}

struct Inner<J, R> {
    next: u64,
    /// Set by `close`; checked under the same lock as the queue, so a job can never slip in after it.
    closed: bool,
    /// Bumped by `cancel_all`; a job run under an older epoch is dropped when it comes back.
    epoch: u64,
    queue: VecDeque<Entry<J>>,
    /// Tickets of jobs taken out of the queue by a running `pump`. If that `pump` never returns (a
    /// fault abandoned it), `cancel_all` still resolves them.
    inflight: Vec<Ticket>,
    done: HashMap<u64, Outcome<R>>,
    /// Finished tickets in order, to forget the oldest result once `keep` is passed.
    order: VecDeque<u64>,
}

pub struct Executor<J, R> {
    inner: Mutex<Inner<J, R>>,
    capacity: usize,
    max_frames: u32,
    keep: usize,
}

impl<J, R> Executor<J, R> {
    /// `capacity` jobs may wait at once; a job may answer `Wait` for `max_frames` frames in a row and
    /// lives at most ten times that in all (so a job that only ever reports progress still ends); the
    /// last `keep` outcomes stay until taken.
    pub fn new(capacity: usize, max_frames: u32, keep: usize) -> Self {
        Executor {
            inner: Mutex::new(Inner {
                next: 1,
                closed: false,
                epoch: 0,
                queue: VecDeque::new(),
                inflight: Vec::new(),
                done: HashMap::new(),
                order: VecDeque::new(),
            }),
            capacity,
            max_frames,
            keep,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner<J, R>> {
        // A panic in another thread must not wedge the game thread: the data is still consistent.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Queues a job; `Full` when `capacity` jobs already wait.
    pub fn submit(&self, job: J) -> Result<Ticket, SubmitError> {
        let mut g = self.lock();
        if g.closed {
            return Err(SubmitError::Closed);
        }
        if g.queue.len() >= self.capacity {
            return Err(SubmitError::Full);
        }
        let ticket = Ticket(g.next);
        g.next += 1;
        g.queue.push_back(Entry { ticket, job, waited: 0, age: 0 });
        Ok(ticket)
    }

    /// Jobs waiting to run.
    pub fn pending(&self) -> usize {
        self.lock().queue.len()
    }

    /// The outcome of a finished job, once; `None` while it still waits (or was forgotten).
    pub fn take(&self, ticket: Ticket) -> Option<Outcome<R>> {
        let mut g = self.lock();
        let out = g.done.remove(&ticket.0)?;
        g.order.retain(|t| *t != ticket.0);
        Some(out)
    }

    fn finish(&self, g: &mut Inner<J, R>, ticket: Ticket, outcome: Outcome<R>) {
        g.done.insert(ticket.0, outcome);
        g.order.push_back(ticket.0);
        while g.order.len() > self.keep {
            if let Some(old) = g.order.pop_front() {
                g.done.remove(&old);
            }
        }
    }

    /// Runs up to `budget` waiting jobs, each once, on the calling (game) thread, oldest first.
    /// Jobs that answer `Wait` or `Progress` keep their place at the front. The lock is not held while
    /// `run` runs, so the UI thread can submit, poll and cancel meanwhile; a job cancelled while it ran
    /// is dropped when it comes back. Returns how many were run.
    pub fn pump(&self, budget: usize, mut run: impl FnMut(&mut J) -> Step<R>) -> usize {
        let (mut batch, epoch): (Vec<Entry<J>>, u64) = {
            let mut g = self.lock();
            let n = budget.min(g.queue.len());
            let batch: Vec<Entry<J>> = g.queue.drain(..n).collect();
            g.inflight.extend(batch.iter().map(|e| e.ticket));
            (batch, g.epoch)
        };
        let ran = batch.len();
        let mut again = Vec::new();
        for mut e in batch.drain(..) {
            if self.lock().epoch != epoch {
                continue; // cancelled before its turn: already resolved as Cancelled
            }
            let step = run(&mut e.job);
            let mut g = self.lock();
            if g.epoch != epoch {
                continue; // cancelled while it ran
            }
            g.inflight.retain(|t| *t != e.ticket);
            e.age += 1;
            match step {
                Step::Done(r) => self.finish(&mut g, e.ticket, Outcome::Done(r)),
                Step::Progress if e.age <= self.max_frames.saturating_mul(10) => {
                    e.waited = 0;
                    again.push(e);
                }
                Step::Wait if e.waited < self.max_frames && e.age <= self.max_frames.saturating_mul(10) => {
                    e.waited += 1;
                    again.push(e);
                }
                _ => self.finish(&mut g, e.ticket, Outcome::TimedOut),
            }
        }
        if !again.is_empty() {
            let mut g = self.lock();
            if g.epoch == epoch {
                for e in again.into_iter().rev() {
                    g.queue.push_front(e);
                }
            }
        }
        ran
    }

    /// Cancels everything and refuses every later `submit`, as one step: a job submitted at the same
    /// moment is either cancelled here or refused, never left waiting. Returns how many were cancelled.
    pub fn close(&self) -> usize {
        self.lock().closed = true;
        self.cancel_all()
    }

    /// Drops every waiting and running job (the DLL is unloading, a fault, or the player model changed);
    /// each ticket resolves as `Cancelled`.
    pub fn cancel_all(&self) -> usize {
        let mut g = self.lock();
        g.epoch += 1;
        let mut dropped: Vec<Ticket> = g.queue.drain(..).map(|e| e.ticket).collect();
        dropped.append(&mut g.inflight);
        for t in &dropped {
            self.finish(&mut g, *t, Outcome::Cancelled);
        }
        dropped.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jobs_run_in_order_and_results_are_taken_once() {
        let ex: Executor<u32, u32> = Executor::new(8, 10, 8);
        let a = ex.submit(1).unwrap();
        let b = ex.submit(2).unwrap();
        assert_eq!(ex.take(a), None);
        assert_eq!(ex.pump(10, |j| Step::Done(*j * 10)), 2);
        assert_eq!(ex.take(a), Some(Outcome::Done(10)));
        assert_eq!(ex.take(a), None);
        assert_eq!(ex.take(b), Some(Outcome::Done(20)));
        assert_eq!(ex.pending(), 0);
    }

    #[test]
    fn budget_limits_jobs_per_frame() {
        let ex: Executor<u32, u32> = Executor::new(8, 10, 8);
        for i in 0..5 {
            ex.submit(i).unwrap();
        }
        assert_eq!(ex.pump(2, |j| Step::Done(*j)), 2);
        assert_eq!(ex.pending(), 3);
    }

    #[test]
    fn waiting_job_keeps_its_place_and_runs_next_frame() {
        let ex: Executor<(u32, u32), u32> = Executor::new(8, 10, 8); // (id, frames still to wait)
        let slow = ex.submit((1, 2)).unwrap();
        let fast = ex.submit((2, 0)).unwrap();
        let mut order = Vec::new();
        let mut run = |j: &mut (u32, u32)| {
            order.push(j.0);
            if j.1 > 0 {
                j.1 -= 1;
                Step::Wait
            } else {
                Step::Done(j.0)
            }
        };
        ex.pump(10, &mut run); // slow waits, fast done
        assert_eq!(ex.take(fast), Some(Outcome::Done(2)));
        ex.pump(10, &mut run);
        ex.pump(10, &mut run);
        assert_eq!(ex.take(slow), Some(Outcome::Done(1)));
        assert_eq!(order, vec![1, 2, 1, 1]);
    }

    #[test]
    fn waiting_jobs_stay_ahead_of_newer_ones_in_order() {
        let ex: Executor<u32, u32> = Executor::new(8, 10, 8);
        ex.submit(1).unwrap();
        ex.submit(2).unwrap();
        ex.pump(10, |_| Step::Wait);
        ex.submit(3).unwrap();
        let mut seen = Vec::new();
        ex.pump(10, |j| {
            seen.push(*j);
            Step::Done(0)
        });
        assert_eq!(seen, vec![1, 2, 3]);
    }

    #[test]
    fn a_job_that_waits_too_long_times_out() {
        let ex: Executor<u32, u32> = Executor::new(8, 3, 8);
        let t = ex.submit(1).unwrap();
        for _ in 0..3 {
            ex.pump(10, |_| Step::Wait);
            assert_eq!(ex.take(t), None);
        }
        ex.pump(10, |_| Step::Wait);
        assert_eq!(ex.take(t), Some(Outcome::TimedOut));
        assert_eq!(ex.pending(), 0);
    }

    #[test]
    fn progress_restarts_the_frame_limit() {
        let ex: Executor<u32, u32> = Executor::new(8, 2, 8);
        let t = ex.submit(0).unwrap();
        // Alternating wait/progress never times out; two waits in a row would.
        for _ in 0..10 {
            ex.pump(1, |_| Step::Wait);
            ex.pump(1, |_| Step::Progress);
        }
        assert_eq!(ex.take(t), None);
        for _ in 0..3 {
            ex.pump(1, |_| Step::Wait);
        }
        assert_eq!(ex.take(t), Some(Outcome::TimedOut));
    }

    #[test]
    fn a_job_that_only_reports_progress_still_ends() {
        let ex: Executor<u32, u32> = Executor::new(8, 3, 8);
        let t = ex.submit(0).unwrap();
        for _ in 0..40 {
            ex.pump(1, |_| Step::Progress);
        }
        assert_eq!(ex.take(t), Some(Outcome::TimedOut));
    }

    #[test]
    fn cancel_during_a_run_drops_the_job_when_it_comes_back() {
        let ex = std::sync::Arc::new(Executor::<u32, u32>::new(8, 10, 8));
        let t = ex.submit(1).unwrap();
        let ex2 = ex.clone();
        ex.pump(1, |_| {
            ex2.cancel_all();
            Step::Wait
        });
        assert_eq!(ex.take(t), Some(Outcome::Cancelled));
        assert_eq!(ex.pending(), 0);
        // And a job that finishes after being cancelled does not overwrite the Cancelled outcome.
        let t = ex.submit(2).unwrap();
        let ex3 = ex.clone();
        ex.pump(1, |_| {
            ex3.cancel_all();
            Step::Done(99)
        });
        assert_eq!(ex.take(t), Some(Outcome::Cancelled));
    }

    #[test]
    fn a_pump_abandoned_by_a_fault_leaves_no_lost_ticket() {
        let ex: Executor<u32, u32> = Executor::new(8, 10, 8);
        let running = ex.submit(1).unwrap();
        let queued = ex.submit(2).unwrap();
        // A fault never returns from `run`; a panic caught here stands in for it.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            ex.pump(1, |_| -> Step<u32> { panic!("fault") });
        }));
        assert_eq!(ex.take(running), None);
        assert_eq!(ex.cancel_all(), 2);
        assert_eq!(ex.take(running), Some(Outcome::Cancelled));
        assert_eq!(ex.take(queued), Some(Outcome::Cancelled));
    }

    #[test]
    fn full_queue_refuses_and_cancel_reports() {
        let ex: Executor<u32, u32> = Executor::new(2, 10, 8);
        let a = ex.submit(1).unwrap();
        ex.submit(2).unwrap();
        assert_eq!(ex.submit(3), Err(SubmitError::Full));
        assert_eq!(ex.cancel_all(), 2);
        assert_eq!(ex.take(a), Some(Outcome::Cancelled));
        assert!(ex.submit(3).is_ok());
    }

    #[test]
    fn close_cancels_and_refuses_with_no_job_left_behind() {
        let ex = std::sync::Arc::new(Executor::<u32, u32>::new(100_000, 10, 8));
        let a = ex.submit(1).unwrap();
        assert_eq!(ex.close(), 1);
        assert_eq!(ex.take(a), Some(Outcome::Cancelled));
        assert_eq!(ex.submit(2), Err(SubmitError::Closed));
        // Racing submitters against close: every accepted ticket ends Cancelled or was refused.
        for _ in 0..50 {
            let ex = std::sync::Arc::new(Executor::<u32, u32>::new(100_000, 10, 100_000));
            let gate = std::sync::Arc::new(std::sync::Barrier::new(3));
            let subs: Vec<_> = (0..2)
                .map(|_| {
                    let (ex, gate) = (ex.clone(), gate.clone());
                    std::thread::spawn(move || {
                        gate.wait();
                        (0..200).filter_map(|i| ex.submit(i).ok()).collect::<Vec<_>>()
                    })
                })
                .collect();
            gate.wait();
            ex.close();
            let tickets: Vec<Ticket> = subs.into_iter().flat_map(|h| h.join().unwrap()).collect();
            assert_eq!(ex.pending(), 0);
            for t in tickets {
                assert_eq!(ex.take(t), Some(Outcome::Cancelled));
            }
        }
    }

    #[test]
    fn old_results_are_forgotten_past_keep() {
        let ex: Executor<u32, u32> = Executor::new(8, 10, 2);
        let t: Vec<_> = (0..3).map(|i| ex.submit(i).unwrap()).collect();
        ex.pump(10, |j| Step::Done(*j));
        assert_eq!(ex.take(t[0]), None);
        assert_eq!(ex.take(t[1]), Some(Outcome::Done(1)));
        assert_eq!(ex.take(t[2]), Some(Outcome::Done(2)));
    }

    #[test]
    fn the_ui_thread_can_submit_while_the_game_thread_runs_a_job() {
        let ex = std::sync::Arc::new(Executor::<u32, u32>::new(8, 10, 8));
        ex.submit(1).unwrap();
        let ex2 = ex.clone();
        // Submitting from inside `run` would deadlock if the lock were held while running.
        ex.pump(1, |_| {
            ex2.submit(2).unwrap();
            Step::Done(0)
        });
        assert_eq!(ex.pending(), 1);
    }
}
