//! The title's fixed object pools that its streaming fills (1.0.2.1): their sizes at start, and one
//! of them larger on request.
//!
//! Three pools, each built at start by `+0x16cbe00(pool, count, object size)` with a count from the
//! title's pool-size table, abort the title (`int3` at +0x5248f91) when one is full. That happened at
//! the bench's teleport across the map when streaming ran late (1 of ~35 starts as shipped, most
//! starts with fewer decompression workers). A detour on the pool's init logs the three pools'
//! addresses and counts, so a crash's register dump (rcx at +0x5248f91) names the pool;
//! `PENGVIN_POOL_SCALE=N` (default 1 = as shipped) multiplies the first one's count (hash 0x1efc75e3, objects 0xc0
//! bytes), the only one no other count is summed with (+0x5ca7eb0 adds the other two into a total).
//!
//! **Every pool is as shipped by default (2026-12-18).** The scales were the cause of the long-play aborts, not a
//! cure: the title keeps its models within the second pool's count itself. The model-type store's budget check
//! (its vtable +0x28, +0x962d70) sums the registered models (+0x76d5ca8, one per registration at +0x26775b1),
//! the archetypes asked this frame (store +0xe0) and store +0xd8, and when they reach that count (+0x962df0) it
//! flags the store; the next frame +0x5441c00 clears the use stamps (slot +8) of its 50 least recently used
//! model-type files, so the streaming unloads them and their models. With the count scaled 2x the budget was
//! never reached: model-type files were placed 1536 and unloaded 292 times in a dropspot run (shipped: 2575 and
//! 2056; larp, as shipped: 2379 and 1828), the first pool held 61-66k models from the first load on instead of
//! 32-50k (larp 31-50k), and in long play pools that follow the model count (3-7) ran out one after another.

mod monitor;
mod sites;

use std::sync::atomic::{AtomicUsize, Ordering};

/// The pool's init: `push r15; push r14; push rsi; push rdi` (6 bytes, no branch, nothing PC-relative).
pub(crate) const INIT: usize = 0x16c_be00;
pub(crate) const INIT_BYTES: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57];

/// Where each constructor returns to after the init, its size hash and object size. The fourth
/// (64-byte objects, hash 0x19b75682, pointer at +0x999e9a8) holds the parts each first-pool object
/// takes at +0x524a640; with only the first one doubled it ran out after ~25 minutes of play (`int3` at
/// +0x524a749, 2026-12-17), so it is scaled with the first (`PENGVIN_POOL4_SCALE`, default as
/// `PENGVIN_POOL_SCALE`). Its hash is read nowhere else.
const CALLERS: [(usize, u32, u32); 4] = [
    (0x5ab_b987, 0x1efc_75e3, 0xc0),
    (0x5ab_ba87, 0xda79_3f18, 0x220),
    (0x5ab_be87, 0x89fd_a7d2, 0xe0),
    (0x5ab_bc87, 0x19b7_5682, 0x40),
];

/// More streaming pools of the same init, by constructor return and object size: +0x5abb307 (16 B, 98000,
/// hash 0xc12c9884, pointer +0x8fe1088; full, it aborts at +0x5290e65: a crash on 2026-12-18 after
/// 65 minutes), and three the monitor saw above 90% in that session: +0x5abb907 (40 B, 19000), +0x5abb687
/// (304 B, 41000), +0x5abb807 (8 B, 12000). `PENGVIN_POOL7_SCALE` (default 1; capped at the 17-bit list).
/// All four only filled because the scaled second pool's count switched the title's model unloading off (above).
/// +0x5abb687 is left as shipped: doubled (+12.5 MB) it ran the title's fixed heap out at one start
/// (`int3` +0x22106e0, twice).
const MORE: [(usize, u32); 3] = [(0x5ab_b307, 0x10), (0x5ab_b907, 0x28), (0x5ab_b807, 0x8)];

/// The free list's index is 17 bits and 0x1fffe means empty.
const MOST: u32 = 0x1_fffd;

static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
pub(super) static BASE: AtomicUsize = AtomicUsize::new(0);

/// # Safety
/// The title at `base` is mapped, its bytes at `INIT` are `INIT_BYTES`, and no title thread runs yet.
pub(crate) unsafe fn install(base: usize) -> Result<(), pengvin_loader::detour::DetourError> {
    BASE.store(base, Ordering::Relaxed);
    // SAFETY: the caller's promise; INIT_BYTES are whole instructions, no branch, nothing PC-relative.
    unsafe { pengvin_loader::detour::detour(base + INIT, &INIT_BYTES, &[], entry as *const () as usize, &ORIGINAL) }
}

/// Passes the return address as a fifth argument and keeps the first four (r9 included) as they came.
#[unsafe(naked)]
extern "win64" fn entry() {
    core::arch::naked_asm!(
        "mov rax, [rsp]",
        "sub rsp, 0x38",
        "mov [rsp + 0x20], rax",
        "call {f}",
        "add rsp, 0x38",
        "ret",
        f = sym init,
    )
}

extern "win64" fn init(pool: usize, count: u32, size: u32, fourth: usize, from: usize) -> u64 {
    let base = BASE.load(Ordering::Relaxed);
    let mut asked = count;
    if MORE.iter().any(|&(at, bytes)| base + at == from && bytes == size) {
        let times = std::env::var("PENGVIN_POOL7_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(1u32).max(1);
        asked = count.saturating_mul(times).min(MOST.max(count));
        tracing::info!(
            pool = format_args!("{pool:#x}"),
            from = format_args!("+{:#x}", from - base),
            count,
            made = asked,
            object_bytes = size,
            "title pool: a further streaming pool made larger (PENGVIN_POOL7_SCALE)"
        );
    } else if let Some(&(_, hash, _)) = CALLERS.iter().find(|&&(at, _, bytes)| base + at == from && bytes == size) {
        let scale = match hash {
            h if h == CALLERS[0].1 => scale("PENGVIN_POOL_SCALE"),
            h if h == CALLERS[3].1 => scale("PENGVIN_POOL4_SCALE"),
            _ => 1,
        };
        asked = count.saturating_mul(scale).min(MOST.max(count));
        tracing::info!(
            pool = format_args!("{pool:#x}"),
            hash = format_args!("{hash:#010x}"),
            count,
            made = asked,
            object_bytes = size,
            "title pool: a streaming object pool is made (a full one aborts the title at +0x5248f91 with rcx = the pool)"
        );
    }
    let from = from.wrapping_sub(base);
    let asked = roomier(from, size, count, asked, MOST);
    let original = ORIGINAL.load(Ordering::Acquire);
    // SAFETY: the function as it was, stored by the detour before it went in; same signature.
    let original: extern "win64" fn(usize, u32, u32, usize) -> u64 = unsafe { std::mem::transmute(original) };
    let out = original(pool, asked, size, fourth);
    monitor::made(pool, from, size, count, asked);
    out
}

/// The getter of the second pool's count (size hash 0x76bc4f20): `mov rax, [rip+disp32]` (7 bytes, its
/// displacement at 3), then a jump to the size lookup. Five places size their tables by it, among them the
/// static pool at +0x76d5c98 that aborts the title at +0x2677612 when full: with the first pool larger, that
/// one ran out instead (2 of 21 starts). The hash is read nowhere else, so scaling the getter keeps them equal.
/// It is also the budget of the title's model unloading (module doc): scaled, models are no longer unloaded. So
/// the getter is only detoured when `PENGVIN_POOL2_SCALE` (or `PENGVIN_POOL_SCALE`) asks for more than shipped.
pub(crate) const COUNT: usize = 0x96_2df0;
pub(crate) const COUNT_BYTES: [u8; 7] = [0x48, 0x8b, 0x05, 0xf9, 0xc0, 0x25, 0x0a];
/// That pool's free list index is 22 bits.
const COUNT_MOST: u32 = 0x3f_fffd;

static COUNT_ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// What all pools together may grow by: most take their storage from one fixed heap of the title's, which four
/// times the room for all of them overflowed at start (`int3` at +0x22106e0).
const GROWTH_MOST_BYTES: u64 = 16 << 20;
/// A pool the title means to run full would double every session: none grows past this many times its size.
const TIMES_MOST: u32 = 4;

/// The constructors of the streaming's pools, side by side in the image: every pool that ran out in play is one.
/// Growing 43 pools of all kinds by their peaks overflowed another table at start (`int3` at +0x1239085), so
/// only these grow unless `PENGVIN_POOL_HEADROOM_SITES=<from>-<to>` (hex offsets) names others.
const STREAMING: std::ops::Range<usize> = 0x5ab_9000..0x5ab_c000;

fn range(text: &str) -> Option<std::ops::Range<usize>> {
    let (from, to) = text.split_once('-')?;
    Some(usize::from_str_radix(from, 16).ok()?..usize::from_str_radix(to, 16).ok()?)
}

/// `wanted` objects for a pool shipped with `count`: never fewer than shipped, within its free list's index
/// (`most`), [`TIMES_MOST`], and a 16-bit index where the shipped count fits one. Tiny pools stay as shipped.
fn bounded(count: u32, wanted: u32, most: u32) -> u32 {
    if count < 8 {
        return count;
    }
    let index = if count <= 0xfffd { most.min(0xfffd) } else { most };
    wanted.min(count.saturating_mul(TIMES_MOST)).min(index).max(count)
}

/// Twice the peak of earlier sessions for a pool that has been more than half full, else as shipped.
fn learned(count: u32, peak: u32) -> u32 {
    if peak > count / 2 { peak.saturating_mul(2) } else { count }
}

#[derive(Clone, Copy)]
enum Headroom {
    Learned,
    Times(u32),
}

/// The count to make: `PENGVIN_POOL_HEADROOM=auto` gives the pools of [`sites::ALONE`] room by what earlier
/// sessions used of them, `N` that many times the shipped room to each, unset nothing. One with a scale of its
/// own keeps the larger.
fn roomier(from: usize, size: u32, count: u32, asked: u32, most: u32) -> u32 {
    static HEADROOM: std::sync::LazyLock<Headroom> = std::sync::LazyLock::new(|| {
        let set = std::env::var("PENGVIN_POOL_HEADROOM").unwrap_or_default();
        tracing::info!(set, sites = sites::ALONE.len(), "title pools: headroom (PENGVIN_POOL_HEADROOM)");
        if set == "auto" { Headroom::Learned } else { Headroom::Times(set.parse().unwrap_or(1)) }
    });
    static GROWN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    static RANGE: std::sync::LazyLock<std::ops::Range<usize>> = std::sync::LazyLock::new(|| {
        std::env::var("PENGVIN_POOL_HEADROOM_SITES").ok().and_then(|v| range(&v)).unwrap_or(STREAMING)
    });
    if !RANGE.contains(&from) || !u32::try_from(from).is_ok_and(|from| sites::ALONE.binary_search(&from).is_ok()) {
        return asked;
    }
    let wanted = match *HEADROOM {
        Headroom::Learned => learned(count, monitor::earlier_peak(from)),
        Headroom::Times(times) => count.saturating_mul(times),
    };
    let made = bounded(count, wanted, most);
    if made <= asked {
        return asked;
    }
    let more = u64::from(made - asked) * u64::from(size);
    if GROWN.fetch_add(more, Ordering::Relaxed) + more > GROWTH_MOST_BYTES {
        GROWN.fetch_sub(more, Ordering::Relaxed);
        tracing::warn!(made_from = format_args!("+{from:#x}"), count, wanted = made, size, "title pools: no budget left for this one");
        return asked;
    }
    tracing::info!(made_from = format_args!("+{from:#x}"), count, made, size, "title pools: one is made larger");
    made
}

fn scale(name: &str) -> u32 {
    let first = std::env::var("PENGVIN_POOL_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(1u32);
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(first).max(1)
}

/// Whether the second pool's count is asked larger than shipped (then [`install_count`] goes in).
pub(crate) fn count_scaled() -> bool {
    scale("PENGVIN_POOL2_SCALE") > 1
}

/// # Safety
/// The title at `base` is mapped, its bytes at `COUNT` are `COUNT_BYTES`, and no title thread runs yet.
pub(crate) unsafe fn install_count(base: usize) -> Result<(), pengvin_loader::detour::DetourError> {
    // SAFETY: the caller's promise; one whole instruction with its PC-relative field at 3.
    unsafe { pengvin_loader::detour::detour(base + COUNT, &COUNT_BYTES, &[3], count as *const () as usize, &COUNT_ORIGINAL) }
}

extern "win64" fn count() -> u32 {
    // SAFETY: the function as it was, stored by the detour before it went in; it takes nothing.
    let original: extern "win64" fn() -> u32 = unsafe { std::mem::transmute(COUNT_ORIGINAL.load(Ordering::Acquire)) };
    let shipped = original();
    let made = shipped.saturating_mul(scale("PENGVIN_POOL2_SCALE")).min(COUNT_MOST.max(shipped));
    static CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let call = CALLS.fetch_add(1, Ordering::Relaxed);
    if call < 8 {
        tracing::info!(
            call,
            count = shipped,
            made,
            "title pool: the second streaming pool's count (hash 0x76bc4f20; full, it aborts the title at +0x2677612)"
        );
    }
    made
}

/// A third pool, of 32-byte objects (size hash 0x1da93c0), made at start by the generic pool init
/// `+0x1895e90(pool, count, 32)` from +0x5aba57f and kept at +0x999ea68; its allocator (+0x20aa180) breaks
/// (`int3` at +0x20aa240) when its free list is empty (0xfffffe). It ran out after 40 minutes of
/// play with the first two pools doubled (2026-12-17 12:29). The init has 370 callers: only this one's
/// count is scaled, by `PENGVIN_POOL3_SCALE` (default: `PENGVIN_POOL_SCALE`).
pub(crate) const INIT3: usize = 0x189_5e90;
/// `push r15; push r14; push rsi; push rdi; push rbp; push rbx`: 8 bytes, no branch, nothing PC-relative.
pub(crate) const INIT3_BYTES: [u8; 8] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53];
/// Where the third pool's constructor returns to after the init.
const INIT3_FROM: usize = 0x5ab_a584;
/// Its free list index is 24 bits and 0xfffffe means empty.
const INIT3_MOST: u32 = 0xff_fffd;
/// A fifth pool, of 80-byte objects (count from the config hash 0xf051b959), made by the same init from
/// +0x5aba4ff and kept at +0x99f77f8; its allocator (+0x3d63e0, from +0x52499a2 on the streaming path
/// +0x5248abb) breaks (`int3` at +0x3d6496) when its 24-bit free list is empty (0xfffffe). It ran out after
/// 23 minutes of play with pools 1-4 scaled. `PENGVIN_POOL5_SCALE`.
const INIT5_FROM: usize = 0x5ab_a504;
/// A sixth pool, of 48-byte objects (8650, config hash 0x77d0b66f), made by the same init from +0x5aba27f
/// and kept at +0x999e798; its allocator (+0x3d64a0, from the streaming path +0x52489f8) breaks (`int3` at
/// +0x3d65a2) when empty. Full (8641 of 8650 at its peak) after 44 minutes of play with pools 1-5 scaled. `PENGVIN_POOL6_SCALE` (default 1, as shipped: see the module doc).
const INIT6_FROM: usize = 0x5ab_a284;

static INIT3_ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// # Safety
/// The title at `base` is mapped, its bytes at `INIT3` are `INIT3_BYTES`, and no title thread runs yet.
pub(crate) unsafe fn install_third(base: usize) -> Result<(), pengvin_loader::detour::DetourError> {
    BASE.store(base, Ordering::Relaxed);
    // SAFETY: the caller's promise; INIT3_BYTES are whole instructions, no branch, nothing PC-relative.
    unsafe { pengvin_loader::detour::detour(base + INIT3, &INIT3_BYTES, &[], entry3 as *const () as usize, &INIT3_ORIGINAL) }
}

/// As [`entry`]: the return address as a fifth argument, the first four kept.
#[unsafe(naked)]
extern "win64" fn entry3() {
    core::arch::naked_asm!(
        "mov rax, [rsp]",
        "sub rsp, 0x38",
        "mov [rsp + 0x20], rax",
        "call {f}",
        "add rsp, 0x38",
        "ret",
        f = sym init3,
    )
}

extern "win64" fn init3(pool: usize, count: u32, size: u32, fourth: usize, from: usize) -> u64 {
    let mut asked = count;
    if from == BASE.load(Ordering::Relaxed) + INIT3_FROM && size == 0x20 {
        asked = count.saturating_mul(scale("PENGVIN_POOL3_SCALE")).min(INIT3_MOST.max(count));
        tracing::info!(
            pool = format_args!("{pool:#x}"),
            count,
            made = asked,
            "title pool: the third streaming pool (hash 0x1da93c0, 32-byte objects; full, it aborts the title at +0x20aa240)"
        );
    } else if from == BASE.load(Ordering::Relaxed) + INIT5_FROM && size == 0x50 {
        asked = count.saturating_mul(scale("PENGVIN_POOL5_SCALE")).min(INIT3_MOST.max(count));
        tracing::info!(
            pool = format_args!("{pool:#x}"),
            count,
            made = asked,
            "title pool: the fifth streaming pool (hash 0xf051b959, 80-byte objects; full, it aborts the title at +0x3d6496)"
        );
    } else if from == BASE.load(Ordering::Relaxed) + INIT6_FROM && size == 0x30 {
        let times = std::env::var("PENGVIN_POOL6_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(1u32).max(1);
        asked = count.saturating_mul(times).min(INIT3_MOST.max(count));
        tracing::info!(
            pool = format_args!("{pool:#x}"),
            count,
            made = asked,
            "title pool: the sixth streaming pool (hash 0x77d0b66f, 48-byte objects; full, it aborts the title at +0x3d65a2)"
        );
    }
    let from = from.wrapping_sub(BASE.load(Ordering::Relaxed));
    let asked = roomier(from, size, count, asked, INIT3_MOST);
    // SAFETY: the function as it was, stored by the detour before it went in; same signature.
    let original: extern "win64" fn(usize, u32, u32, usize) -> u64 =
        unsafe { std::mem::transmute(INIT3_ORIGINAL.load(Ordering::Acquire)) };
    let out = original(pool, asked, size, fourth);
    monitor::made(pool, from, size, count, asked);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_keeps_to_the_bounds() {
        assert_eq!(bounded(1200, 4800, INIT3_MOST), 4800);
        assert_eq!(bounded(1200, 9600, INIT3_MOST), 4800);
        assert_eq!(bounded(1200, 600, INIT3_MOST), 1200);
        assert_eq!(bounded(5, 20, MOST), 5);
        assert_eq!(bounded(55_000, 110_000, MOST), 0xfffd);
        assert_eq!(bounded(70_000, 280_000, MOST), MOST);
    }

    #[test]
    fn only_a_pool_once_more_than_half_full_grows() {
        assert_eq!(learned(1000, 0), 1000);
        assert_eq!(learned(1000, 500), 1000);
        assert_eq!(learned(1000, 900), 1800);
    }

    #[test]
    fn a_range_of_sites_reads() {
        assert_eq!(range("5ab9000-5abc000"), Some(STREAMING));
        assert_eq!(range("5ab9000"), None);
    }

    #[test]
    fn the_sites_are_sorted() {
        assert!(sites::ALONE.is_sorted());
        assert!(sites::ALONE.binary_search(&(INIT5_FROM as u32)).is_ok());
        assert!(sites::ALONE.binary_search(&(INIT6_FROM as u32)).is_ok());
    }
}
