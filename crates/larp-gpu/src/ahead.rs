//! Upload memory made ahead of its need, on a thread of ours.
//!
//! Upload memory is made where it runs out: a heap of upload memory for
//! placed buffers (`crate::heaps`, 128 MB) and an arena of the texture
//! events' uploads (`crate::texevents`, 32 MB) were made by the thread that
//! found no room, often a title thread while it drives into a new area, and
//! a heap of upload memory is a driver call of some milliseconds. With
//! `LARP_UPLOAD_AHEAD=1` (off by default in LX):
//!
//! - **Ahead.** Where a kind is used past three quarters of what it holds
//!   and has no spare, its next one is asked of a thread of ours, below
//!   normal priority ([`ask`]), which makes it and leaves it as the spare.
//!   The reserve is bounded: at most one spare of each kind, and at most
//!   [`MOST_HELD`] bytes made ahead and not used yet, all kinds together; none
//!   while the PC's memory is tight (`crate::lowram`). The spare counts as
//!   held until its first piece is cut or it goes ([`spent`]).
//! - **One maker at a time.** One thread makes memory of a kind at a time
//!   ([`turn`]): a thread that finds no room while another makes one waits
//!   for that one to be in place and looks again, so that it takes its room
//!   instead of making one more. It waits at most [`WAIT_MOST`]: past it, it
//!   makes its own, as before.
//!
//! The other users' upload arenas (`crate::staging`, 16 MB) are placed
//! buffers cut from the heaps of upload memory: their making finds a heap
//! made ahead, and is otherwise a placement, not a heap's making.
//!
//! Off (the default in LX: it changes when upload memory is made and how
//! much is held ahead), every kind is made where it runs out, by each thread
//! that runs out, as before.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Bytes made ahead and not used yet, at most (all kinds).
pub(crate) const MOST_HELD: u64 = 256 << 20;
/// How long a thread short of memory waits for another's making of it.
const WAIT_MOST: Duration = Duration::from_millis(250);

/// Whether memory is made ahead and by one thread at a time:
/// `LARP_UPLOAD_AHEAD`, off unless set to an on word (Clancy runs it by default; LX
/// leaves it opt-in, as it holds up to [`MOST_HELD`] of upload memory ahead).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = larp_core::switch::on("LARP_UPLOAD_AHEAD");
        tracing::info!(
            on,
            most_mb = MOST_HELD >> 20,
            "upload memory: the next heap or arena made ahead on a thread of ours, one maker at a time (LARP_UPLOAD_AHEAD)"
        );
        on
    })
}

/// Whether `used` bytes of `all` are past three quarters.
pub(crate) fn past(used: u64, all: u64) -> bool {
    u128::from(used) * 4 > u128::from(all) * 3
}

/// Bytes made ahead and not used yet.
static HELD: AtomicU64 = AtomicU64::new(0);

/// Whether a kind may have `bytes` more made ahead now: it is `full` (past
/// three quarters), has no `spare`, the reserve stays within [`MOST_HELD`]
/// with it, and the PC's memory is not `tight`.
fn may_make_for(full: bool, spare: bool, held: u64, bytes: u64, tight: bool) -> bool {
    full && !spare && !tight && held.saturating_add(bytes) <= MOST_HELD
}

/// [`may_make_for`] with the switch, the reserve and the PC's memory now.
pub(crate) fn may_make(full: bool, spare: bool, bytes: u64) -> bool {
    on() && may_make_for(full, spare, HELD.load(Relaxed), bytes, crate::lowram::tight())
}

/// `bytes` were made ahead and wait as a spare.
pub(crate) fn held(bytes: u64) {
    HELD.fetch_add(bytes, Relaxed);
}

/// A spare of `bytes` made ahead was used or went.
pub(crate) fn spent(bytes: u64) {
    let _ = HELD.fetch_update(Relaxed, Relaxed, |h| Some(h.saturating_sub(bytes)));
}

/// What is made: a heap of upload memory, an arena.
#[derive(Clone, Copy)]
pub(crate) enum What {
    Heap = 0,
    Arena = 1,
}

/// Per [`What`], made ahead and made where it ran out; then the waits for
/// another thread's making.
static COUNT: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// One `what` was made, `ahead` or where it ran out.
pub(crate) fn made(what: What, ahead: bool) {
    COUNT[what as usize * 2 + usize::from(!ahead)].fetch_add(1, Relaxed);
}

/// For the line of `crate::made`: heaps made ahead and where they ran out,
/// arenas the same, waits for another's making; bytes held ahead now.
pub(crate) fn counts() -> ([u64; 5], u64) {
    (COUNT.each_ref().map(|c| c.load(Relaxed)), HELD.load(Relaxed))
}

/// Who makes memory of a kind now: the kinds being made, under one lock,
/// with a signal at each making's end.
pub(crate) struct Gate {
    state: Mutex<GateState>,
    moved: Condvar,
}

struct GateState {
    /// The kinds being made, and whether by the thread of ours.
    making: Vec<(&'static str, bool)>,
    /// Threads waiting for one.
    waiting: usize,
}

/// The right to make memory of a kind: the others that find no room wait
/// for it to be dropped, which its holder does once what it made is in place
/// (or nothing was made).
pub(crate) struct Ticket {
    gate: &'static Gate,
    kind: &'static str,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let mut g = self.gate.state.lock().unwrap_or_else(|e| e.into_inner());
        g.making.retain(|&(k, _)| k != self.kind);
        drop(g);
        self.gate.moved.notify_all();
    }
}

/// A thread's turn at memory of a kind it found no room in.
pub(crate) enum Turn {
    /// It makes it: with a ticket that the others wait for, or with none
    /// (the switch off, or another's making took past [`WAIT_MOST`]).
    Make(Option<Ticket>),
    /// Another thread's making of it ended meanwhile: look for room again.
    Again,
}

impl Gate {
    pub(crate) const fn new() -> Gate {
        Gate { state: Mutex::new(GateState { making: Vec::new(), waiting: 0 }), moved: Condvar::new() }
    }

    /// The ticket for `kind` where no one holds it, for the thread of ours.
    pub(crate) fn try_ticket(&'static self, kind: &'static str) -> Option<Ticket> {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if g.making.iter().any(|&(k, _)| k == kind) {
            return None;
        }
        g.making.push((kind, true));
        Some(Ticket { gate: self, kind })
    }

    /// The turn of a thread that found no room of `kind`: the ticket where
    /// no one holds it; else a wait for the holder (counted), at most `most`,
    /// and [`Turn::Again`] where its making ended, or [`Turn::Make`] with no
    /// ticket where it did not. A holder that is the thread of ours runs at
    /// normal priority from here to the end of its job ([`hurry`]): a title
    /// thread waits for it.
    pub(crate) fn turn(&'static self, kind: &'static str, most: Duration) -> Turn {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(&(_, ours)) = g.making.iter().find(|&&(k, _)| k == kind) else {
            g.making.push((kind, false));
            return Turn::Make(Some(Ticket { gate: self, kind }));
        };
        if ours {
            hurry();
        }
        COUNT[4].fetch_add(1, Relaxed);
        let until = Instant::now() + most;
        g.waiting += 1;
        let turn = loop {
            if !g.making.iter().any(|&(k, _)| k == kind) {
                break Turn::Again;
            }
            let Some(left) = until.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) else {
                break Turn::Make(None);
            };
            g = self.moved.wait_timeout(g, left).unwrap_or_else(|e| e.into_inner()).0;
        };
        g.waiting -= 1;
        turn
    }
}

/// The gate of the layer's upload memory.
static GATE: Gate = Gate::new();

/// [`Gate::turn`] at the layer's gate for `kind`; with the switch off a
/// making with no ticket, as before.
pub(crate) fn turn(kind: &'static str) -> Turn {
    if on() { GATE.turn(kind, WAIT_MOST) } else { Turn::Make(None) }
}

/// [`Gate::try_ticket`] at the layer's gate, for the thread of ours.
pub(crate) fn try_ticket(kind: &'static str) -> Option<Ticket> {
    GATE.try_ticket(kind)
}

/// The jobs asked and not yet run (each once in the queue).
static ASKED: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// The thread of ours, started at the first ask; `None` if it could not be.
fn thread() -> Option<&'static Arc<crate::work_queue::WorkQueue<fn()>>> {
    static THREAD: OnceLock<Option<Arc<crate::work_queue::WorkQueue<fn()>>>> = OnceLock::new();
    THREAD
        .get_or_init(|| {
            crate::work_queue::spawn_pool("larp-upload-ahead", 1, Some(8), below_normal, |job: fn()| {
                ASKED.lock().unwrap_or_else(|e| e.into_inner()).retain(|&j| j != job as usize);
                job();
                // (Back down, if a waiter raised it: [`hurry`].)
                below_normal();
            })
        })
        .as_ref()
}

/// The thread of ours, as a handle another thread can raise ([`hurry`]); 0
/// before it starts or where none could be opened.
static WORKER: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// The thread of ours' priority, set as it starts and after each job: below
/// normal, so that what it makes ahead takes no time of the title's threads.
fn below_normal() {
    use windows::Win32::System::Threading::{
        GetCurrentThread, GetCurrentThreadId, OpenThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        THREAD_SET_LIMITED_INFORMATION,
    };
    if WORKER.load(Relaxed) == 0 {
        // SAFETY: a handle of this thread, kept for the process's life.
        if let Ok(h) = unsafe { OpenThread(THREAD_SET_LIMITED_INFORMATION, false, GetCurrentThreadId()) } {
            WORKER.store(h.0 as isize, Relaxed);
        }
    }
    // SAFETY: the calling thread's own priority.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
}

/// A title thread waits for what the thread of ours makes: it runs at
/// normal priority until its job ends, so that a busy CPU does not leave
/// the waiter behind a thread below it.
fn hurry() {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Threading::{SetThreadPriority, THREAD_PRIORITY_NORMAL};
    let h = WORKER.load(Relaxed);
    if h != 0 {
        // SAFETY: the thread of ours' handle, open for the process's life.
        let _ = unsafe { SetThreadPriority(HANDLE(h as *mut core::ffi::c_void), THREAD_PRIORITY_NORMAL) };
    }
}

/// Asks the thread of ours to run `job` (which makes a spare ahead where it
/// is still wanted), unless it is asked already. Never waits for it.
pub(crate) fn ask(job: fn()) {
    if !on() {
        return;
    }
    {
        let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
        if asked.contains(&(job as usize)) {
            return;
        }
        asked.push(job as usize);
    }
    if !thread().is_some_and(|t| t.push(job)) {
        ASKED.lock().unwrap_or_else(|e| e.into_inner()).retain(|&j| j != job as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn past_three_quarters() {
        assert!(!past(96, 128));
        assert!(past(97, 128));
        assert!(!past(0, 0));
    }

    #[test]
    fn the_reserve_is_one_spare_of_a_full_kind_within_its_bound_and_none_when_tight() {
        const H: u64 = 128 << 20;
        assert!(may_make_for(true, false, 0, H, false));
        // Not past three quarters, a spare there already, the PC's memory tight.
        assert!(!may_make_for(false, false, 0, H, false));
        assert!(!may_make_for(true, true, 0, H, false));
        assert!(!may_make_for(true, false, 0, H, true));
        // Within the bound, all kinds together.
        assert!(may_make_for(true, false, MOST_HELD - H, H, false));
        assert!(!may_make_for(true, false, MOST_HELD - H + 1, H, false));
        assert!(!may_make_for(true, false, u64::MAX, H, false));
    }

    #[test]
    fn spent_never_goes_below_zero() {
        // (The test's own bytes, so that other tests' do not matter.)
        let before = HELD.load(Relaxed);
        held(32);
        spent(32);
        assert_eq!(HELD.load(Relaxed), before);
        spent(u64::MAX);
        assert_eq!(HELD.load(Relaxed), 0);
        held(before);
    }

    #[test]
    fn one_thread_makes_a_kind_and_the_others_wait_and_look_again() {
        static G: Gate = Gate::new();
        static MADE: AtomicUsize = AtomicUsize::new(0);
        static AGAIN: AtomicUsize = AtomicUsize::new(0);
        // One room, made by the first thread to find none; the others take it.
        static ROOM: Mutex<bool> = Mutex::new(false);
        let threads: Vec<_> = (0..8)
            .map(|_| {
                std::thread::spawn(|| {
                    loop {
                        if *ROOM.lock().unwrap() {
                            return;
                        }
                        match G.turn("test kind", Duration::from_secs(30)) {
                            Turn::Make(ticket) => {
                                assert!(ticket.is_some());
                                std::thread::sleep(Duration::from_millis(50));
                                MADE.fetch_add(1, Relaxed);
                                *ROOM.lock().unwrap() = true;
                                drop(ticket);
                            }
                            Turn::Again => {
                                AGAIN.fetch_add(1, Relaxed);
                            }
                        }
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(MADE.load(Relaxed), 1);
    }

    #[test]
    fn a_ticket_is_one_holders_per_kind_and_free_again_when_dropped() {
        static G: Gate = Gate::new();
        let a = G.try_ticket("a").unwrap();
        assert!(G.try_ticket("a").is_none());
        let b = G.try_ticket("b").unwrap();
        // A holder that takes past the wait: the waiter makes its own, with no ticket.
        assert!(matches!(G.turn("a", Duration::from_millis(5)), Turn::Make(None)));
        drop(a);
        assert!(matches!(G.turn("a", Duration::from_millis(5)), Turn::Make(Some(_))));
        drop(b);
    }

    #[test]
    fn a_waiter_looks_again_once_the_making_ends_even_if_nothing_was_made() {
        static G: Gate = Gate::new();
        let ticket = G.try_ticket("k").unwrap();
        let waiter = std::thread::spawn(|| matches!(G.turn("k", Duration::from_secs(30)), Turn::Again));
        while G.state.lock().unwrap().waiting == 0 {
            std::thread::yield_now();
        }
        drop(ticket);
        assert!(waiter.join().unwrap());
    }
}
