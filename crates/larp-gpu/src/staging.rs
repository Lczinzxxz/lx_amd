//! Upload memory for bytes the CPU sends to buffers in the card's memory.
//! A user cuts a piece of `n` bytes, writes the bytes into it, and queues a
//! copy out of it; the submission that takes the copy marks the piece taken
//! by its number. Pieces are cut from arenas of [`ARENA`] bytes, and an arena
//! is cut from again once nothing waits in it and the highest submission
//! that took a piece of it has finished. A piece of more than
//! [`ARENA_PIECE_MOST`] bytes is an upload buffer of its own, which the
//! caller retires once its copy is on a queue.
//!
//! Each user keeps its own [`Staging`] behind its own lock (the buffer
//! objects' uploads, `crate::shadow`; the fed heap, `crate::heapfeed`): the
//! arenas are written only under it.
//!
//! The lock protects the arenas; the host's call that makes upload memory is
//! made with no lock held, since the submitting thread waits for the users'
//! locks. So [`Staging::cut`] never makes memory: where no arena has room
//! and none is free, or the piece is a buffer of its own, it says what is
//! wanted ([`Want`]). The user lets its lock go, has it made
//! ([`Want::make`]), takes the lock again and cuts the piece from what was
//! made ([`Staging::cut_with`]). The current arena stays warm. Other arenas
//! can be retired under pressure or after an idle period once the submission
//! that last used them ends.
//!
//! What the users keep for it: a piece's bytes are read and its copy queued
//! in one section of the user's lock, the cut included, so that a later
//! copy holds later bytes whichever threads make them.
//!
//! [`Spares`] is apart from that: under `LARP_UPLOAD_RECYCLE=1` it parks the
//! arenas `crate::pieces` and `crate::texevents` replace, which count no
//! pieces and number no copies, to be cut from again.

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use crate::host::host;

/// Bytes of an upload arena.
const ARENA: u64 = 16 << 20;
/// An upload of more than this gets a buffer of its own.
const ARENA_PIECE_MOST: u64 = 4 << 20;

/// `LARP_STAGING_CARD=1` (off by default): native Windows also tries card-mapped arenas,
/// within the VRAM budget as under Wine, of 32 MiB with pieces up to 16 MiB.
fn card_staging() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_STAGING_CARD").is_ok_and(|v| v.trim() == "1"))
}

/// Bytes of an arena of this run.
fn arena_bytes() -> u64 {
    if card_staging() { 32 << 20 } else { ARENA }
}

/// The most this run cuts from an arena.
fn piece_most() -> u64 {
    if card_staging() { 16 << 20 } else { ARENA_PIECE_MOST }
}
const IDLE_MS: u64 = 5_000;

/// Upload memory cut for one upload: the CPU writes the piece, and the
/// copy of the submission that takes it reads it.
pub(crate) struct Piece {
    pub(crate) buffer: ID3D12Resource,
    /// Where the piece begins in `buffer`.
    pub(crate) offset: u64,
    /// Where the CPU writes it (`buffer`'s mapping at `offset`).
    pub(crate) data: *mut u8,
    /// The arena it was cut from; none for a buffer of its own.
    pub(crate) arena: Option<usize>,
}

/// One arena of upload memory.
struct Arena {
    buffer: ID3D12Resource,
    data: *mut u8,
    /// Bytes cut since it was last (re)started.
    used: u64,
    usage: Usage,
}

#[derive(Default)]
struct Usage {
    /// Pieces cut and not yet taken by a submission.
    waiting: u32,
    /// The highest submission that took a piece of it: it is used again
    /// once that one has finished and nothing waits in it.
    sent_in: u64,
    idle_since: Option<u64>,
}

impl Usage {
    fn idle(&self, finished: u64) -> bool {
        self.waiting == 0 && self.sent_in <= finished
    }

    fn may_retire(&mut self, finished: u64, now: Option<u64>) -> bool {
        self.idle(finished)
            && now.is_none_or(|now| now.saturating_sub(*self.idle_since.get_or_insert(now)) >= IDLE_MS)
    }
}

/// A user's arenas.
pub(crate) struct Staging {
    // Keep slot numbers stable while copies still reference them.
    arenas: Vec<Option<Arena>>,
    /// The arena pieces are cut from now.
    current: Option<usize>,
    /// The name its arenas are given on the host.
    name: &'static str,
    /// Told of every upload buffer made: whether an arena, and its bytes.
    made: fn(bool, u64),
}

// SAFETY: the arenas' mappings are written only by the holder of the
// `Staging` (each user keeps it behind its own lock); D3D12 objects are
// free-threaded.
unsafe impl Send for Staging {}

impl Staging {
    /// No arenas yet. `name`: what its arenas are called on the host;
    /// `made`: told of each upload buffer made (whether an arena, bytes).
    pub(crate) const fn new(name: &'static str, made: fn(bool, u64)) -> Staging {
        Staging { arenas: Vec::new(), current: None, name, made }
    }

    /// Upload memory for `len` bytes: from an arena, or a buffer of its own
    /// over [`ARENA_PIECE_MOST`]. Makes nothing: where that takes upload
    /// memory not yet made, what is wanted, which the caller makes with its
    /// lock let go and cuts from with [`Staging::cut_with`].
    pub(crate) fn cut(&mut self, len: u64) -> Result<Piece, Want> {
        let (name, made) = (self.name, self.made);
        let want = |own| Want { len, own, name, made };
        if len > piece_most() {
            return Err(want(true));
        }
        let piece = len.max(1).next_multiple_of(16);
        if !self.current_fits(piece) {
            let finished = crate::host::finished();
            let free = self
                .arenas
                .iter()
                .position(|slot| slot.as_ref().is_some_and(|a| a.usage.idle(finished)));
            let Some(i) = free else {
                return Err(want(false));
            };
            self.arenas[i].as_mut().expect("an idle arena was found").used = 0;
            self.current = Some(i);
        }
        Ok(self.cut_current(piece))
    }

    /// Upload memory for `len` bytes from `made` (a [`Want`]'s, made with
    /// no lock held): a buffer of its own is the piece; an arena is added
    /// to the arenas, becomes the current one if that has no room for the
    /// piece, and the piece is cut from the current one. `Err(made)`, with
    /// nothing changed, where `made` cannot hold the piece (an arena for a
    /// piece over [`ARENA_PIECE_MOST`], a buffer of its own shorter than
    /// `len`): never for the `len` of the [`Want`] it was made for. The
    /// caller drops it with its lock let go.
    pub(crate) fn cut_with(&mut self, len: u64, made: Made) -> Result<Piece, Made> {
        if made.own {
            if made.len < len {
                return Err(made);
            }
            return Ok(Piece { buffer: made.buffer, offset: 0, data: made.data, arena: None });
        }
        if len > piece_most() {
            return Err(made);
        }
        let arena = Some(Arena { buffer: made.buffer, data: made.data, used: 0, usage: Usage::default() });
        let slot = if let Some(index) = self.arenas.iter().position(Option::is_none) {
            self.arenas[index] = arena;
            index
        } else {
            self.arenas.push(arena);
            self.arenas.len() - 1
        };
        let piece = len.max(1).next_multiple_of(16);
        if !self.current_fits(piece) {
            self.current = Some(slot);
        }
        Ok(self.cut_current(piece))
    }

    /// [`Staging::cut_with`] of `made` where there is some and it holds the
    /// piece, else [`Staging::cut`]. What of `made` is not used stays in it,
    /// for the caller to drop with its lock let go.
    pub(crate) fn cut_from(&mut self, len: u64, made: &mut Option<Made>) -> Result<Piece, Want> {
        match made.take().map(|m| self.cut_with(len, m)) {
            Some(Ok(piece)) => Ok(piece),
            Some(Err(m)) => {
                *made = Some(m);
                self.cut(len)
            }
            None => self.cut(len),
        }
    }

    fn current_fits(&self, piece: u64) -> bool {
        self.current
            .and_then(|i| self.arenas[i].as_ref())
            .is_some_and(|a| a.used + piece <= arena_bytes())
    }

    /// A piece of `piece` bytes (on 16) from the current arena, which has
    /// room for it.
    fn cut_current(&mut self, piece: u64) -> Piece {
        let i = self.current.expect("an arena with room is current");
        let a = self.arenas[i].as_mut().expect("the current arena is allocated");
        let at = a.used;
        a.used += piece;
        a.usage.waiting += 1;
        a.usage.idle_since = None;
        // SAFETY: inside the arena's mapping (`arena_bytes` of it).
        Piece { buffer: a.buffer.clone(), offset: at, data: unsafe { a.data.add(at as usize) }, arena: Some(i) }
    }

    /// A piece cut from arena `arena` (a [`Piece`]'s) is taken by
    /// submission `number`: the arena is used again once that one has
    /// finished. Nothing for a buffer of its own.
    pub(crate) fn taken(&mut self, arena: Option<usize>, number: u64) {
        if let Some(i) = arena {
            let usage = &mut self.arenas[i].as_mut().expect("a waiting copy holds its arena").usage;
            usage.waiting = usage.waiting.saturating_sub(1);
            usage.sent_in = usage.sent_in.max(number);
        }
    }

    /// Return idle spares for release outside the caller's lock.
    /// A maintenance sweep supplies its timestamp. Memory pressure may
    /// retire a fenced spare immediately by passing `None`.
    pub(crate) fn retire_idle(&mut self, finished: u64, now: Option<u64>) -> Vec<ID3D12Resource> {
        let mut retired = Vec::new();
        for (index, slot) in self.arenas.iter_mut().enumerate() {
            if self.current != Some(index)
                && slot.as_mut().is_some_and(|a| a.usage.may_retire(finished, now))
                && let Some(arena) = slot.take()
            {
                retired.push(arena.buffer);
            }
        }
        retired
    }
}

/// `LARP_UPLOAD_RECYCLE=1` (off by default): the upload arenas of
/// `crate::pieces` and `crate::texevents` are cut from again ([`Spares`])
/// instead of made anew each time one fills.
pub(crate) fn upload_recycle() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_UPLOAD_RECYCLE").is_ok_and(|v| v.trim() == "1"))
}

/// The most replaced arenas a user parks; past it the oldest is let go.
const MOST_SPARES: usize = 4;

/// Arenas a user replaced, parked to be cut from again.
///
/// Every piece is handed out with a reference of its own to its arena's
/// resource, and whoever may still write it, read it or have the card read it
/// keeps that reference: queued copies and uploads until their submission
/// takes them, then `crate::host`'s retirement until that submission has
/// finished (its queue waits for the copy queue's copies first). That is what
/// already lets a replaced arena be destroyed. So an arena is cut from again
/// only when:
///
/// 1. the parked reference is the only one left (`unheld`): no piece of it
///    waits, in a cut list or anywhere else, and every retirement of one has
///    come due. A piece never submitted holds its arena for as long as it is
///    kept, and no submission reads it once it is dropped;
/// 2. and every submission started by the time that was first seen
///    (`started`) has finished (`finished`): a second guard, for a holder
///    that would let go of its reference with its list already on a queue.
///
/// Nothing else can take a reference to a parked arena, so the first stays
/// true. A removed device ends the run (`crate::host`); a removed device's
/// card reads nothing.
pub(crate) struct Spares<A> {
    /// Oldest first; each with its [`Usage`] once it was seen unheld.
    parked: Vec<(A, Option<Usage>)>,
}

impl<A> Default for Spares<A> {
    fn default() -> Self {
        Spares { parked: Vec::new() }
    }
}

impl<A> Spares<A> {
    /// Parks `arena`, which pieces may still be held of. What is past
    /// [`MOST_SPARES`] comes back, to be let go of outside the caller's lock
    /// (letting go of it is safe whatever still holds it: it is destroyed
    /// with its last reference).
    pub(crate) fn put(&mut self, arena: A) -> Option<A> {
        let oldest = (self.parked.len() >= MOST_SPARES).then(|| self.parked.remove(0).0);
        self.parked.push((arena, None));
        oldest
    }

    /// Stamps the arenas now seen unheld. `started` is asked after `unheld`,
    /// so that it counts every submission that had a piece.
    fn settle(&mut self, unheld: impl Fn(&A) -> bool, started: impl Fn() -> u64) {
        for (arena, free) in &mut self.parked {
            if free.is_none() && unheld(arena) {
                *free = Some(Usage { waiting: 0, sent_in: started(), idle_since: None });
            }
        }
    }

    /// The oldest arena that may be written again, from its start.
    pub(crate) fn take(
        &mut self,
        finished: u64,
        unheld: impl Fn(&A) -> bool,
        started: impl Fn() -> u64,
    ) -> Option<A> {
        self.settle(unheld, started);
        let at = self.parked.iter().position(|(_, free)| free.as_ref().is_some_and(|u| u.idle(finished)))?;
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::info!("upload arenas are recycled (LARP_UPLOAD_RECYCLE; said once)"));
        Some(self.parked.remove(at).0)
    }

    /// The free arenas to let go of, outside the caller's lock: those free
    /// for the idle time at `now`, or with no `now` every free one.
    pub(crate) fn trim(
        &mut self,
        finished: u64,
        now: Option<u64>,
        unheld: impl Fn(&A) -> bool,
        started: impl Fn() -> u64,
    ) -> Vec<A> {
        self.settle(unheld, started);
        let mut gone = Vec::new();
        let mut at = 0;
        while at < self.parked.len() {
            if self.parked[at].1.as_mut().is_some_and(|u| u.may_retire(finished, now)) {
                gone.push(self.parked.remove(at).0);
            } else {
                at += 1;
            }
        }
        gone
    }
}

/// Upload memory a [`Staging::cut`] wants made: an arena, or a buffer of
/// its own of `len` bytes.
pub(crate) struct Want {
    len: u64,
    own: bool,
    name: &'static str,
    made: fn(bool, u64),
}

/// Allocates CPU-written, GPU-read staging memory.
///
/// Under Wine/Proton (`on_wine == true`) while local card memory stays within
/// the placeable budget (`cardmem::may_place`,
/// `<= 80%` of the active local VRAM budget), prefers a card-mapped buffer
/// (`D3D12_HEAP_TYPE_GPU_UPLOAD` / ReBAR, matching `host::scratch_buffer` and
/// `descriptor::host`) and falls back to a standard `UPLOAD` buffer when
/// unavailable or out of VRAM. In vkd3d-proton (`libs/vkd3d/memory.c`), once
/// any buffer is allocated on `GPU_UPLOAD_HEAP`, automatic `UPLOAD -> ReBAR`
/// promotion is disabled (`has_used_gpu_upload_heap = 1`) and subsequent
/// `UPLOAD` allocations lose `VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT`; requesting
/// mapped card buffers directly keeps write-only staging arenas in ReBAR VRAM
/// instead of stranding upload reads across PCIe, while the `cardmem::may_place`
/// guard keeps VRAM-constrained (e.g. 8 GiB) adapters on host `UPLOAD` memory
/// once local usage nears budget.
///
/// On native Windows (`on_wine == false`), keeps the existing `UPLOAD` path
/// unchanged until native Windows ReBAR / 8 GiB VRAM behavior is separately
/// verified.
fn allocate_staging<T>(
    on_wine: bool,
    try_card: impl FnOnce() -> Option<T>,
    try_upload: impl FnOnce() -> Option<T>,
) -> Option<T> {
    if on_wine {
        try_card().or_else(try_upload)
    } else {
        try_upload()
    }
}

impl Want {
    /// Makes it on the host, with no lock of the user's held (the host's
    /// call may wait). `None` if the host made no upload buffer.
    pub(crate) fn make(self) -> Option<Made> {
        let host = host()?;
        let bytes = if self.own { self.len } else { arena_bytes() };
        let (buffer, data) = allocate_staging(
            crate::host::on_wine() || card_staging(),
            || {
                host.card_mapped_buffer_as(crate::hostmem::Pool::Upload, bytes, false, || {
                    crate::cardmem::may_place(bytes)
                })
            },
            || host.upload_buffer(crate::hostmem::Pool::Upload, bytes),
        )?;
        if !self.own {
            let name = self.name;
            crate::host::name(&buffer, || name.into());
        }
        (self.made)(!self.own, bytes);
        Some(Made { buffer, data, own: self.own, len: bytes })
    }
}

/// Upload memory made for a [`Want`], for [`Staging::cut_with`].
pub(crate) struct Made {
    buffer: ID3D12Resource,
    data: *mut u8,
    own: bool,
    len: u64,
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::{IDLE_MS, MOST_SPARES, Spares, Usage, allocate_staging};

    /// An arena stands as an `Rc`: a piece holds a clone, as it holds a
    /// reference to the arena's resource.
    fn unheld(arena: &Rc<u32>) -> bool {
        Rc::strong_count(arena) == 1
    }

    #[test]
    fn a_held_arena_is_never_cut_from_again() {
        // Cut and waiting, in a list cut off from its submission, or never
        // submitted: held, whatever has finished.
        let mut spares = Spares::default();
        let arena = Rc::new(1);
        let piece = arena.clone();
        assert!(spares.put(arena).is_none());
        assert!(spares.take(u64::MAX, unheld, || 0).is_none());
        assert!(spares.trim(u64::MAX, None, unheld, || 0).is_empty());
        // The second of two pieces holds it too.
        let other = piece.clone();
        drop(piece);
        assert!(spares.take(u64::MAX, unheld, || 0).is_none());
        drop(other);
        assert_eq!(spares.take(u64::MAX, unheld, || 0).as_deref(), Some(&1));
        assert!(spares.take(u64::MAX, unheld, || 0).is_none());
    }

    #[test]
    fn a_let_go_arena_waits_for_the_submissions_started_by_then() {
        let mut spares = Spares::default();
        spares.put(Rc::new(1));
        // Seen unheld with submission 7 started and 5 finished.
        assert!(spares.take(5, unheld, || 7).is_none());
        // Later submissions do not move its mark.
        assert!(spares.take(6, unheld, || 9).is_none());
        assert_eq!(spares.take(7, unheld, || 12).as_deref(), Some(&1));
        // Never submitted, nothing running: at once.
        spares.put(Rc::new(2));
        assert_eq!(spares.take(7, unheld, || 7).as_deref(), Some(&2));
    }

    #[test]
    fn a_busy_arena_does_not_hide_a_free_one() {
        let mut spares = Spares::default();
        let busy = Rc::new(1);
        let _piece = busy.clone();
        spares.put(busy);
        spares.put(Rc::new(2));
        assert_eq!(spares.take(3, unheld, || 3).as_deref(), Some(&2));
    }

    #[test]
    fn parked_arenas_are_bounded_and_the_oldest_goes() {
        let mut spares = Spares::default();
        for i in 0..MOST_SPARES as u32 {
            assert!(spares.put(Rc::new(i)).is_none());
        }
        assert_eq!(spares.put(Rc::new(99)).as_deref(), Some(&0));
        assert_eq!(spares.parked.len(), MOST_SPARES);
    }

    #[test]
    fn the_sweep_lets_go_of_spares_free_for_the_idle_time() {
        let mut spares = Spares::default();
        spares.put(Rc::new(1));
        assert!(spares.trim(4, Some(0), unheld, || 5).is_empty());
        assert!(spares.trim(4, Some(IDLE_MS), unheld, || 5).is_empty());
        assert!(spares.trim(5, Some(IDLE_MS), unheld, || 5).is_empty());
        assert!(spares.trim(5, Some(2 * IDLE_MS - 1), unheld, || 5).is_empty());
        assert_eq!(spares.trim(5, Some(2 * IDLE_MS), unheld, || 5).len(), 1);
        // Under memory pressure, at once, once finished.
        spares.put(Rc::new(2));
        assert!(spares.trim(5, None, unheld, || 6).is_empty());
        assert_eq!(spares.trim(6, None, unheld, || 6).len(), 1);
    }

    #[test]
    fn p79_wine_staging_prefers_mapped_memory_and_keeps_upload_fallback() {
        assert_eq!(allocate_staging(true, || Some("mapped"), || panic!("unexpected fallback")), Some("mapped"));
        assert_eq!(allocate_staging(true, || None, || Some("upload")), Some("upload"));
        assert_eq!(allocate_staging(false, || panic!("unexpected card attempt"), || Some("upload")), Some("upload"));
    }

    #[test]
    fn cannot_retire_uploads_still_queued_or_used_by_the_gpu() {
        let mut with_waiting_pieces = Usage { waiting: 1, sent_in: 10, idle_since: None };
        let mut in_flight = Usage { waiting: 0, sent_in: 13, idle_since: None };
        assert!(!with_waiting_pieces.may_retire(12, None));
        assert!(!in_flight.may_retire(12, None));
        assert!(in_flight.may_retire(13, None));
        assert!(Usage::default().may_retire(0, None));
    }

    #[test]
    fn the_sweep_ages_a_spare_only_after_its_fence_completes() {
        let mut usage = Usage { sent_in: 5, ..Usage::default() };
        assert!(!usage.may_retire(4, Some(0)));
        assert!(!usage.may_retire(4, Some(IDLE_MS)));
        assert!(!usage.may_retire(5, Some(IDLE_MS)));
        assert!(!usage.may_retire(5, Some(2 * IDLE_MS - 1)));
        assert!(usage.may_retire(5, Some(2 * IDLE_MS)));
    }
}
