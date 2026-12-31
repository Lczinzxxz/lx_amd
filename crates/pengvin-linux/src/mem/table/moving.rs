//! Pages whose memory is replaced. A driver whose kernel side does not move memory makes new memory, copies the old and
//! shows the new at another offset of its file. What is written to the old memory once the copy began is lost, so from
//! before it until every view shows the new memory a write waits: in the fault handler, or in [`dirty::open`] for one
//! that a system call makes. Reads go on.

use std::cell::Cell;
use std::ops::Range;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering, fence};
use std::time::{Duration, Instant};

use libc::{SIGBUS, SIGSEGV, c_int, siginfo_t, ucontext_t};
use pengvin_probe::MutexGuard;

use super::super::dirty::{self, Faults, Method};
use super::stores::{Store, Stored};
use super::{Access, Inside, Refused, Source, State, Table, pins, table};
use crate::clock::Deadline;
use crate::fault::{self, Order};
use crate::futex;

const MOST: usize = 1024;
const OPENED_FOR: Duration = Duration::from_micros(50);
const BLOCK: usize = 2 << 20;

/// Odd while a move holds writes off [`HELD`].
static TURN: AtomicU32 = AtomicU32::new(0);
static COUNT: AtomicUsize = AtomicUsize::new(0);
static HELD: [[AtomicUsize; 2]; MOST] = [const { [const { AtomicUsize::new(0) }; 2] }; MOST];
/// A bit, by its hash, for each [`BLOCK`] of addresses a move ever held writes off: no fault elsewhere comes from one.
static TOUCHED: [AtomicU64; 1024] = [const { AtomicU64::new(0) }; 1024];

/// What of a view, or of the store's window, shows one page.
#[derive(Clone, Debug)]
struct Part {
    range: Range<usize>,
    offset: u64,
    access: Access,
    method: Method,
    watch: Option<Faults>,
}

impl Part {
    fn writes(&self) -> bool {
        self.access.bits() & libc::PROT_WRITE != 0
    }

    fn faults(&self) -> bool {
        self.method == Method::Faults && self.watch.is_some()
    }
}

#[derive(Debug)]
struct Page {
    store: Store,
    index: usize,
    parts: Vec<Part>,
}

/// Pages nothing writes. The table is held meanwhile, or another view of a page could be made of the old memory, and
/// what is written there would be lost. Not for long: the driver moves 8 pages at a time, 0.7 ms each, and the card
/// stands still with it.
#[must_use]
pub struct Moving {
    pages: Vec<Page>,
    table: MutexGuard<'static, Table>,
    _inside: Inside,
}

fn mprotect(range: &Range<usize>, prot: c_int) -> bool {
    // SAFETY: a committed run of the table or a store's window; its protection makes no reference invalid.
    unsafe { libc::mprotect(range.start as *mut libc::c_void, range.len(), prot) == 0 }
}

fn touched(at: usize) -> (&'static AtomicU64, u64) {
    let hash = ((at / BLOCK) as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 48;
    (&TOUCHED[(hash / 64) as usize], 1 << (hash % 64))
}

fn begin(ranges: &[Range<usize>]) -> bool {
    if ranges.len() > MOST {
        return false;
    }
    for block in ranges.iter().flat_map(|range| range.start / BLOCK..range.end.div_ceil(BLOCK)) {
        let (word, bit) = touched(block * BLOCK);
        word.fetch_or(bit, Ordering::Relaxed);
    }
    for (slot, range) in HELD.iter().zip(ranges) {
        slot[0].store(range.start, Ordering::Relaxed);
        slot[1].store(range.end, Ordering::Relaxed);
    }
    COUNT.store(ranges.len(), Ordering::Relaxed);
    TURN.fetch_add(1, Ordering::SeqCst);
    fence(Ordering::SeqCst);
    true
}

fn end() {
    TURN.fetch_add(1, Ordering::SeqCst);
    futex::wake(&TURN, u32::MAX >> 1);
}

/// The turn that holds writes off some of `[at, end)`.
fn holding(at: usize, end: usize) -> Option<u32> {
    let turn = TURN.load(Ordering::SeqCst);
    (turn & 1 != 0
        && HELD[..COUNT.load(Ordering::Relaxed).min(MOST)]
            .iter()
            .any(|slot| slot[0].load(Ordering::Relaxed) < end && at < slot[1].load(Ordering::Relaxed)))
    .then_some(turn)
}

pub(in crate::mem) fn held_off(at: usize, end: usize) -> bool {
    holding(at, end).is_some()
}

/// Returns once no move holds writes off `[at, end)`. `false` where none did.
pub(in crate::mem) fn waited(at: usize, end: usize) -> bool {
    let mut waited = false;
    while let Some(turn) = holding(at, end) {
        waited = true;
        futex::wait(&TURN, turn, Deadline::Never);
    }
    waited
}

thread_local! {
    /// The last fault this thread was sent back to, and the turn then.
    static SENT_BACK: Cell<(usize, u32)> = const { Cell::new((0, 0)) };
}

/// [`Order::Moving`]: a write waits for the move that holds it off. A fault where pages moved before may come from a
/// move that is over by now, even with another begun since, so its access is tried once more, unless it is one the
/// page's own watch waits for. Async-signal-safe: atomics and a futex.
unsafe fn on_fault(_sig: c_int, info: &siginfo_t, _uc: &mut ucontext_t) -> bool {
    // SAFETY: a memory fault's address.
    let at = unsafe { info.si_addr() } as usize;
    if waited(at, at.saturating_add(1)) {
        return true;
    }
    let (word, bit) = touched(at);
    if word.load(Ordering::Relaxed) & bit == 0 || dirty::armed(at) {
        return false;
    }
    let turn = TURN.load(Ordering::SeqCst);
    SENT_BACK.replace((at, turn)) != (at, turn)
}

fn install() -> bool {
    static INSTALLED: OnceLock<bool> = OnceLock::new();
    *INSTALLED.get_or_init(|| {
        fault::register(Order::Moving, &[SIGSEGV, SIGBUS], on_fault)
            .inspect_err(|why| tracing::error!(%why, "title memory: pages cannot be moved"))
            .is_ok()
    })
}

impl Table {
    fn page_shown(&self, store: Store, offset: u64) -> Result<Page, Refused> {
        let stored = self.stored(store)?;
        let index = offset as usize / stored.pages.grain;
        if index >= stored.pages.offsets.len() || stored.pages.homed {
            return Err(Refused::Asked);
        }
        let mut page = Page { store, index, parts: Vec::new() };
        // Given back meanwhile: nothing shows it.
        if stored.pages.offsets[index].is_none() {
            return Ok(page);
        }
        let first = (index * stored.pages.grain) as u64;
        let len = stored.page_len(index);
        if stored.window != 0 {
            let at = stored.window + first as usize;
            page.parts.push(Part { range: at..at + len, offset: first, access: Access::ReadWrite, method: Method::Kernel, watch: None });
        }
        for view in self.views(store, first, len)? {
            for row in self.rows_over(view) {
                let Source::Store { offset, .. } = row.source else { continue };
                if row.state == State::Committed && row.access != Access::None {
                    let watch = self.watched(row.range.start).map(|(_, watch)| watch);
                    page.parts.push(Part { range: row.range, offset, access: row.access, method: row.method, watch });
                }
            }
        }
        Ok(page)
    }
}

impl Page {
    fn hold_off(&self) -> bool {
        self.parts.iter().filter(|part| part.writes()).all(|part| {
            if part.faults() {
                dirty::hold_back(part.range.start, part.range.end);
            }
            mprotect(&part.range, part.access.bits() & !libc::PROT_WRITE)
        })
    }

    fn let_write(&self) -> bool {
        self.parts.iter().filter(|part| part.writes()).fold(true, |done, part| {
            let given = if part.faults() {
                dirty::let_go(part.range.start, part.range.end, part.access)
            } else {
                mprotect(&part.range, part.access.bits())
            };
            done && given
        })
    }

    fn show(&self, stored: &Stored) -> Result<(), Refused> {
        // Another view may still show the old memory, so none is written before all show the new.
        for part in &self.parts {
            let access = match part.access {
                Access::ReadWrite => Access::Read,
                Access::ReadWriteExecute => Access::ReadExecute,
                access => access,
            };
            for piece in stored.pieces(part.range.start, part.range.len(), part.offset)? {
                stored.reach(&piece, access)?;
            }
        }
        if self.let_write() { Ok(()) } else { Err(Refused::kernel()) }
    }
}

/// Holds writes off the pages `find` gives as store and offset. `None` where one is pinned or opened to be written for
/// longer than `patience`, or cannot be held. What `find` gives with them keeps their stores from closing until the
/// table is held, and is let go then: nothing waits with it.
pub fn hold_writes<Kept>(patience: Duration, find: impl Fn() -> Option<(Vec<(Store, u64)>, Kept)>) -> Option<Moving> {
    if !install() {
        return None;
    }
    let until = Instant::now() + patience;
    loop {
        let (pages, kept) = find()?;
        let (table, inside) = table();
        drop(kept);
        let shown: Vec<Page> = pages.iter().map(|&(store, offset)| table.page_shown(store, offset)).collect::<Result<_, _>>().ok()?;
        let mut written: Vec<Range<usize>> =
            shown.iter().flat_map(|page| &page.parts).filter(|part| part.writes()).map(|part| part.range.clone()).collect();
        written.sort_unstable_by_key(|range| range.start);
        written.dedup_by(|next, range| {
            let joins = range.end == next.start;
            if joins {
                range.end = next.end;
            }
            joins
        });
        // Said first and looked at then, as an opener does it the other way round: one of the two sees the other.
        if !begin(&written) {
            return None;
        }
        let pinned = written.iter().any(|range| table.pinned_to_write(range));
        if !pinned && !written.iter().any(|range| dirty::is_open(range.start, range.end)) {
            let moving = Moving { pages: shown, table, _inside: inside };
            return moving.pages.iter().all(Page::hold_off).then_some(moving);
        }
        end();
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        if pinned {
            pins::let_go_within(table, left);
        } else {
            drop((table, inside));
            std::thread::sleep(OPENED_FOR.min(left));
        }
    }
}

impl Moving {
    /// Maps every view of each page from the offset `offset_of` gives, and lets the writes go on.
    pub fn show(mut self, mut offset_of: impl FnMut(usize) -> Option<u64>) {
        for (asked, page) in std::mem::take(&mut self.pages).into_iter().enumerate() {
            if let Err(why) = self.show_page(&page, || offset_of(asked)) {
                // The title would go on with memory the card no longer sees.
                tracing::error!(%why, page = page.index, "title memory: a moved page cannot be mapped again, stopping");
                crate::sys::exit_now(1);
            }
        }
    }

    fn show_page(&mut self, page: &Page, offset: impl FnOnce() -> Option<u64>) -> Result<(), Refused> {
        let first = &mut self.table.stored_mut(page.store)?.pages.offsets[page.index];
        // Given back before the move began: nothing shows it, and the driver may have let go of it meanwhile.
        if first.is_none() {
            return Ok(());
        }
        *first = Some(offset().ok_or(Refused::Gone)?);
        page.show(self.table.stored(page.store)?)?;
        // The kernel's own watch went with the old mapping.
        for part in page.parts.iter().filter(|part| part.method == Method::Kernel) {
            let Some(watch) = part.watch else { continue };
            let Some((inside, _)) = self.table.watched(part.range.start) else { continue };
            for refused in dirty::committed(part.range.start, part.range.end, watch, part.access) {
                self.table.watched_by(refused, Method::Faults, &inside);
            }
        }
        Ok(())
    }
}

impl Drop for Moving {
    fn drop(&mut self) {
        // Left where they are.
        for page in &self.pages {
            if !page.let_write() {
                tracing::error!(page = page.index, "title memory: a page that did not move cannot be written again");
            }
        }
        end();
    }
}
