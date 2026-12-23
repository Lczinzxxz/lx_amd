//! The layer's allocator of streamed memory, in place of the title's pager.
//!
//! **What it replaces.** The title's pager hands streamed resources
//! address ranges in two windows (A for the CPU, B for the GPU) and
//! maps pool pages under them with page-mapping calls on its own copy
//! queue. Here the windows are one
//! arena of ordinary title memory, write-watched like any plain reservation
//! (`crate::watch`), and nothing is mapped or unmapped in it: the
//! front end replaces the pager's entry points whole (`apps/larp`
//! `hooks::stream_pager`) and they call this module. `xmem_pager_init`
//! publishes the arena as both windows, so every address the title derives
//! from them (window B to A and back) is the arena address itself; the
//! title's own windows stay reserved and idle.
//!
//! **The arena.** A reservation of the window's size in the title's own
//! window's address range, made by the runtime as the title's plain
//! reservations are (`larp_hle` xmem `XMemVirtualAlloc`, registered in
//! `crate::regions`). Its pages are committed where the title's pager
//! mapped pool pages and decommitted where it unmapped them: a block's
//! first pages, as many as its chunk's size rounded to 64 KiB (the title
//! maps no more of a block), and a small page, at the hand-out; all of them
//! when the block or the emptied small page goes back to the free ones
//! (one a storage read still writes: when it leaves its rest). So what the
//! process has committed of the arena is what is handed out, and a title
//! or layer access to memory given back faults as it would on the console
//! once the unmap ran, where it read whatever the next owner wrote. The
//! layer's own reads of title memory at an address it holds from before a
//! release go through the kernel and fail there (`crate::safecopy`). Two
//! of its accesses come after the recording. The rectangle expansion
//! (`crate::draw`) reads its vertices at the submission: a streamed
//! buffer's only where a pipeline got no rectangle stage and its vertex
//! buffer is a piece (the pieces' line counts those reads). A deferred
//! read holds the pieces lock from checking the recorded identity through
//! copying the vertices. A released or reissued piece leaves the rectangles
//! zeroed and counted, even if its old system copy is still readable.
//! This deliberately suppresses stale geometry where the console could
//! read the next owner's bytes after reuse.
//! A read-back's rows (`crate::host` `read_backs`) are written to the
//! address of the title's buffer object, which for a streamed buffer is
//! its piece's and no memory at all (`crate::pieces`).
//!
//! **The shapes.** As the title's pager hands them out:
//! - A chunk of over 61441 bytes gets a block of its own: 64 KiB pages, a
//!   power of two of them, aligned to the block's size, from a buddy
//!   allocator over the arena's pages ([`Buddy`]); the lowest free address
//!   that fits is taken.
//! - A smaller chunk gets 4 KiB slots in a small page (one 64 KiB page of 16
//!   slots); a chunk of the CPU (a resource map's virtual chunk) and one of
//!   the GPU (a physical chunk) never share a page. The first run of free
//!   slots that fits is taken, in the lowest page that has one.
//! - A map with a page count (`small_pages`, the trim of its last virtual
//!   chunk) gives back all of that chunk but its first slots: its page
//!   becomes a small page whose first `small_pages` slots stay handed out.
//!
//! **The budget.** The title's counter `g_mem_stream_pool_used` is kept as
//! the title's pager keeps it, under the title's own lock
//! (`g_xmem_pager_lock`, through the title's lock functions): a block adds
//! its chunk's size rounded to 64 KiB at the map's success, a new small
//! page adds 64 KiB, a small page emptied takes it back. A map whose
//! estimate does not fit under `g_mem_stream_pool_budget` is refused and
//! sets `g_mem_stream_starved`; a new small page is refused when the
//! counter stands at the budget. The peak is kept. This module keeps its
//! own count from what it holds, for the frame line beside the title's.
//!
//! **The GPU side.** Nothing of the arena is on the card: a buffer whose
//! memory lies in it has a piece of the layer's buffers (`crate::pieces`),
//! made from its bytes there and released when the memory comes back here
//! (a block, a small page's slots), and the ray-tracing structures named
//! in that memory end with it (`crate::rt::released`). Mip levels hold no
//! range of the arena: they are held under handles (`crate::mips`). A
//! loaded texture's bytes come with its chunk and go to the card under a
//! handle at the place; the pages that hold nothing else stay handed out
//! and committed, their content given up (`crate::streamed::placed`). Where
//! the title's pager would have unmapped pages of window B, the texture
//! events hear it (`crate::texevents::unmapped`).
//!
//! **Reads in flight.** The title's pager counts a block's users: a storage
//! read into a block holds it from its enqueue to its batch's poll, so a
//! block released meanwhile is not handed out again until the read is done.
//! Here a block or an emptied small page that a read the layer serves still
//! writes ([`install`]'s question, answered by the storage queue) rests
//! until it does not, and is looked at again before the next block is taken.
//! The title's count leaves at the release, as the title's does.
//!
//! **Checks.** A wrong hand-out corrupts memory silently. Every hand-out is
//! taken from free space only, so two live ones cannot overlap; every
//! release is checked against what is live there (a block of that shape, or
//! slots all handed out), and one that does not match is refused and said
//! loudly ([`breach`]).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::{self, Relaxed}};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

/// The pager's page and a small page's slot.
pub const PAGE: usize = 64 << 10;
const SLOT: usize = 4 << 10;
/// The smallest chunk that gets a block of its own (the title's
/// `xmem_pager_alloc_resource_map`: a chunk of 0 to 61441 bytes gets slots).
const BIG: u64 = 61442;
/// Orders of the buddy allocator: blocks of 1 to 2^MAX_ORDER pages.
const MAX_ORDER: usize = 20;

/// Where the title keeps what the allocator works with: offsets resolved to
/// addresses in its image.
#[derive(Clone, Copy, Debug)]
pub struct Title {
    /// `g_xmem_pager_lock` and the title's functions that take and give
    /// it (`fn(&lock)`).
    pub lock: usize,
    pub lock_fn: usize,
    pub unlock_fn: usize,
    /// `g_mem_stream_pool_used`, `g_mem_stream_pool_budget` (eight bytes
    /// each), `g_mem_stream_starved` (a byte) and the peak of the used
    /// count (eight bytes).
    pub used: usize,
    pub budget: usize,
    pub starved: usize,
    pub peak: usize,
    /// `g_mem_stream_category_budgets`: [`CATEGORIES`] budgets of eight
    /// bytes each.
    pub categories: usize,
    /// `g_sys_pause_q`, the title's pause reasons (a byte), of which
    /// [`STREAMING_PAUSE`] is the one the loan goes by; 0: none known (no
    /// loan).
    pub pause: usize,
}

/// The bit of `g_sys_pause_q` held while the title holds the game until
/// the streaming around a point is in (a load, a save, a cut): the only
/// pause request of kind 2 the title makes.
pub const STREAMING_PAUSE: u8 = 1 << 1;

/// The least a loan raises the budget by past what its hand-out needs: room
/// for the next hand-outs of the same wait without a loan each.
const LOAN_STEP: u64 = 64 << 20;

/// The title's own pool budget and the lowered one ([`lower_budget`]); 0:
/// none lowered (no loan).
static OWN: AtomicU64 = AtomicU64::new(0);
static LOWERED: AtomicU64 = AtomicU64::new(0);
/// The ceiling of the streaming pause in progress, 0 outside one.
static CEILING: AtomicU64 = AtomicU64::new(0);
/// Hand-outs lent since the start.
static LOANS: AtomicU64 = AtomicU64::new(0);

/// The title's streaming categories, each with a budget of its own.
const CATEGORIES: usize = 10;

/// Where the title keeps the allocator's lock and counters ([`install`]).
static TITLE: OnceLock<Title> = OnceLock::new();
/// The pool budget the launch asked for, in bytes; 0 for the title's own
/// ([`install`], [`lower_budget`]).
static ASKED: AtomicU64 = AtomicU64::new(0);
/// An explicit launch budget that was actually applied, in bytes.
static FORCED: AtomicU64 = AtomicU64::new(0);
/// Whether a storage read the layer serves, not finished, writes `[at, at +
/// len)` (`larp_hle` dstorage `destination_in_flight`).
static IN_FLIGHT: OnceLock<fn(usize, usize) -> bool> = OnceLock::new();
/// The arena's start and length, from [`open`].
static ARENA: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
/// The length of the reservation [`open`] was given, which the title is told as its windows'
/// size (the arena is its whole 64 KiB pages).
static RESERVED: AtomicUsize = AtomicUsize::new(0);

/// Whether any of `[at, at + len)` lies in the address range of streamed memory: the
/// reservation published as the pager's windows, `[base, base + its size)` as the title tests
/// an address against them (false before [`open`]). No buffer of `crate::rt` that holds
/// ray-tracing structures has a card range that meets it, so a structure's card address is
/// never a prebuilt structure's title address, nor an address the title would rebase as one
/// of its windows'.
pub(crate) fn meets_window(at: u64, len: u64) -> bool {
    let (base, size) = (ARENA[0].load(Relaxed) as u64, RESERVED.load(Relaxed) as u64);
    size != 0 && at < base + size && base < at.saturating_add(len.max(1))
}

/// Whether `[at, at + len)` lies in the arena (none before [`open`]).
pub(crate) fn in_arena(at: usize, len: usize) -> bool {
    let (base, size) = (ARENA[0].load(Relaxed), ARENA[1].load(Relaxed));
    size != 0 && at >= base && at.checked_add(len).is_some_and(|end| end <= base + size)
}

/// The front end replaced the pager's entry points; `title` is where the
/// title keeps its lock and counters, `in_flight` whether a storage read
/// still writes a range, `budget` the pool budget the launch asked for in
/// place of the title's ([`lower_budget`]). Call before the title runs.
pub fn install(title: Title, in_flight: fn(usize, usize) -> bool, budget: Option<u64>) {
    let _ = TITLE.set(title);
    let _ = IN_FLIGHT.set(in_flight);
    ASKED.store(budget.unwrap_or(0), Relaxed);
}

/// The automatic pool budget below 7 GiB of dedicated VRAM, in MiB.
const AUTO_SMALL_MIB: u64 = 2300;
/// The automatic pool budget from 7 GiB up to 10 GiB of dedicated VRAM, in MiB.
const AUTO_MEDIUM_MIB: u64 = 2400;
/// The same range with `LARP_STREAM_AUTO=3000`, in MiB.
const AUTO_MEDIUM_HIGH_MIB: u64 = 3000;
/// With `LARP_STREAM_8GB_KEEP_POOL=1` (darner aaafc1f4): what is taken off an 8 GB card's memory
/// for everything but streaming.
const KEEP_POOL_RESERVE: u64 = 2560 << 20;
/// The least that automatic budget is.
const KEEP_POOL_FLOOR: u64 = 2500 << 20;
/// The largest physical memory taken as a 6 GB card (6.5 GiB, as `shadow::card_most_for`).
const SIX_GB_CLASS: u64 = 6656 << 20;

/// `LARP_STREAM_8GB_KEEP_POOL=1`: an 8 GB card (over 6.5 GiB, under 10 GiB) keeps the title's own
/// streaming pool: the automatic budget is the smaller of its memory and the process budget, less
/// 2.5 GiB, at least 2500 MB, which lands above the title's pool (about 3977 MB). Off by default
/// in LX (the sized budgets of 2300 and 2400 MiB); to test A/B.
fn keep_8gb_pool() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_STREAM_8GB_KEEP_POOL").is_ok_and(|v| v.trim() == "1"))
}

/// The launch's explicit stream budget wins. Otherwise, the dedicated VRAM
/// determines eligibility and the default size class. The process budget
/// can vary with other processes or a launch cap. Only the optional half
/// mode uses it, taking half of the smaller budget, rounded down to 64 KiB.
fn auto_stream_budget(asked: u64, process_budget: u64, physical: u64, sized: bool) -> u64 {
    if asked != 0 {
        return asked;
    }
    if physical == 0 || physical >= (10 << 30) {
        return 0;
    }
    if sized {
        if physical > SIX_GB_CLASS && keep_8gb_pool() {
            // With no process budget given (the recommendation's request) the card's memory stands for it.
            let budget = if process_budget == 0 { physical } else { process_budget.min(physical) };
            return budget.saturating_sub(KEEP_POOL_RESERVE).max(KEEP_POOL_FLOOR) & !0xFFFF;
        }
        let medium = if std::env::var("LARP_STREAM_AUTO").is_ok_and(|v| v.trim() == "3000") {
            AUTO_MEDIUM_HIGH_MIB
        } else {
            AUTO_MEDIUM_MIB
        };
        let mib = if physical < (7 << 30) { AUTO_SMALL_MIB } else { medium };
        return mib << 20;
    }
    (process_budget.min(physical) / 2) & !0xFFFF
}

/// The automatic pool budget for the host adapter. A card is sized by its dedicated memory
/// ([`auto_stream_budget`]). An integrated GPU's dedicated memory is only the part of the PC's
/// memory set aside for it (128 MB to a few GB), which says nothing of what it can hold (by it
/// every integrated GPU was lowered as a 6 GB card); it is sized instead by the system's budget
/// of the GPU's memory for this process (`Figures::system`). Where an integrated GPU has no
/// figures, the title's budget stands; one with no memory left, or whose half rounds to zero,
/// gets the least automatic budget instead of keeping the title's whole pool. Where the driver
/// does not say which the adapter is, it is sized as a card.
fn auto_stream_budget_for_adapter(
    figures: Option<crate::cardmem::Figures>,
    dedicated: u64,
    uma: Option<bool>,
    sized: bool,
) -> u64 {
    let process = figures.map_or(0, |f| f.budget);
    if uma != Some(true) {
        return auto_stream_budget(0, process, dedicated, sized);
    }
    let Some(figures) = figures else {
        return 0;
    };
    if figures.budget == 0 {
        return AUTO_SMALL_MIB << 20;
    }
    let budget = auto_stream_budget(0, process, figures.system, sized);
    if budget == 0 && figures.system != 0 && figures.system < (10 << 30) {
        return AUTO_SMALL_MIB << 20;
    }
    budget
}

/// The default sized pool request, before the title's own budget is considered.
/// `None` means the sized policy makes no request. Uses only the supplied dedicated VRAM.
pub fn default_sized_stream_request_mib(dedicated_bytes: u64) -> Option<u64> {
    let mib = auto_stream_budget(0, 0, dedicated_bytes, true) >> 20;
    (mib != 0).then_some(mib)
}

/// Whether the automatic budget is sized by the card: on unless `LARP_STREAM_AUTO=half`
/// (the earlier half of the card's memory).
fn auto_sized() -> bool {
    !std::env::var("LARP_STREAM_AUTO").is_ok_and(|v| v.trim().eq_ignore_ascii_case("half"))
}

fn auto_stream_budget_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        !std::env::var("LARP_AUTO_STREAM_BUDGET")
            .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false"))
    })
}

fn stream_category_budget(category: u64, own_pool: u64, requested_pool: u64) -> u64 {
    // The small categories serve resources such as the pause menu and map.
    // Their original quotas still count against the same global pool.
    if category <= 32 << 20 {
        return category.min(requested_pool);
    }
    ((u128::from(category) * u128::from(requested_pool) / u128::from(own_pool)) as u64) & !0xFFFF
}

/// Apply the explicit `--stream-budget` or the automatic budget for this
/// adapter ([`auto_stream_budget`]). Scale the larger category budgets
/// by its ratio to the title's pool budget. [`keep_pool`] controls whether
/// the pool budget is also lowered.
///
/// The title's budgets are constants its graphics init sets by the console
/// it sees (`xmem_set_stream_budgets`: the pool's and one for each
/// category), sized for a console's memory; it asks the system nothing.
/// The card's memory the layer takes for streamed textures and buffers
/// follows what the title streams, so a card with less memory than the
/// console needs the title to stream less, and the budgets are the title's
/// own means for that: its fit lowers the level caps of the lowest
/// priority owners of a category that is over its budget, and a hand-out
/// past the pool's is refused. Lowering the pool's alone would refuse
/// loads without telling the fit what to thin, hence the categories.
///
/// Called from [`open`]: the title's init calls the pager's init right
/// after it has set the budgets and has read the pool's for nothing but
/// that call's arguments, and no hand-out comes before it. A budget is a
/// multiple of 64 KiB, as the title counts its use (a small page is
/// refused where the use equals the budget). Only lower: one at or above
/// the title's leaves the title's.
fn lower_budget() {
    let requested = ASKED.load(Relaxed) & !0xFFFF;
    if requested == 0 && !auto_stream_budget_on() {
        return;
    }
    let host = crate::host::host();
    let uma = host.and_then(crate::host::Host::uma);
    let source = if requested != 0 {
        "--stream-budget"
    } else if uma == Some(true) {
        "auto for this integrated GPU's memory budget"
    } else {
        "auto for this card's memory"
    };
    let asked = if requested != 0 {
        requested
    } else {
        let dedicated = host.map_or(0, crate::host::Host::adapter_memory);
        auto_stream_budget_for_adapter(crate::cardmem::figures(), dedicated, uma, auto_sized())
    };
    if asked == 0 {
        return;
    }
    let t = title();
    // SAFETY: the title's pool budget, eight bytes in its mapped image.
    let own = unsafe { (t.budget as *const u64).read_volatile() };
    if own == 0 || asked >= own {
        if requested == 0 && own != 0 {
            tracing::info!(
                auto_mib = asked >> 20,
                title_mib = own >> 20,
                "streamed memory: the title's budget governs (automatic limit at or above it)"
            );
        } else {
            tracing::warn!(
                asked_mb = asked >> 20,
                title_mb = own >> 20,
                "streamed memory: the budget asked for ({}) is not below the title's, which stays",
                source
            );
        }
        return;
    }
    let mut categories = [[0u64; 2]; CATEGORIES];
    for (i, c) in categories.iter_mut().enumerate() {
        let at = (t.categories + i * 8) as *mut u64;
        // SAFETY: the title's ten budgets, eight bytes each, in its mapped
        // image; its init thread is in the pager's init and nothing reads
        // them before a hand-out.
        unsafe {
            c[0] = at.read_volatile();
            c[1] = stream_category_budget(c[0], own, asked);
            at.write_volatile(c[1]);
        }
    }
    let mb = |i: usize| categories.iter().map(|c| format!("{:.1}", c[i] as f64 / 1048576.0)).collect::<Vec<_>>().join(", ");
    if keep_pool() {
        // The pool's own budget also admits the loads the categories' fit cannot give up: what
        // finishes a save, the map, the phone, a cut. Lowered, those are refused for as long as
        // the pool holds what it may not give back, and the title waits on them without end (a
        // dark screen with the sound going on) or ends the game (its deadlock check). The pool
        // is the title's count of streamed memory, not the card's: what goes to the card keeps
        // the card-memory budget, and the categories lowered above still thin what streams.
        tracing::info!(
            "streamed memory: the title's pool stays at its own {} MB (LARP_STREAM_KEEP_POOL); its category \
             budgets lowered for {} MB ({}), from {} MB to {} MB",
            own >> 20,
            asked >> 20,
            source,
            mb(0),
            mb(1)
        );
        return;
    }
    // SAFETY: the title's pool budget, as above.
    unsafe { (t.budget as *mut u64).write_volatile(asked) };
    if requested != 0 {
        FORCED.store(asked, Relaxed);
    } else {
        BUDGET_AUTOMATIC.store(true, Relaxed);
    }
    if stream_loan_on() {
        OWN.store(own & !0xFFFF, Relaxed);
        LOWERED.store(asked, Relaxed);
    }
    // The elastic budget (`LARP_ELASTIC_BUDGET=1`, off by default in LX): for the budget set for this card
    // and, as in Clancy 1.9.2, for one asked for at launch (its start and least, not a cap).
    if elastic_on() {
        let arena = (ARENA[1].load(Relaxed) as u64) & !0xFFFF;
        ELASTIC_MOST.store(own.min(arena).max(asked), Relaxed);
        ELASTIC_BASE.store(asked, Relaxed);
    }
    tracing::info!(
        "streamed memory: the title's pool budget lowered from {} MB to {} MB ({}), its category budgets from {} MB to {} MB",
        own >> 20,
        asked >> 20,
        source,
        mb(0),
        mb(1)
    );
}

/// The arena `[base, base + len)` was reserved (in place of
/// `xmem_pager_init`): hand-outs come from it from now on.
pub fn open(base: usize, len: usize) {
    let pages = (len / PAGE) as u32;
    RESERVED.store(len, Relaxed);
    ARENA[0].store(base, Relaxed);
    ARENA[1].store(pages as usize * PAGE, Relaxed);
    *state() = Some(State::new(base, pages));
    lower_budget();
    tracing::debug!(
        base = format_args!("{base:#x}"),
        len = format_args!("{:#x}", pages as usize * PAGE),
        "streamed memory: the layer's allocator serves the pager's hand-outs from this arena (both of the pager's \
         windows)"
    );
    // A structure buffer made before the range was known may meet it (counted).
    crate::rt::window_opened(base as u64, len as u64);
}

/// The arena of `len` bytes could not be reserved: the pager's windows
/// stay unset (said).
pub fn not_reserved(len: usize) {
    tracing::error!(
        len = format_args!("{len:#x}"),
        "streamed memory: the arena could not be reserved; the pager's windows stay unset"
    );
}

fn title() -> &'static Title {
    TITLE.get().expect("the allocator is installed before the title runs")
}

/// The title's lock, held while this lives.
struct Locked(&'static Title);

impl Locked {
    fn take() -> Locked {
        let t = title();
        // SAFETY: the title's lock function on its lock, as its pager calls it.
        let lock: extern "system" fn(usize) = unsafe { std::mem::transmute(t.lock_fn) };
        lock(t.lock);
        Locked(t)
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        // SAFETY: as above.
        let unlock: extern "system" fn(usize) = unsafe { std::mem::transmute(self.0.unlock_fn) };
        unlock(self.0.lock);
    }
}

impl Locked {
    fn used(&self) -> u64 {
        // SAFETY: the title's counter, eight bytes in its image; written
        // under the lock this holds.
        unsafe { (self.0.used as *const u64).read_volatile() }
    }
    fn set_used(&self, v: u64) {
        // SAFETY: as above.
        unsafe { (self.0.used as *mut u64).write_volatile(v) }
    }
    /// Takes `bytes` given back from the title's count, which never wraps
    /// below nothing (said if it would have).
    fn release_used(&self, bytes: u64) {
        let used = self.used();
        if bytes > used {
            breach(format_args!("a release of {bytes:#x} bytes with {used:#x} counted"));
        }
        self.set_used(used.saturating_sub(bytes));
    }
    fn budget(&self) -> u64 {
        // SAFETY: as above.
        unsafe { (self.0.budget as *const u64).read_volatile() }
    }
    fn set_budget(&self, v: u64) {
        // SAFETY: the title's pool budget, eight bytes in its image; the
        // title reads it under the lock this holds.
        unsafe { (self.0.budget as *mut u64).write_volatile(v) }
    }
    /// Whether the title holds its streaming pause ([`STREAMING_PAUSE`]).
    fn streaming_pause(&self) -> bool {
        // SAFETY: the title's pause reasons, a byte in its image; a read
        // without its lock sees the byte before or after a change.
        self.0.pause != 0 && unsafe { (self.0.pause as *const u8).read_volatile() } & STREAMING_PAUSE != 0
    }
    /// A hand-out of `asked` bytes does not fit under the lowered budget:
    /// in the title's streaming pause the budget is raised to fit it, up
    /// to the title's own ([`loan`]), true. Refused there, the title takes
    /// its pool for deadlocked and ends the game (`int3`, exception
    /// 0x80000003 at title+0x2279daa, with `al` = 2, the pause byte).
    /// False outside the pause or where no budget was lowered.
    fn lend(&self, asked: u64) -> bool {
        let lowered = LOWERED.load(Relaxed);
        if lowered == 0 || !self.streaming_pause() {
            return false;
        }
        let budget = self.budget();
        let own = OWN.load(Relaxed);
        if CEILING.swap(own, Relaxed) == 0 {
            tracing::info!(
                "streamed memory: the title holds the game for streaming with its pool full at {} MB: hand-outs \
                 past the budget are lent in this pause, up to the title's own {} MB (LARP_STREAM_LOAN)",
                budget >> 20,
                own >> 20
            );
        }
        let Some(to) = loan(self.used(), asked, budget, own) else {
            return false;
        };
        self.set_budget(to);
        LOANS.fetch_add(1, Relaxed);
        true
    }
    /// Outside the streaming pause, a budget raised in one steps back down
    /// with the use ([`repaid`]) to the lowered one.
    fn repay(&self) {
        let lowered = LOWERED.load(Relaxed);
        if lowered == 0 || (CEILING.load(Relaxed) == 0 && self.budget() <= lowered) || self.streaming_pause() {
            return;
        }
        let budget = self.budget();
        if CEILING.swap(0, Relaxed) != 0 {
            tracing::info!(
                loans = LOANS.load(Relaxed),
                "streamed memory: the streaming pause is over with the budget at {} MB (in use {} MB); it steps \
                 back to {} MB as the use falls",
                budget >> 20,
                self.used() >> 20,
                lowered >> 20
            );
        }
        let to = repaid(budget, lowered, self.used());
        if to != budget {
            self.set_budget(to);
        }
    }
    fn starve(&self) {
        // SAFETY: the title's flag, a byte in its image.
        unsafe { (self.0.starved as *mut u8).write_volatile(1) }
    }
    fn peak(&self) {
        let used = self.used();
        // SAFETY: the title's peak, eight bytes in its image.
        unsafe {
            let peak = self.0.peak as *mut u64;
            if peak.read_volatile() < used {
                peak.write_volatile(used);
            }
        }
    }
}

/// The budget a hand-out of `asked` bytes raises the pool's to in the
/// streaming pause, with `used` in use: enough for it and [`LOAN_STEP`]
/// more, at most `ceiling`, never under `budget`; `None` where it would not
/// fit under `ceiling`. Multiples of 64 KiB, as the title counts its use.
fn loan(used: u64, asked: u64, budget: u64, ceiling: u64) -> Option<u64> {
    let need = used.checked_add(asked)?;
    (need <= ceiling).then(|| (need.saturating_add(LOAN_STEP).min(ceiling).max(budget)) & !0xFFFF)
}

/// The budget once the streaming pause is over, with `used` in use: down
/// to the use (in 64 KiB) or to the `lowered` one, whichever is more, and
/// never up.
fn repaid(budget: u64, lowered: u64, used: u64) -> u64 {
    budget.min(lowered.max(used.saturating_add(0xFFFF) & !0xFFFF))
}

/// Whether the title's pool keeps its own budget, only its categories lowered for the budget
/// the launch asks for (`LARP_STREAM_KEEP_POOL`, on unless `0` or `off`; off lowers the pool
/// too, with the loan in the streaming pause).
fn keep_pool() -> bool {
    !std::env::var("LARP_STREAM_KEEP_POOL").is_ok_and(|v| {
        let v = v.trim();
        v == "0" || v.eq_ignore_ascii_case("off")
    })
}

/// Whether the budget is lent in the title's streaming pause
/// (`LARP_STREAM_LOAN`, on unless `0` or `off`).
fn stream_loan_on() -> bool {
    !std::env::var("LARP_STREAM_LOAN").is_ok_and(|v| {
        let v = v.trim();
        v == "0" || v.eq_ignore_ascii_case("off")
    })
}

/// What a block was handed out for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// A resource map's virtual chunk: the CPU's.
    Cpu,
    /// A physical chunk: the GPU's.
    Gpu,
}

#[derive(Clone, Copy, Debug)]
struct Block {
    order: u8,
    kind: Kind,
    /// Its first pages that are committed: its chunk's.
    committed: u32,
}

/// A small page: whether it holds GPU chunks, and which of its 16 slots are
/// handed out.
#[derive(Clone, Copy, Debug)]
struct Small {
    gpu: bool,
    used: u16,
}

/// The longest run of free slots in a small page's bitmap: its start and
/// length.
fn longest_free(used: u16) -> (u32, u32) {
    let (mut best, mut at, mut run) = ((0, 0), 0, 0);
    for slot in 0..16 {
        if used >> slot & 1 == 0 {
            if run == 0 {
                at = slot;
            }
            run += 1;
            if run > best.1 {
                best = (at, run);
            }
        } else {
            run = 0;
        }
    }
    best
}

/// The first run of `n` free slots in a small page's bitmap.
fn first_fit(used: u16, n: u32) -> Option<u32> {
    let mask = ((1u32 << n) - 1) as u16;
    (0..=16 - n).find(|&slot| used & (mask << slot) == 0)
}

/// The buddy allocator over the arena's pages: free blocks by order, each
/// at a page aligned to its size.
struct Buddy {
    free: Vec<BTreeSet<u32>>,
}

impl Buddy {
    fn new(pages: u32) -> Buddy {
        let mut free = vec![BTreeSet::new(); MAX_ORDER + 1];
        let mut at = 0u32;
        while at < pages {
            let order = (0..=MAX_ORDER as u32)
                .rev()
                .find(|&k| at % (1 << k) == 0 && at as u64 + (1u64 << k) <= pages as u64)
                .unwrap_or(0);
            free[order as usize].insert(at);
            at += 1 << order;
        }
        Buddy { free }
    }

    /// A block of 2^`order` pages: the lowest free one that fits.
    fn take(&mut self, order: usize) -> Option<u32> {
        let (mut k, at) =
            (order..=MAX_ORDER).filter_map(|k| Some((k, *self.free[k].first()?))).min_by_key(|&(_, at)| at)?;
        self.free[k].remove(&at);
        while k > order {
            k -= 1;
            self.free[k].insert(at + (1 << k));
        }
        Some(at)
    }

    fn give(&mut self, mut at: u32, mut order: usize) {
        while order < MAX_ORDER {
            let buddy = at ^ (1 << order);
            if !self.free[order].remove(&buddy) {
                break;
            }
            at = at.min(buddy);
            order += 1;
        }
        self.free[order].insert(at);
    }
}

/// The order of the block for `bytes`: the power of two of pages that holds
/// them.
fn order_for(bytes: u64) -> usize {
    let pages = bytes.div_ceil(PAGE as u64).max(1);
    pages.next_power_of_two().trailing_zeros() as usize
}

fn round64k(bytes: u64) -> u64 {
    bytes.wrapping_add(0xFFFF) & !0xFFFF
}

/// [`round64k`] where the rounding does not wrap.
fn round64k_checked(bytes: u64) -> Option<u64> {
    bytes.checked_add(0xFFFF).map(|b| b & !0xFFFF)
}

/// Whether a release of `bytes` can name a block of 2^`order` pages: not
/// none, and no more than it holds.
fn block_holds(order: u8, bytes: u64) -> bool {
    round64k_checked(bytes).is_some_and(|rounded| rounded != 0 && rounded <= (PAGE as u64) << order)
}

/// Whether `charge` more bytes keep a count of `used` within `budget`.
fn fits_budget(used: u64, charge: u64, budget: u64) -> bool {
    used.checked_add(charge).is_some_and(|next| next <= budget)
}

/// Most blocks the warm pool holds, whatever their bytes.
const WARM_MOST: usize = 1024;

/// The most committed bytes the warm pool holds at this commit headroom.
fn warm_cap_for(headroom: Option<u64>) -> u64 {
    match headroom {
        Some(h) if h < 3 << 30 => 0,
        Some(h) if h < 6 << 30 => 128 << 20,
        _ => 512 << 20,
    }
}

/// With `LARP_PAGER_WARM=1` (off by default) blocks given back stay
/// committed for a while, so that a hand-out of the same size asks the
/// system for nothing: their bytes are not zeroed again. 0 with it off.
/// The headroom is read at most every 250 ms.
fn warm_cap() -> u64 {
    static ON: OnceLock<bool> = OnceLock::new();
    if !*ON.get_or_init(|| larp_core::switch::exact_on("LARP_PAGER_WARM", "1")) {
        return 0;
    }
    static AT: AtomicU64 = AtomicU64::new(0);
    static CAP: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms().max(1);
    let at = AT.load(Relaxed);
    if at == 0 || now.saturating_sub(at) >= 250 {
        CAP.store(warm_cap_for(crate::host::available_commit_headroom()), Relaxed);
        AT.store(now, Relaxed);
    }
    CAP.load(Relaxed)
}

#[test]
fn the_warm_pool_shrinks_with_the_commit_headroom() {
    assert_eq!(warm_cap_for(None), 512 << 20);
    assert_eq!(warm_cap_for(Some(2 << 30)), 0);
    assert_eq!(warm_cap_for(Some(4 << 30)), 128 << 20);
    assert_eq!(warm_cap_for(Some(8 << 30)), 512 << 20);
}

struct State {
    base: usize,
    pages: u32,
    buddy: Buddy,
    /// Live blocks by first page.
    blocks: BTreeMap<u32, Block>,
    /// Small pages by page, and per class (CPU 0, GPU 1) and longest free
    /// run (1 to 16) the pages that have it.
    small: BTreeMap<u32, Small>,
    runs: [[BTreeSet<u32>; 17]; 2],
    /// Blocks given back while a storage read still wrote them (first
    /// page, order and committed pages): free again once it does not
    /// ([`State::settle`]).
    resting: Vec<(u32, usize, u32)>,
    /// Blocks given back that stay committed ([`warm_cap`]), oldest first
    /// (first page, order and committed pages), and their committed bytes.
    /// They are not among the buddy's free ones.
    warm: VecDeque<(u32, usize, u32)>,
    warm_bytes: u64,
    /// What is handed out, by the allocator's own count: blocks of chunks
    /// (their chunks' bytes rounded to 64 KiB), small pages (64 KiB each).
    counted: u64,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

impl State {
    fn new(base: usize, pages: u32) -> State {
        State {
            base,
            pages,
            buddy: Buddy::new(pages),
            blocks: BTreeMap::new(),
            small: BTreeMap::new(),
            runs: std::array::from_fn(|_| std::array::from_fn(|_| BTreeSet::new())),
            resting: Vec::new(),
            warm: VecDeque::new(),
            warm_bytes: 0,
            counted: 0,
        }
    }

    fn address(&self, page: u32) -> usize {
        self.base + page as usize * PAGE
    }

    /// The arena page of `address`, if it lies in the arena.
    fn page_of(&self, address: usize) -> Option<u32> {
        let off = address.checked_sub(self.base)?;
        let page = (off / PAGE) as u32;
        (page < self.pages).then_some(page)
    }

    /// Whether a storage read still writes the block of 2^`order` pages at
    /// `page`. Asks the scheduler's destination index with the allocator's
    /// lock held: counted, with its time.
    fn written(&self, page: u32, order: usize) -> bool {
        let Some(f) = IN_FLIGHT.get() else { return false };
        let started = std::time::Instant::now();
        let written = f(self.address(page), PAGE << order);
        add(IN_FLIGHT_ASKS, 1);
        add(IN_FLIGHT_NS, started.elapsed().as_nanos() as u64);
        written
    }

    /// A block nothing holds any more, its first `committed` pages
    /// committed, goes back to the free ones and its pages to the system,
    /// unless a storage read still writes it: then it rests as it is.
    fn give(&mut self, page: u32, order: usize, committed: u32) {
        if self.written(page, order) {
            self.resting.push((page, order, committed));
            add(RESTED, 1);
        } else {
            self.retire_block(page, order, committed);
        }
    }

    /// A block no storage read writes any more: into the warm pool, or back
    /// to the free ones and its pages to the system.
    fn retire_block(&mut self, page: u32, order: usize, committed: u32) {
        let cap = warm_cap();
        let bytes = u64::from(committed) * PAGE as u64;
        if cap == 0 || bytes > cap {
            self.decommit(page, committed);
            self.buddy.give(page, order);
        } else {
            self.warm.push_back((page, order, committed));
            self.warm_bytes += bytes;
        }
        self.warm_trim(cap);
    }

    /// The oldest warm blocks go back until the pool is within `cap` bytes.
    fn warm_trim(&mut self, cap: u64) {
        while self.warm_bytes > cap || self.warm.len() > WARM_MOST {
            let Some((page, order, committed)) = self.warm.pop_front() else { break };
            self.warm_bytes -= u64::from(committed) * PAGE as u64;
            self.decommit(page, committed);
            self.buddy.give(page, order);
        }
    }

    /// The newest warm block of 2^`order` pages with exactly `committed`
    /// pages committed.
    fn warm_take(&mut self, order: usize, committed: u32) -> Option<u32> {
        let i = self.warm.iter().rposition(|&(_, o, c)| o == order && c == committed)?;
        let (page, ..) = self.warm.remove(i)?;
        self.warm_bytes -= u64::from(committed) * PAGE as u64;
        Some(page)
    }

    /// Everything warm goes back, for a hand-out that found no room or was
    /// refused a commit. False if there was nothing.
    fn warm_flush(&mut self) -> bool {
        let had = !self.warm.is_empty();
        self.warm_trim(0);
        had
    }

    /// A block of 2^`order` pages with its first `committed` pages
    /// committed: a warm one, or a free one committed now.
    fn take_committed(&mut self, order: usize, committed: u32) -> Option<u32> {
        if let Some(page) = self.warm_take(order, committed) {
            return Some(page);
        }
        let mut page = self.buddy.take(order);
        if page.is_none() && self.warm_flush() {
            page = self.buddy.take(order);
        }
        let page = page?;
        if !self.commit(page, committed) && !(self.warm_flush() && self.commit(page, committed)) {
            self.buddy.give(page, order);
            return None;
        }
        Some(page)
    }

    /// The resting blocks whose reads are done go back to the free ones.
    fn settle(&mut self) {
        if self.resting.is_empty() {
            return;
        }
        let resting = std::mem::take(&mut self.resting);
        for (page, order, committed) in resting {
            if self.written(page, order) {
                self.resting.push((page, order, committed));
            } else {
                self.retire_block(page, order, committed);
            }
        }
    }

    /// Commits `pages` pages from `page`, which a hand-out takes from the
    /// free ones (none of them committed); false if the host refused.
    fn commit(&self, page: u32, pages: u32) -> bool {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, PAGE_READWRITE, VirtualAlloc};
        let _zone = larp_tracy::zone_fine!("streamed: arena pages committed");
        let started = std::time::Instant::now();
        let (at, len) = (self.address(page), pages as usize * PAGE);
        // SAFETY: inside the arena's reservation, which is ours.
        let done = unsafe { VirtualAlloc(at as *const _, len, MEM_COMMIT, PAGE_READWRITE) };
        add(SYSTEM_NS, started.elapsed().as_nanos() as u64);
        if done.is_null() {
            tracing::error!(
                at = format_args!("{at:#x}"),
                len = format_args!("{len:#x}"),
                error = std::io::Error::last_os_error().to_string(),
                "streamed memory: the host refused to commit pages of the arena; the hand-out is refused"
            );
            return false;
        }
        add(COMMITS, 1);
        COMMITTED.fetch_add(len as u64, Relaxed);
        true
    }

    /// The `pages` committed pages from `page`, of a block that goes back
    /// to the free ones, go back to the system. Refused (said): they stay
    /// committed and counted, a later hand-out's commit finds them so, and
    /// the count of committed bytes runs high by them from then on.
    fn decommit(&self, page: u32, pages: u32) {
        use windows_sys::Win32::System::Memory::{MEM_DECOMMIT, VirtualFree};
        let _zone = larp_tracy::zone_fine!("streamed: arena pages decommitted");
        let started = std::time::Instant::now();
        let (at, len) = (self.address(page), pages as usize * PAGE);
        // SAFETY: pages of the arena's reservation that nothing is handed
        // out in and no storage read writes (`give`, `settle`).
        let done = unsafe { VirtualFree(at as *mut _, len, MEM_DECOMMIT) } != 0;
        add(SYSTEM_NS, started.elapsed().as_nanos() as u64);
        if !done {
            tracing::error!(
                at = format_args!("{at:#x}"),
                len = format_args!("{len:#x}"),
                error = std::io::Error::last_os_error().to_string(),
                "streamed memory: the host refused to decommit pages of the arena; they stay committed"
            );
            return;
        }
        add(DECOMMITS, 1);
        COMMITTED.fetch_sub(len as u64, Relaxed);
    }

    /// A block that holds `bytes`, handed out as `kind`: it counts `bytes`
    /// (a multiple of 64 KiB).
    fn block(&mut self, bytes: u64, kind: Kind) -> Option<usize> {
        let order = order_for(bytes);
        self.settle();
        let committed = (round64k(bytes) / PAGE as u64) as u32;
        let Some(page) = self.take_committed(order, committed) else {
            add(REFUSED_ROOM, 1);
            return None;
        };
        self.blocks.insert(page, Block { order: order as u8, kind, committed });
        self.counted += round64k(bytes);
        Some(self.address(page))
    }

    /// Gives back the block at `address` that was handed out as `kind` for
    /// `bytes`: its bytes counted, or None (said) if no such block is live.
    fn unblock(&mut self, address: usize, bytes: u64, kind: Kind, what: &str) -> Option<Block> {
        let page = self.page_of(address).filter(|&p| self.address(p) == address);
        let Some((page, b)) = page.and_then(|p| Some((p, *self.blocks.get(&p)?))) else {
            breach(format_args!("{what}: {address:#x}+{bytes:#x} is no block handed out; nothing is given back"));
            return None;
        };
        if b.kind != kind || !block_holds(b.order, bytes) {
            breach(format_args!(
                "{what}: {address:#x}+{bytes:#x} does not match the block handed out there ({:?}, {:#x} bytes); \
                 nothing is given back",
                b.kind,
                PAGE << b.order
            ));
            return None;
        }
        // What was charged for the block is what goes back, whatever size the
        // release names.
        let charged = u64::from(b.committed) * PAGE as u64;
        if round64k_checked(bytes) != Some(charged) {
            breach(format_args!(
                "{what}: {address:#x}+{bytes:#x} names another size than the {charged:#x} bytes charged there; the \
                 block goes back whole"
            ));
        }
        // Lock order: pager then pieces. Finish any deferred vertex copy
        // and invalidate its identity before decommitting or reusing the block.
        crate::pieces::released(address, PAGE << b.order);
        self.blocks.remove(&page);
        self.give(page, b.order as usize, b.committed);
        self.counted = self.counted.saturating_sub(charged);
        crate::rt::released(address, PAGE << b.order);
        Some(b)
    }

    fn index(&mut self, page: u32, s: Small, on: bool) {
        let run = if s.used == u16::MAX { 0 } else { longest_free(s.used).1 } as usize;
        if run == 0 {
            return;
        }
        let set = &mut self.runs[usize::from(s.gpu)][run];
        if on {
            set.insert(page);
        } else {
            set.remove(&page);
        }
    }

    fn set_small(&mut self, page: u32, s: Small) {
        if let Some(old) = self.small.insert(page, s) {
            self.index(page, old, false);
        }
        self.index(page, s, true);
    }

    /// `n` slots (1 to 16) in a small page of the class, from an existing
    /// page if one has them; a new page adds 64 KiB to the title's count,
    /// leaving room under the budget for `blocks`, the bytes of the map's
    /// blocks, which are counted once the whole map is handed out.
    fn slots(&mut self, t: &Locked, n: u32, gpu: bool, blocks: u64) -> Option<usize> {
        if n <= 15 {
            let found = (n as usize..=16)
                .filter_map(|run| self.runs[usize::from(gpu)][run].first().copied())
                .min();
            if let Some(page) = found {
                let mut s = self.small[&page];
                let slot = first_fit(s.used, n).expect("a page indexed by its longest free run has it");
                s.used |= (((1u32 << n) - 1) as u16) << slot;
                self.set_small(page, s);
                return Some(self.address(page) + slot as usize * SLOT);
            }
        }
        // The map's estimate puts CPU and GPU slots on one page; they take
        // two, and the second must not come out of what the blocks take.
        let charge = blocks.saturating_add(PAGE as u64);
        if !fits_budget(t.used(), charge, t.budget()) && !t.lend(charge) {
            add(REFUSED_BUDGET, 1);
            return None;
        }
        self.settle();
        let Some(page) = self.take_committed(0, 1) else {
            add(REFUSED_ROOM, 1);
            return None;
        };
        t.set_used(t.used() + PAGE as u64);
        self.counted += PAGE as u64;
        self.set_small(page, Small { gpu, used: ((1u32 << n) - 1) as u16 });
        add(SMALL_PAGES, 1);
        Some(self.address(page))
    }

    /// Gives back `n` slots from `address` (the title's
    /// `xmem_pager_free_small`): a page handed out as a one-page block
    /// becomes a small page first, all of its slots handed out; a small page
    /// emptied goes back, and takes 64 KiB from the title's count.
    fn unslot(&mut self, t: &Locked, address: usize, n: u32, what: &str) -> FreedSlots {
        let Some(page) = self.page_of(address) else {
            breach(format_args!("{what}: {address:#x} is outside the arena; nothing is given back"));
            return FreedSlots::default();
        };
        let slot = ((address - self.address(page)) / SLOT) as u32;
        if n == 0 || slot + n > 16 || address % SLOT != 0 {
            breach(format_args!(
                "{what}: {n} slots from {address:#x} do not lie in one small page; nothing is given back"
            ));
            return FreedSlots::default();
        }
        if !self.small.contains_key(&page) {
            match self.blocks.get(&page) {
                Some(b) if b.order == 0 => {
                    let gpu = b.kind == Kind::Gpu;
                    self.blocks.remove(&page);
                    // Its 64 KiB stay counted, as the small page's.
                    self.set_small(page, Small { gpu, used: u16::MAX });
                    add(MADE_SMALL, 1);
                }
                _ => {
                    breach(format_args!(
                        "{what}: {n} slots from {address:#x}, a page that is no small page; nothing is given back"
                    ));
                    return FreedSlots::default();
                }
            }
        }
        let mut s = self.small[&page];
        let mask = (((1u32 << n) - 1) as u16) << slot;
        if s.used & mask != mask {
            breach(format_args!(
                "{what}: {n} slots from {address:#x}, of which some were not handed out (page {:#06x}); nothing is \
                 given back",
                s.used
            ));
            return FreedSlots::default();
        }
        // As in unblock, wait for the copy before publishing free slots.
        // A page with live siblings is immediately reusable via set_small.
        crate::pieces::released(address, n as usize * SLOT);
        crate::rt::released(address, n as usize * SLOT);
        s.used &= !mask;
        if s.used != 0 {
            self.set_small(page, s);
            return FreedSlots::single(s.gpu, longest_free(s.used).1);
        }
        self.index(page, self.small[&page], false);
        self.small.remove(&page);
        self.give(page, 0, 1);
        t.release_used(PAGE as u64);
        self.counted = self.counted.saturating_sub(PAGE as u64);
        add(SMALL_EMPTIED, 1);
        // The title's pager unmaps it for both processors.
        let at = self.address(page);
        crate::texevents::unmapped(at, PAGE);
        FreedSlots::single(s.gpu, MAX_REUSABLE_SLOTS as u32)
    }
}

/// A chunk of a resource map, 24 bytes from +16: `{source, destination,
/// size}`; the virtual chunks first.
///
/// # Safety
/// `map` is a live resource map with at least `i + 1` chunks.
unsafe fn chunk(map: *mut u8, i: usize) -> *mut u64 {
    // SAFETY: by the contract.
    unsafe { map.add(16 + 24 * i).cast::<u64>() }
}

/// In place of `xmem_pager_alloc_resource_map(cmds, map)`: every chunk of
/// the map gets its memory (the destination of each written in the map,
/// the map's base the first chunk's), or none does. True if they did.
///
/// # Safety
/// `map` is the title's resource map (`virtual_count` at +0,
/// `physical_count` at +1, the base at +8, the chunks from +16), alive and
/// the caller's for the call.
/// Maximum contiguous slot run that can fit inside an already-charged small page (#3746).
const MAX_REUSABLE_SLOTS: usize = 15;
const REFUSAL_KINDS: usize = 1 + 2 * MAX_REUSABLE_SLOTS;

#[derive(Clone, Copy, Default)]
struct FreedSlots {
    cpu_run: u32,
    gpu_run: u32,
}

impl FreedSlots {
    fn single(gpu: bool, run: u32) -> Self {
        if gpu {
            Self { cpu_run: 0, gpu_run: run }
        } else {
            Self { cpu_run: run, gpu_run: 0 }
        }
    }

    fn merge(&mut self, other: Self) {
        self.cpu_run = self.cpu_run.max(other.cpu_run);
        self.gpu_run = self.gpu_run.max(other.gpu_run);
    }
}

struct FreeSignal<const N: usize> {
    generations: [AtomicU64; N],
    waiters: [AtomicUsize; N],
    wait: (Mutex<u64>, Condvar),
}

impl<const N: usize> FreeSignal<N> {
    const fn new() -> Self {
        Self {
            generations: [const { AtomicU64::new(0) }; N],
            waiters: [const { AtomicUsize::new(0) }; N],
            wait: (Mutex::new(0), Condvar::new()),
        }
    }

    fn epoch(&self, idx: usize) -> u64 {
        self.generations[idx].load(Ordering::Acquire)
    }

    fn notify_up_to(&self, count: usize) {
        let limit = count.min(N);
        if limit == 0 {
            return;
        }
        let mut last = 0u64;
        for g in &self.generations[..limit] {
            last = g.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
        }
        if self.waiters[..limit].iter().any(|w| w.load(Ordering::SeqCst) != 0) {
            let mut guard = self.wait.0.lock().unwrap_or_else(|e| e.into_inner());
            *guard = last;
            self.wait.1.notify_all();
        }
    }

    fn wait_timeout(&self, idx: usize, epoch: u64, backoff: Duration) {
        let guard = self.wait.0.lock().unwrap_or_else(|e| e.into_inner());
        let waiter = WaiterGuard::enter(&self.waiters[idx]);
        if self.generations[idx].load(Ordering::SeqCst) == epoch {
            let (guard, _) = self
                .wait
                .1
                .wait_timeout_while(guard, backoff, |_| self.generations[idx].load(Ordering::Acquire) == epoch)
                .unwrap_or_else(|e| e.into_inner());
            drop(waiter);
            drop(guard);
        } else {
            drop(waiter);
            drop(guard);
        }
    }
}

static BUDGET_FREE: FreeSignal<1> = FreeSignal::new();
static CPU_SLOT_FREE: FreeSignal<MAX_REUSABLE_SLOTS> = FreeSignal::new();
static GPU_SLOT_FREE: FreeSignal<MAX_REUSABLE_SLOTS> = FreeSignal::new();

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RefusalKind {
    Budget,
    CpuSlots(u32),
    GpuSlots(u32),
}

impl RefusalKind {
    fn for_failed_chunk(size: u64, gpu: bool) -> Self {
        if size >= BIG {
            return Self::Budget;
        }
        let slots = slots_for(size);
        if slots > MAX_REUSABLE_SLOTS as u32 {
            return Self::Budget;
        }
        if gpu { Self::GpuSlots(slots) } else { Self::CpuSlots(slots) }
    }

    fn slot_index(n: u32) -> usize {
        (n as usize).saturating_sub(1).min(MAX_REUSABLE_SLOTS - 1)
    }

    fn spin_index(self) -> usize {
        match self {
            Self::Budget => 0,
            Self::CpuSlots(n) => 1 + Self::slot_index(n),
            Self::GpuSlots(n) => 1 + MAX_REUSABLE_SLOTS + Self::slot_index(n),
        }
    }

    fn epoch(self) -> u64 {
        match self {
            Self::Budget => BUDGET_FREE.epoch(0),
            Self::CpuSlots(n) => CPU_SLOT_FREE.epoch(Self::slot_index(n)),
            Self::GpuSlots(n) => GPU_SLOT_FREE.epoch(Self::slot_index(n)),
        }
    }

    fn wait_timeout(self, epoch: u64, backoff: Duration) {
        match self {
            Self::Budget => BUDGET_FREE.wait_timeout(0, epoch, backoff),
            Self::CpuSlots(n) => CPU_SLOT_FREE.wait_timeout(Self::slot_index(n), epoch, backoff),
            Self::GpuSlots(n) => GPU_SLOT_FREE.wait_timeout(Self::slot_index(n), epoch, backoff),
        }
    }
}

const REFUSAL_SPIN_THRESHOLD: u32 = 16;
const REFUSAL_BACKOFF: Duration = Duration::from_millis(1);

fn notify_freed(freed_budget: bool, freed_slots: FreedSlots) {
    if freed_budget {
        BUDGET_FREE.notify_up_to(1);
        CPU_SLOT_FREE.notify_up_to(MAX_REUSABLE_SLOTS);
        GPU_SLOT_FREE.notify_up_to(MAX_REUSABLE_SLOTS);
    } else {
        CPU_SLOT_FREE.notify_up_to(freed_slots.cpu_run as usize);
        GPU_SLOT_FREE.notify_up_to(freed_slots.gpu_run as usize);
    }
}

#[derive(Clone, Copy, Default)]
struct RefusalSpin {
    epoch: u64,
    streak: u32,
}

thread_local! {
    static REFUSAL_SPIN: std::cell::RefCell<[RefusalSpin; REFUSAL_KINDS]> = const {
        std::cell::RefCell::new([RefusalSpin { epoch: 0, streak: 0 }; REFUSAL_KINDS])
    };
    static REFUSAL_SPIN_ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn reset_refusal_spin() {
    if REFUSAL_SPIN_ACTIVE.replace(false) {
        REFUSAL_SPIN.with(|cell| {
            for spin in cell.borrow_mut().iter_mut() {
                spin.streak = 0;
            }
        });
    }
}

struct WaiterGuard<'a>(&'a AtomicUsize);

impl<'a> WaiterGuard<'a> {
    fn enter(waiters: &'a AtomicUsize) -> Self {
        waiters.fetch_add(1, Ordering::SeqCst);
        Self(waiters)
    }
}

impl Drop for WaiterGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

/// Throttles tight title streaming spin-loops that hammer [`alloc_map`] after
/// the pool budget or arena room is exhausted (#3746). Called after dropping locks.
fn backoff_refusal(kind: RefusalKind) {
    let epoch = kind.epoch();
    let idx = kind.spin_index();
    let should_wait = REFUSAL_SPIN.with(|cell| {
        let mut spins = cell.borrow_mut();
        let spin = &mut spins[idx];
        if spin.streak == 0 || spin.epoch != epoch {
            spin.epoch = epoch;
            spin.streak = 1;
            false
        } else {
            spin.streak = spin.streak.saturating_add(1);
            spin.streak > REFUSAL_SPIN_THRESHOLD
        }
    });
    REFUSAL_SPIN_ACTIVE.set(true);
    if !should_wait {
        return;
    }
    static PARK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let park = *PARK.get_or_init(|| {
        std::env::var("LARP_REFUSAL_PARK").is_ok_and(|value| {
            matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes")
        })
    });
    if park {
        kind.wait_timeout(epoch, REFUSAL_BACKOFF);
    } else {
        // The title may call this for every refused texture, on its frame
        // thread. A 1 ms timed park can block for a full Windows timer tick.
        std::thread::yield_now();
    }
}

pub unsafe fn alloc_map(map: *mut u8) -> bool {
    let t = Locked::take();
    // SAFETY: the map's header and chunks, by the contract.
    let (virtuals, physicals) = unsafe { (usize::from(map.read()), usize::from(map.add(1).read())) };
    let count = virtuals + physicals;
    // SAFETY: as above.
    let size = |i: usize| unsafe { chunk(map, i).add(2).read_unaligned() };
    let (mut slots, mut blocks) = (0u32, 0u64);
    for i in 0..count {
        let s = size(i);
        if s.wrapping_add(4095) < 0x10000 {
            slots = slots.wrapping_add((s.wrapping_add(4095) & 0xF000) as u32);
        } else {
            let Some(next) = round64k_checked(s).and_then(|rounded| blocks.checked_add(rounded)) else {
                breach(format_args!("a resource map's chunk of {s:#x} bytes overflows the estimate; it is refused"));
                return false;
            };
            blocks = next;
        }
    }
    let total = blocks.saturating_add(u64::from(slots.wrapping_add(0xFFFF) & 0xFFFF_0000));
    t.repay();
    if !fits_budget(t.used(), total, t.budget()) && !t.lend(total) {
        t.starve();
        add(REFUSED_BUDGET, 1);
        drop(t);
        backoff_refusal(RefusalKind::Budget);
        return false;
    }
    let mut g = state();
    let Some(st) = g.as_mut() else {
        breach(format_args!("a resource map's hand-out before the arena was opened; it is refused"));
        return false;
    };
    let mut done = 0;
    for i in 0..count {
        let s = size(i);
        let gpu = i >= virtuals;
        let at = if s < BIG {
            st.slots(&t, slots_for(s), gpu, blocks)
        } else {
            st.block(round64k(s), if gpu { Kind::Gpu } else { Kind::Cpu })
        };
        let Some(at) = at else { break };
        // SAFETY: as above.
        unsafe { chunk(map, i).add(1).write_unaligned(at as u64) };
        done += 1;
    }
    if done < count {
        let refusal_kind = RefusalKind::for_failed_chunk(size(done), done >= virtuals);
        for i in (0..done).rev() {
            let s = size(i);
            // SAFETY: as above.
            let at = unsafe { chunk(map, i).add(1).read_unaligned() } as usize;
            if s < BIG {
                let _ = st.unslot(&t, at, slots_for(s), "a refused map's hand-out back");
            } else {
                let kind = if i >= virtuals { Kind::Gpu } else { Kind::Cpu };
                let _ = st.unblock(at, round64k(s), kind, "a refused map's hand-out back");
            }
        }
        add(REFUSED_MAPS, 1);
        drop(g);
        drop(t);
        backoff_refusal(refusal_kind);
        return false;
    }
    for i in 0..count {
        let s = size(i);
        let gpu = i >= virtuals;
        if s >= BIG {
            t.set_used(t.used().wrapping_add(round64k(s)));
            add(if gpu { BLOCKS_GPU } else { BLOCKS_CPU }, 1);
        } else {
            add(if gpu { SLOTS_GPU } else { SLOTS_CPU }, 1);
        }
    }
    t.peak();
    // SAFETY: as above; the title's map takes its first chunk's address as
    // its base (whatever +24 holds when the map is empty).
    unsafe { map.add(8).cast::<u64>().write_unaligned(map.add(24).cast::<u64>().read_unaligned()) };
    drop(g);
    drop(t);
    reset_refusal_spin();
    true
}

/// The slots of a small chunk of `size` bytes; a chunk of no bytes takes
/// one, so that its address is its own.
fn slots_for(size: u64) -> u32 {
    (size.wrapping_add(4095) >> 12).clamp(1, 16) as u32
}

/// In place of `xmem_pager_free_resource_map(cmds, map)`: the map's chunks
/// go back, but with a page count at +2 (`small_pages`) the last virtual
/// chunk keeps its first `small_pages` slots (as a small page), and the
/// title's loop then walks one chunk fewer from the first.
///
/// # Safety
/// As [`alloc_map`].
pub unsafe fn free_map(map: *mut u8) {
    let t = Locked::take();
    // SAFETY: the map's header, by the contract.
    let (mut virtuals, physicals, kept) =
        unsafe { (usize::from(map.read()), usize::from(map.add(1).read()), map.add(2).cast::<u16>().read_unaligned()) };
    // SAFETY: the map's chunks.
    let field = |i: usize, f: usize| unsafe { chunk(map, i).add(f).read_unaligned() };
    let mut g = state();
    let Some(st) = g.as_mut() else {
        breach(format_args!("a resource map's release before the arena was opened; nothing is given back"));
        return;
    };
    let used_before = t.used();
    let mut freed_slots = FreedSlots::default();
    // The first physical chunk, as the header says.
    let first_physical = virtuals;
    if kept != 0 && virtuals != 0 {
        let i = virtuals - 1;
        let (at, size) = (field(i, 1) as usize, field(i, 2));
        freed_slots.merge(trim(st, &t, at, size, kept));
        virtuals -= 1;
    } else if kept != 0 {
        breach(format_args!("a map with a page count and no virtual chunk; the count is not read"));
    }
    if kept != 0 && physicals != 0 {
        breach(format_args!(
            "a map with a page count and {physicals} physical chunks: the title's release walks its chunks from the \
             first to one before the last, as here"
        ));
    }
    for i in 0..virtuals + physicals {
        let (at, size) = (field(i, 1) as usize, field(i, 2));
        let gpu = i >= first_physical;
        if size < BIG {
            freed_slots.merge(st.unslot(&t, at, slots_for(size), "a map's small chunk"));
            add(if gpu { FREED_SLOTS_GPU } else { FREED_SLOTS_CPU }, 1);
            continue;
        }
        let Some(block) = st.unblock(at, size, if gpu { Kind::Gpu } else { Kind::Cpu }, "a map's chunk") else {
            continue;
        };
        let bytes = u64::from(block.committed) * PAGE as u64;
        t.release_used(bytes);
        add(if gpu { FREED_GPU } else { FREED_CPU }, 1);
        if gpu {
            crate::texevents::unmapped(at, bytes as usize);
        }
    }
    let freed_budget = t.used() < used_before;
    drop(g);
    // After a streaming pause the budget a loan raised steps back down with the use.
    t.repay();
    drop(t);
    notify_freed(freed_budget, freed_slots);
}

/// The trim of the chunk at `at`, `size` bytes, to its first `kept` slots
/// (the title's release of a map with a page count): the 64 KiB pages past
/// the kept slots' go back (and leave the title's count), and the kept
/// slots' last page becomes a small page whose slots past them go back.
fn trim(st: &mut State, t: &Locked, at: usize, size: u64, kept: u16) -> FreedSlots {
    add(TRIMS, 1);
    let keep = (u64::from(kept) << 12).wrapping_add(0xFFFF) & 0x1FFF_0000;
    let gone = (size.wrapping_add(4095) & !0xFFFF).wrapping_sub(keep);
    if size >= BIG {
        let Some(page) = st.page_of(at).filter(|&p| st.address(p) == at) else {
            breach(format_args!("a trim of {at:#x}+{size:#x}, which is no block; nothing is given back"));
            return FreedSlots::default();
        };
        let Some(b) = st.blocks.get(&page).copied() else {
            breach(format_args!("a trim of {at:#x}+{size:#x}, which is no block; nothing is given back"));
            return FreedSlots::default();
        };
        if b.order != 0 || gone != 0 {
            // The title's trim writer trims chunks of at most 64 KiB, which
            // are one page.
            breach(format_args!(
                "a trim of {at:#x}+{size:#x} to {kept} slots, a block of {} pages: not a shape the title makes; the \
                 chunk is kept whole",
                1u32 << b.order
            ));
            return FreedSlots::default();
        }
        if kept & 0xF != 0 {
            return st.unslot(t, at + (usize::from(kept) << 12), 16 - u32::from(kept & 0xF), "a trim");
        }
        return FreedSlots::default();
    }
    // A chunk of slots: the slots past the kept ones go back. Under 61441
    // bytes the title's own arithmetic would also give back a range of
    // pages that is not there (its 64 KiB rounding of the size is 0 and of
    // the kept slots is not).
    if gone != 0 {
        breach(format_args!(
            "a trim of the small chunk {at:#x}+{size:#x} to {kept} slots, which the title's release would mishandle; \
             its slots past those go back"
        ));
    }
    let n = slots_for(size);
    if u32::from(kept) < n {
        return st.unslot(t, at + (usize::from(kept) << 12), n - u32::from(kept), "a trim of a small chunk");
    }
    FreedSlots::default()
}

/// Something the allocator was asked that does not match what it holds:
/// said loudly (the first [`SAID`] of them), counted for the report.
fn breach(what: std::fmt::Arguments) {
    const SAID: u64 = 64;
    let n = BREACHES.fetch_add(1, Relaxed);
    if n < SAID {
        tracing::error!("streamed memory: {what} (an invariant of the allocator broken; {} so far)", n + 1);
    } else if n == SAID {
        tracing::error!("streamed memory: further broken invariants are counted in the report only");
    }
}

// Per-frame counts.
const BLOCKS_CPU: usize = 0;
const BLOCKS_GPU: usize = 1;
const SLOTS_CPU: usize = 2;
const SLOTS_GPU: usize = 3;
const FREED_CPU: usize = 5;
const FREED_GPU: usize = 6;
const FREED_SLOTS_CPU: usize = 7;
const FREED_SLOTS_GPU: usize = 8;
const SMALL_PAGES: usize = 10;
const SMALL_EMPTIED: usize = 11;
const MADE_SMALL: usize = 12;
const TRIMS: usize = 13;
const REFUSED_BUDGET: usize = 14;
const REFUSED_MAPS: usize = 15;
const REFUSED_ROOM: usize = 16;
const RESTED: usize = 21;
const COMMITS: usize = 22;
const DECOMMITS: usize = 23;
/// Nanoseconds in the system's commits and decommits.
const SYSTEM_NS: usize = 24;
/// Asks whether a storage read writes a block ([`State::written`]), and
/// the nanoseconds in them.
const IN_FLIGHT_ASKS: usize = 25;
const IN_FLIGHT_NS: usize = 26;
const COUNTS: usize = 27;

static FRAME: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];
static BREACHES: AtomicU64 = AtomicU64::new(0);
/// Bytes of the arena committed now.
static COMMITTED: AtomicU64 = AtomicU64::new(0);
static STARVED_SAID: AtomicBool = AtomicBool::new(false);

fn add(i: usize, n: u64) {
    FRAME[i].fetch_add(n, Relaxed);
    if i == REFUSED_BUDGET || i == REFUSED_ROOM {
        REFUSED_TOTAL.fetch_add(n, Relaxed);
        if i == REFUSED_ROOM {
            REFUSED_ROOM_TOTAL.fetch_add(n, Relaxed);
        }
        if i == REFUSED_BUDGET {
            REFUSED_FOR_BUDGET.fetch_add(n, Relaxed);
        }
    }
}

/// Hand-outs refused since the start, for the budget or for room: never
/// reset, so a reader takes differences (`crate::cardmem`'s streaming pressure).
static REFUSED_TOTAL: AtomicU64 = AtomicU64::new(0);

/// The streamed pool as the streaming pressure reads it: hand-outs refused
/// since the start, and the title's pool use and budget in bytes. `None`
/// before the arena is open.
pub(crate) fn pressure_sample() -> Option<(u64, u64, u64)> {
    if ARENA[1].load(Relaxed) == 0 {
        return None;
    }
    let t = title();
    // The title's counters, eight bytes each in its image, written under its lock: a copy through
    // the kernel (`crate::host::sample_counter`), not a volatile read racing it; none, no step.
    let used = crate::host::sample_counter(t.used)?;
    let budget = crate::host::sample_counter(t.budget)?;
    Some((REFUSED_TOTAL.load(Relaxed), used, budget))
}

/// Hand-outs refused for room (no committed page to take) since the start; never reset, like
/// [`REFUSED_TOTAL`]. The streaming pressure's near-band protection reads it ([`crate::cardmem`]).
static REFUSED_ROOM_TOTAL: AtomicU64 = AtomicU64::new(0);

pub(crate) fn refused_for_room() -> u64 {
    REFUSED_ROOM_TOTAL.load(Relaxed)
}

/// The pool's budget was set by the automatic policy ([`lower_budget`] with no `--stream-budget`).
static BUDGET_AUTOMATIC: AtomicBool = AtomicBool::new(false);

/// Whether the pool's budget is the automatic one for this card (not the launch's own).
pub(crate) fn budget_automatic() -> bool {
    BUDGET_AUTOMATIC.load(Relaxed)
}

pub(crate) fn refused_for_budget() -> u64 {
    REFUSED_FOR_BUDGET.load(Relaxed)
}

/// Hand-outs refused for the title's budget since the start (of
/// [`REFUSED_TOTAL`]).
static REFUSED_FOR_BUDGET: AtomicU64 = AtomicU64::new(0);

/// The elastic budget is opt-in in LX (`LARP_ELASTIC_BUDGET=1`); upstream runs it with every
/// automatic budget.
fn elastic_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_ELASTIC_BUDGET").is_ok_and(|v| v.trim() == "1");
        tracing::info!(on, "streamed memory: elastic pool budget (LARP_ELASTIC_BUDGET)");
        on
    })
}

// ---------------------------------------------------------------------------
// The elastic budget.
//
// The budget lowered for a small card ([`lower_budget`]) is what the title's
// streaming holds as it runs; a new scene asks for more at once, while the
// old one's memory is still held. At the budget the title's pager refuses,
// and the title retries until its own fit has let the old scene go: seconds
// of models and textures not there (roads, faces), with the card's memory
// under its target all the while (a drive on a 6 GB card: the pool at 2399
// of 2400 MB, 13,439 refusals in a frame, the card at 2.7 of 4.9 GB). So
// while the title is refused for the budget and the card has room under its
// target, the budget rises by [`ELASTIC_STEP`] a frame, up to the title's own
// budget and the arena; once the refusals have stopped for [`ELASTIC_CALM`]
// frames, or the card is past its target, it goes back down by a step a frame
// toward the lowered one, never under what the pool holds then: a budget
// lowered under the pool's use had the title retry tens of thousands of
// times a frame and shed slowly (`crate::cardmem` module comment), one at its
// use refuses only what is new, as at any budget. Only for the budget set
// automatically for this card: one the launch asked for stands.
//
// The card's use counts the free space in the texture heaps (`crate::texheap`),
// which the pool's next textures are placed in before any heap is made: on a
// 6 GB card the use sat at the target with 170-250 MB of it free there, and
// the budget never rose from its floor while the title was refused tens of
// millions of hand-outs a minute. That room, less the
// allocator's one spare heap, counts as room under the target.

/// The budget set for this card, and the most the elastic one rises to (the
/// title's own, within the arena); 0: none set, nothing moves.
static ELASTIC_BASE: AtomicU64 = AtomicU64::new(0);
static ELASTIC_MOST: AtomicU64 = AtomicU64::new(0);
/// Refusals for the budget at the last step, and frames since one.
static ELASTIC_SEEN: AtomicU64 = AtomicU64::new(0);
static ELASTIC_CALM_FRAMES: AtomicU64 = AtomicU64::new(0);
const ELASTIC_STEP: u64 = 32 << 20;
const ELASTIC_CALM: u64 = 300;

/// Whether the elastic budget can rise a step: under `most`, with the card's
/// use a step under its target.
fn elastic_grows(budget: u64, most: u64, card: u64, room: u64, target: u64) -> bool {
    card.saturating_sub(room) + ELASTIC_STEP <= target && budget < most
}

/// The most the pool could hold now: its budget, or its use and the card's
/// room under the target where the elastic budget may rise to that.
fn elastic_roof(budget: u64, most: u64, used: u64, card: u64, room: u64, target: u64) -> u64 {
    budget.max(most.min(used + target.saturating_sub(card.saturating_sub(room))))
}

/// For the streaming pressure (`crate::cardmem`): whether the budget rises at
/// a refusal, which is then no shortage, and [`elastic_roof`]. `None`: the
/// budget is not elastic.
pub(crate) fn elastic_room(used: u64, budget: u64, card: u64, room: u64, target: u64) -> Option<(bool, u64)> {
    if ELASTIC_BASE.load(Relaxed) == 0 {
        return None;
    }
    let most = ELASTIC_MOST.load(Relaxed);
    Some((elastic_grows(budget, most, card, room, target), elastic_roof(budget, most, used, card, room, target)))
}

/// The elastic budget's next value: `budget` now, `base` and `most` its
/// bounds, the pool's use `used`, refusals for the budget this frame,
/// `calm` frames without any, and the card's use against its target, of it
/// `room` free in the texture heaps for the pool's next textures.
#[allow(clippy::too_many_arguments)]
fn elastic_next(
    budget: u64,
    base: u64,
    most: u64,
    used: u64,
    refused: u64,
    calm: u64,
    card: u64,
    room: u64,
    target: u64,
) -> u64 {
    if refused > 0 && elastic_grows(budget, most, card, room, target) {
        return (budget + ELASTIC_STEP).min(most);
    }
    if budget > base && refused == 0 && (calm >= ELASTIC_CALM || card > target) {
        // Never under the pool's use, rounded up to a step.
        let floor = base.max(used.div_ceil(ELASTIC_STEP) * ELASTIC_STEP);
        return budget.saturating_sub(ELASTIC_STEP).max(floor).min(budget);
    }
    budget
}

/// One frame's step of the elastic budget (comment above), with the card's
/// use, the free space in the texture heaps and the target: the new budget
/// if it moved.
pub(crate) fn elastic_tick(card: u64, room: u64, target: u64) -> Option<u64> {
    let base = ELASTIC_BASE.load(Relaxed);
    if base == 0 || ARENA[1].load(Relaxed) == 0 {
        return None;
    }
    let total = REFUSED_FOR_BUDGET.load(Relaxed);
    let refused = total.saturating_sub(ELASTIC_SEEN.swap(total, Relaxed));
    let calm = if refused > 0 {
        ELASTIC_CALM_FRAMES.store(0, Relaxed);
        0
    } else {
        ELASTIC_CALM_FRAMES.fetch_add(1, Relaxed) + 1
    };
    let t = title();
    // SAFETY: the title's counters, eight bytes each in its image; read
    // without its lock.
    let (used, budget) =
        unsafe { ((t.used as *const u64).read_volatile(), (t.budget as *const u64).read_volatile()) };
    let next = elastic_next(budget, base, ELASTIC_MOST.load(Relaxed), used, refused, calm, card, room, target);
    if next == budget {
        return None;
    }
    let l = Locked::take();
    // SAFETY: the title's pool budget, eight bytes in its image, written
    // under its lock as its pager reads it.
    unsafe { (l.0.budget as *mut u64).write_volatile(next) };
    // A streaming pause's loan is repaid to the budget as it stands now.
    if LOWERED.load(Relaxed) != 0 {
        LOWERED.store(next, Relaxed);
    }
    drop(l);
    Some(next)
}

/// The shortest time between two INFO lines of content given up.
/// The shortest time between two lines of content given up once the session's
/// first has gone out at INFO.
const GIVEN_UP_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// Content given up since the last line about it, so a pool losing pages shows
/// in the log of every build (the frame line below is DEBUG only, and its own
/// window counters are compiled out of a release build) without a line each
/// second.
///
/// The first line of a session is INFO and the rest DEBUG, because giving
/// pages back is **routine**: [`crate::streamed::placed`] discards the
/// texture pages of every chunk it places, so a healthy pool feeding a moving
/// camera does this constantly. Said at INFO every minute it would bury the
/// file it is meant to help read, and it would stop meaning "something went
/// missing". One INFO line states the fact once; the rate is what the log is
/// for, and `LARP_LOG` can turn the rest on.
struct GivenUp {
    /// When the last line was said; `None` before the first.
    said: Option<std::time::Instant>,
    /// [`crate::mips::given_up_bytes`] as of the last report.
    seen: u64,
    /// Bytes given up since the last line: added to at each report, said
    /// (and reset) when the line goes out.
    pending: u64,
}

impl GivenUp {
    const fn new() -> Self {
        Self { said: None, seen: 0, pending: 0 }
    }

    /// Adds one report's total and returns the bytes to say now with the
    /// time since the last line (`None` for the first) and whether this is
    /// the session's first line, at most once a [`GIVEN_UP_EVERY`]; the bytes
    /// start again from zero once said.
    fn note(
        &mut self,
        now: std::time::Instant,
        total: u64,
    ) -> Option<(u64, Option<std::time::Duration>, bool)> {
        // Saturating: the total counts from the start, so this cannot go
        // back, but a garbage figure must not panic a debug build.
        self.pending = self.pending.saturating_add(total.saturating_sub(self.seen));
        // Monotonic even if two reports arrive out of order: a caller samples
        // the total before taking the lock, so an older sample can reach
        // `note` after a newer one. Setting `seen` backwards would make the
        // next report count the same bytes again (a double count in a line
        // meant to be conservative). The total only ever rises, so the larger
        // sample is always the newer one.
        self.seen = self.seen.max(total);
        if self.pending == 0 {
            return None;
        }
        let since = self.said.map(|s| now.saturating_duration_since(s));
        let first = self.said.is_none();
        if since.is_some_and(|d| d < GIVEN_UP_EVERY) {
            return None;
        }
        self.said = Some(now);
        Some((std::mem::take(&mut self.pending), since, first))
    }
}

static GIVEN_UP: Mutex<GivenUp> = Mutex::new(GivenUp::new());

/// Takes this report's [`crate::mips::given_up_bytes`] and returns the bytes
/// given up to say now, or `None` if no line is due.
///
/// The lock is taken on every report, with no atomics in front of it. A
/// fast path that skipped the lock when "nothing moved and nothing is held"
/// cannot be made correct with two relaxed counters: a report can read
/// `held = false` before another thread's report sets `held = true` and
/// advances `seen`, then read that new `seen`, and skip the lock while bytes
/// are held for a line. If the total never rose again those bytes would
/// never be said. One counter would have to carry both facts, i.e. be the
/// same lock under another name.
///
/// What the unlock costs is nothing worth the care: [`line`] runs off the
/// meter's frame, so this is a few times a second on the presenter's own
/// thread, and `note` returns before doing any work when there is nothing to
/// say.
///
/// The window figure has to be a difference taken here. `mips` counts the
/// total since the start in every build ([`crate::mips::given_up_bytes`]),
/// but the per-window counters for the same quantity beside it
/// (`DISCARDED_BYTES`, `RESET_BYTES`) are compiled out of a release build
/// (`crate::mips::add`), and the one line that prints them is DEBUG.
fn given_up_since(
    now: std::time::Instant,
) -> Option<(u64, Option<std::time::Duration>, bool)> {
    let total = crate::mips::given_up_bytes();
    let mut g = GIVEN_UP.lock().unwrap_or_else(|e| e.into_inner());
    // `note` keeps `seen` monotonic itself, so a sample taken before another
    // caller's is harmless: it adds nothing and says nothing.
    g.note(now, total)
}

/// The line of `bytes` of loaded textures' pages given up `since` the last
/// line (`None`: since the process started).
///
/// It does not say whether anything was also refused for the budget: that
/// has a line of its own (#631), and guessing here could contradict it.
/// What it does say is where the bytes went, because that is the part a
/// reader of the log would otherwise have to infer from silence.
///
/// The first line counts from process start, not from the layer's start:
/// [`crate::mips::given_up_bytes`] is a plain atomic that begins at zero, and
/// nothing seeds it, so the only interval the first figure can honestly be is
/// the whole process's.
fn given_up_line(bytes: u64, since: Option<std::time::Duration>) -> String {
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let since = since.map_or_else(
        || "since the process started".to_owned(),
        |d| format!("in the last {} s", d.as_secs()),
    );
    format!(
        "streamed memory: {:.1} MB of loaded textures' pages given up to the system {since}; those bytes are still \
         committed and their textures are on the card, so a texture read again from there is fetched from storage \
         rather than found in the PC's memory",
        mb(bytes)
    )
}

/// The allocator's frame line, in every build, beside the line of changes
/// of title memory's mapping (`crate::host`).
pub(crate) fn line(frames: f64) {
    if ARENA[1].load(Relaxed) == 0 {
        return;
    }
    let counts: [u64; COUNTS] = std::array::from_fn(|i| FRAME[i].swap(0, Relaxed));
    let budget = FORCED.load(Relaxed);
    if budget != 0 && counts[REFUSED_BUDGET] >= 10_000 && !STARVED_SAID.swap(true, Relaxed) {
        tracing::warn!(budget_mib = budget >> 20, refused = counts[REFUSED_BUDGET],
            "streamed memory: the explicit launch budget repeatedly refused loads, which can leave models or textures at low detail");
    }
    // Content the pool gave back to the system while refusing nothing: the
    // case the refusal line above (#631) cannot cover, and the common one once
    // the pool rests at its budget rather than above it. Above the DEBUG return
    // below, so it can be said in every build - at INFO once a session, since
    // `crate::streamed::placed` gives pages up routinely and a repeating INFO
    // line would both bury the log and stop meaning anything; every later
    // line is DEBUG.
    if let Some((bytes, since, first)) = given_up_since(std::time::Instant::now()) {
        if first {
            tracing::info!("{}", given_up_line(bytes, since));
        } else {
            tracing::debug!("{}", given_up_line(bytes, since));
        }
    }
    // The registry walk and allocator lock below are only for the debug
    // line. Do not stop a title present or streaming worker for a hidden line.
    if !tracing::enabled!(tracing::Level::DEBUG) { return; }
    let c = counts.map(|count| count as f64 / frames);
    let (counted, resting) = state().as_ref().map_or((0, 0), |s| (s.counted, s.resting.len()));
    let t = title();
    // SAFETY: the title's counters, eight bytes each in its image; read
    // without its lock, for the log.
    let (used, budget) =
        unsafe { ((t.used as *const u64).read_volatile(), (t.budget as *const u64).read_volatile()) };
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let (textures, texture_bytes, texture_pages) =
        crate::texevents::placed_in(ARENA[0].load(Relaxed) as u64, ARENA[1].load(Relaxed) as u64);
    tracing::debug!(
        "streamed memory per frame (the layer's allocator): handed out {:.1} CPU blocks, {:.1} GPU blocks, {:.1} CPU \
         slot runs, {:.1} GPU slot runs ({:.1} new small pages); given back {:.1} CPU blocks, {:.1} GPU blocks, \
         {:.1} CPU slot runs, {:.1} GPU slot runs ({:.1} small pages emptied, {:.2} trims, {:.2} blocks made small \
         pages); refused {:.2} for the budget, {:.2} maps undone, {:.2} for room in the arena; blocks given back \
         under a read {:.2} (resting now {}); now in use {:.1} MB by its count, {:.1} MB by the title's \
         (g_mem_stream_pool_used, budget {:.1} MB), arena committed {:.1} MB ({:.1} commits and {:.1} decommits a \
         frame, {:.3} ms in them); {:.1} asks whether a storage read writes a block, {:.3} ms in them; \
         textures placed in it now {} of \
         {:.1} MB, {:.1} MB of that on pages that hold nothing else; loaded textures' pages given up to the system \
         since the start {:.1} MB; broken invariants since the start {}",
        c[BLOCKS_CPU],
        c[BLOCKS_GPU],
        c[SLOTS_CPU],
        c[SLOTS_GPU],
        c[SMALL_PAGES],
        c[FREED_CPU],
        c[FREED_GPU],
        c[FREED_SLOTS_CPU],
        c[FREED_SLOTS_GPU],
        c[SMALL_EMPTIED],
        c[TRIMS],
        c[MADE_SMALL],
        c[REFUSED_BUDGET],
        c[REFUSED_MAPS],
        c[REFUSED_ROOM],
        c[RESTED],
        resting,
        mb(counted),
        mb(used),
        mb(budget),
        mb(COMMITTED.load(Relaxed)),
        c[COMMITS],
        c[DECOMMITS],
        c[SYSTEM_NS] / 1e6,
        c[IN_FLIGHT_ASKS],
        c[IN_FLIGHT_NS] / 1e6,
        textures,
        mb(texture_bytes),
        mb(texture_pages),
        mb(crate::mips::given_up_bytes()),
        BREACHES.load(Relaxed),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn a_loan_fits_the_hand_out_and_a_step_up_to_the_ceiling() {
        const MIB: u64 = 1 << 20;
        assert_eq!(loan(2200 * MIB, 4 * MIB, 2200 * MIB, 3977 * MIB), Some(2268 * MIB));
        assert_eq!(loan(3970 * MIB, 4 * MIB, 3970 * MIB, 3977 * MIB), Some(3977 * MIB));
        assert_eq!(loan(3976 * MIB, 4 * MIB, 3976 * MIB, 3977 * MIB), None);
        assert_eq!(repaid(3000 * MIB, 2200 * MIB, 2500 * MIB), 2500 * MIB);
        assert_eq!(repaid(3000 * MIB, 2200 * MIB, 1800 * MIB), 2200 * MIB);
        assert_eq!(repaid(2200 * MIB, 2200 * MIB, 2600 * MIB), 2200 * MIB);
    }

    #[test]
    fn a_small_page_leaves_room_for_the_maps_uncounted_blocks() {
        let page = PAGE as u64;
        // One block of 64 KiB and a CPU and a GPU slot under two pages: the
        // estimate (one block, one page) passes, the second page does not.
        assert!(fits_budget(0, page + page, 2 * page));
        assert!(!fits_budget(page, page + page, 2 * page));
        assert!(fits_budget(page, page + page, 3 * page));
        // A map of slots alone may still take the last page of the budget.
        assert!(fits_budget(page, page, 2 * page));
        assert!(!fits_budget(2 * page, page, 2 * page));
        assert!(!fits_budget(u64::MAX - 1, page, u64::MAX));
    }

    #[test]
    fn a_release_of_a_wrapping_size_names_no_block() {
        let page = PAGE as u64;
        assert_eq!(round64k_checked(page + 1), Some(2 * page));
        assert_eq!(round64k_checked(u64::MAX), None);
        assert!(block_holds(1, 2 * page));
        assert!(block_holds(1, page));
        assert!(!block_holds(1, 2 * page + 1));
        assert!(!block_holds(1, 0));
        // Rounded with wrapping, this would be no bytes and fit any block.
        assert!(!block_holds(0, u64::MAX));
    }

    #[test]
    fn small_streaming_categories_keep_their_quota_inside_the_pool() {
        const MIB: u64 = 1 << 20;
        let own = 3072 * MIB;
        let requested = 2048 * MIB;

        for mib in [0, 1, 8, 16, 32] {
            assert_eq!(stream_category_budget(mib * MIB, own, requested), mib * MIB);
        }
        assert_eq!(stream_category_budget(32 * MIB, own, 16 * MIB), 16 * MIB);
        assert_eq!(stream_category_budget(1536 * MIB, own, requested), 1024 * MIB);
    }

    #[test]
    fn an_integrated_gpu_is_sized_by_its_memory_budget_not_its_dedicated_share() {
        const MIB: u64 = 1 << 20;
        let figures = |system, budget| Some(crate::cardmem::Figures { budget, system, used: 0 });
        let uma = |system, budget| auto_stream_budget_for_adapter(figures(system, budget), 512 * MIB, Some(true), true);
        // A 512 MB share sized it as a 6 GB card; 6 GB of budget is one.
        assert_eq!(uma(6 << 30, 6 << 30), AUTO_SMALL_MIB << 20);
        assert_eq!(uma(12 << 30, 6 << 30), 0);
        assert_eq!(uma(8 << 30, 0), AUTO_SMALL_MIB << 20);
        // A card is sized by its dedicated memory.
        assert_eq!(auto_stream_budget_for_adapter(figures(9 << 30, 9 << 30), 16 << 30, Some(false), true), 0);
    }

    #[test]
    fn the_pools_roof_counts_the_cards_room_and_a_rise_is_no_shortage() {
        const MB: u64 = 1 << 20;
        let (most, target) = (3977 * MB, 6645 * MB);
        // Shrunk to its use with the card under its target: room again.
        let roof = elastic_roof(2400 * MB, most, 2328 * MB, 6186 * MB, 0, target);
        assert_eq!(roof, 2787 * MB);
        assert!(2328 * MB * 1000 / roof < 900);
        // The card at or past its target: the budget alone.
        assert_eq!(elastic_roof(3552 * MB, most, 3537 * MB, 6700 * MB, 0, target), 3552 * MB);
        // Never past the title's own.
        assert_eq!(elastic_roof(3900 * MB, most, 3890 * MB, 5000 * MB, 0, target), most);
        assert!(elastic_grows(3008 * MB, most, 5500 * MB, 0, target));
        assert!(!elastic_grows(most, most, 5500 * MB, 0, target));
        assert!(!elastic_grows(3008 * MB, most, target, 0, target));
    }

    /// The pressure's counter read through the kernel: zero is told from unavailable.
    #[test]
    fn pressure_counter_distinguishes_zero_from_unavailable() {
        for value in [0u64, 2400 << 20, u64::MAX] {
            assert_eq!(crate::host::sample_counter((&raw const value) as usize), Some(value));
        }
        assert_eq!(crate::host::sample_counter(0), None);
    }

    /// The budget follows the pool's use down, so against the budget the pool stays
    /// full after a scene: against what it could hold, the pressure comes off.
    #[test]
    fn the_pressure_comes_off_once_the_elastic_budget_fell_to_the_pools_use() {
        use crate::cardmem::{MOST_PRESSURE, Pressure, Sample};
        const MB: u64 = 1 << 20;
        let (base, most, target) = (2400 * MB, 3977 * MB, 6645 * MB);
        let (used, card) = (2769 * MB, 5900 * MB);
        // What the pressure ends at, the pool's use taken against `full` of the budget.
        let after = |full: &dyn Fn(u64) -> u64| {
            let mut p = Pressure::default();
            while p.level < MOST_PRESSURE {
                p.step(Sample { refused: 1, pool_milli: 1000, card_over: false, card_far: false, past_budget: false, protect_near: false }, false);
            }
            let mut budget = most;
            for calm in 0..20_000 {
                budget = elastic_next(budget, base, most, used, 0, calm, card, 0, target);
                let pool_milli = used * 1000 / full(budget);
                p.step(Sample { refused: 0, pool_milli, card_over: false, card_far: false, past_budget: false, protect_near: false }, false);
            }
            (p.level, budget)
        };
        assert_eq!(after(&|budget| budget).1, 2784 * MB);
        assert_eq!(after(&|budget| elastic_roof(budget, most, used, card, 0, target)).0, 0);
        assert_eq!(after(&|budget| budget).0, MOST_PRESSURE);
    }

    #[test]
    fn the_elastic_budget_rises_for_a_scene_while_the_card_has_room_and_never_drops_under_the_use() {
        const MB: u64 = 1 << 20;
        let (base, most) = (2400 * MB, 3968 * MB);
        let target = 4899 * MB;
        // Refused at the budget, the card with room: one step up a frame.
        assert_eq!(elastic_next(base, base, most, base, 500, 0, 2700 * MB, 0, target), base + ELASTIC_STEP);
        // Not past the title's own.
        assert_eq!(elastic_next(most, base, most, most, 500, 0, 2700 * MB, 0, target), most);
        // The card at its target: refused as before, no rise.
        assert_eq!(elastic_next(base, base, most, base, 500, 0, target, 0, target), base);
        // At its target with room in the texture heaps: that room counts.
        assert_eq!(elastic_next(base, base, most, base, 500, 0, target, 200 * MB, target), base + ELASTIC_STEP);
        // Less room than a step: no rise.
        assert_eq!(elastic_next(base, base, most, base, 500, 0, target, ELASTIC_STEP / 2, target), base);
        // Room never lowers it: calm or past the target it goes down as before.
        assert_eq!(elastic_next(3000 * MB, base, most, 1500 * MB, 0, 1, target + MB, 500 * MB, target), 3000 * MB - ELASTIC_STEP);
        // Calm: a step down a frame, toward the lowered budget.
        let raised = 3000 * MB;
        assert_eq!(elastic_next(raised, base, most, 1500 * MB, 0, ELASTIC_CALM, 4000 * MB, 0, target), raised - ELASTIC_STEP);
        // Never under the pool's use (rounded up to a step).
        assert_eq!(elastic_next(raised, base, most, 2990 * MB, 0, ELASTIC_CALM, 4000 * MB, 0, target), raised);
        // The card past its target lowers it without the calm, still not under the use.
        assert_eq!(elastic_next(raised, base, most, 2500 * MB, 0, 1, 5000 * MB, 0, target), raised - ELASTIC_STEP);
        // Not calm yet and the card with room: it stays.
        assert_eq!(elastic_next(raised, base, most, 1500 * MB, 0, 10, 4000 * MB, 0, target), raised);
        // At the lowered budget nothing goes lower.
        assert_eq!(elastic_next(base, base, most, 100 * MB, 0, ELASTIC_CALM, 6000 * MB, 0, target), base);
    }

    #[test]
    fn auto_stream_budget_only_lowers_small_cards_without_an_asked_budget() {
        const MIB: u64 = 1 << 20;
        const GIB: u64 = 1 << 30;
        for sized in [false, true] {
            assert_eq!(auto_stream_budget(2000 * MIB, 0, 0, sized), 2000 * MIB);
            assert_eq!(auto_stream_budget(2000 * MIB, 8 * GIB, 16 * GIB, sized), 2000 * MIB);
            assert_eq!(auto_stream_budget(0, 4 * GIB, 16 * GIB, sized), 0);
            assert_eq!(auto_stream_budget(0, 9 * GIB, 10 * GIB, sized), 0);
            assert_eq!(auto_stream_budget(0, 8 * GIB, 0, sized), 0);
        }

        // A DXGI budget or launch cap can change independently of dedicated VRAM.
        assert_eq!(auto_stream_budget(0, 5 * GIB, 6 * GIB, true), 2300 * MIB);
        assert_eq!(auto_stream_budget(0, 6 * GIB, 7 * GIB - 1, true), 2300 * MIB);
        assert_eq!(auto_stream_budget(0, 6 * GIB, 7 * GIB, true), 2400 * MIB);
        assert_eq!(auto_stream_budget(0, 6 * GIB, 8 * GIB, true), 2400 * MIB);
        assert_eq!(auto_stream_budget(0, 0, 8 * GIB, true), 2400 * MIB);

        // Half mode uses the process budget when available and rounds down to a page.
        assert_eq!(auto_stream_budget(0, 6 * GIB + PAGE as u64, 8 * GIB, false), 3 * GIB);
        assert_eq!(auto_stream_budget(0, 9 * GIB, 8 * GIB, false), 4 * GIB);
        assert_eq!(auto_stream_budget(0, 0, 8 * GIB, false), 0);
    }

    #[test]
    fn content_given_up_while_nothing_is_refused_says_a_line_at_most_once_a_minute() {
        const MIB: u64 = 1 << 20;
        let t0 = Instant::now();
        let mut g = GivenUp::new();
        // Nothing given up since the start: no line, however many reports.
        assert_eq!(g.note(t0, 0), None);
        assert_eq!(g.note(t0 + Duration::from_secs(3), 0), None);
        // The first bytes given up say a line at once, the whole window, and
        // are marked as the session's first so the caller can say it at INFO.
        assert_eq!(
            g.note(t0 + Duration::from_secs(10), 8 * MIB),
            Some((8 * MIB, None, true))
        );
        // Then the throttle holds, but the bytes are kept, not dropped.
        assert_eq!(g.note(t0 + Duration::from_secs(30), 12 * MIB), None);
        // A report one millisecond early is still too early.
        assert_eq!(
            g.note(
                t0 + GIVEN_UP_EVERY + Duration::from_secs(10) - Duration::from_millis(1),
                20 * MIB
            ),
            None
        );
        // At the minute the window's bytes go out together. (The gap is
        // from when the last line was said, at t0 + 10 s.) This one is not
        // the session's first, so it is for DEBUG.
        assert_eq!(
            g.note(t0 + GIVEN_UP_EVERY + Duration::from_secs(10), 20 * MIB),
            Some((12 * MIB, Some(GIVEN_UP_EVERY), false))
        );
        // A report where the total did not move says nothing, even once the
        // throttle has expired.
        assert_eq!(g.note(t0 + Duration::from_secs(150), 20 * MIB), None);
        // The next window counts from where the last line left the total,
        // and says how long it has been since that line.
        assert_eq!(
            g.note(t0 + Duration::from_secs(200), 28 * MIB),
            Some((8 * MIB, Some(Duration::from_secs(130)), false))
        );
    }

    #[test]
    fn a_line_about_given_up_content_says_the_window_and_its_limit() {
        let first = given_up_line(3 << 20, None);
        assert!(first.contains("3.0 MB"), "{first}");
        // The counter is process-wide and starts at zero, so the first line
        // must not claim to cover only the layer's own lifetime.
        assert!(first.contains("since the process started"), "{first}");
        assert!(!first.contains("since the layer started"), "{first}");
        // It must not claim anything about refusals: that is #631's line.
        assert!(!first.contains("nothing refused"), "{first}");
        assert!(first.contains("committed"), "{first}");
        let later = given_up_line((3 << 20) + (1 << 19), Some(GIVEN_UP_EVERY));
        assert!(later.contains("3.5 MB"), "{later}");
        assert!(later.contains("in the last 60 s"), "{later}");
    }

    #[test]
    fn a_report_whose_total_has_not_moved_still_says_the_bytes_it_holds() {
        // The bug this guards, in both the shapes it had: a report that
        // only asked whether the total moved would skip the lock, and bytes
        // held back by the throttle would wait for the next page given up -
        // which on a pool that has gone quiet may never come. Reading the
        // "held" flag beside the total as two relaxed atomics let a report
        // read a stale "not held" against a fresh total and skip the lock
        // with bytes held, so the lock is now taken on every report.
        const MIB: u64 = 1 << 20;
        let t0 = Instant::now();
        let mut g = GivenUp::new();
        // Nothing given up yet: the lock changes nothing.
        assert_eq!(g.note(t0, 0), None);
        // The first bytes go out at once, so the window opens.
        assert_eq!(g.note(t0, 10 * MIB), Some((10 * MIB, None, true)));
        // More bytes inside the throttle are held, not said.
        assert_eq!(g.note(t0 + Duration::from_secs(5), 20 * MIB), None);
        // The total then does not move at all. A report whose fast path
        // asked "did it move, and is anything held?" could answer "no" with
        // a stale flag and never take the lock again; taking it, the held
        // bytes go out as soon as the throttle allows, with no further page
        // given up needed.
        assert_eq!(
            g.note(t0 + GIVEN_UP_EVERY, 20 * MIB),
            Some((10 * MIB, Some(GIVEN_UP_EVERY), false))
        );
        // And with them said, further reports with nothing new are quiet.
        assert_eq!(g.note(t0 + Duration::from_secs(200), 20 * MIB), None);
    }

    #[test]
    fn an_older_report_arriving_late_does_not_count_its_bytes_twice() {
        // The total is sampled before the lock, so with more than one caller
        // an older sample can reach `note` after a newer one. `seen` must then
        // stay at the larger figure, or the next report sees a fall, adds the
        // difference again, and the line overstates what was given up.
        const MIB: u64 = 1 << 20;
        let t0 = Instant::now();
        let mut g = GivenUp::new();
        assert_eq!(g.note(t0, 10 * MIB), Some((10 * MIB, None, true)));
        // A stale sample of 8 MiB arrives after the 10 MiB one. Nothing new was
        // given up, so it must neither say a line nor move `seen` back.
        assert_eq!(g.note(t0 + Duration::from_secs(1), 8 * MIB), None);
        assert_eq!(g.seen, 10 * MIB);
        // The next genuine rise counts only the bytes beyond 10 MiB.
        assert_eq!(
            g.note(t0 + GIVEN_UP_EVERY, 12 * MIB),
            Some((2 * MIB, Some(GIVEN_UP_EVERY), false))
        );
    }
}
