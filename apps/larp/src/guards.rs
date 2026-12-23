// SPDX-License-Identifier: GPL-3.0-or-later
//! Guards against crashes of the title itself on build 1.0.2.1. A fourth, ours
//! (a deleting destructor given an object its pool never handed out), and three from
//! lobomfz/VIctory-xmem (a6138ef7, bbe47f93, a60b8e80): an early constant buffer
//! upload before its ring pool exists, a null interior bounds pointer in a pool
//! scan (teleports), and eight load workers racing over one pool.
//! Each one checks the title's bytes before touching them.

use std::cell::UnsafeCell;
use std::sync::Once;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use windows_sys::Win32::System::Threading::{
    CRITICAL_SECTION, EnterCriticalSection, InitializeCriticalSectionAndSpinCount, LeaveCriticalSection,
    TryEnterCriticalSection,
};

const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

struct Function {
    rva: usize,
    entry: &'static [u8],
    rip_relative: &'static [usize],
}

struct GlobalCbufUpload {
    upload: Function,
    ring1_base: usize,
    ring1_state: usize,
}

struct CallSite {
    rva: usize,
    bytes: [u8; 5],
}

struct InteriorPoolAabb {
    call: CallSite,
    context_rva: usize,
    context_bytes: &'static [u8],
    callee_rva: usize,
    callee_bytes: &'static [u8],
    aabb_offset: usize,
}

static CBUF_SPEC: GlobalCbufUpload = GlobalCbufUpload {
        // push r14; push rsi; push rdi; push rbp; push rbx; sub rsp, 0x70.
        upload: Function {
            rva: 0x4E3_10F0,
            entry: &[0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x70],
            rip_relative: &[],
        },
        ring1_base: 0x77A_E318,
        ring1_state: 0x77A_E348,
    };

static INTERIOR_SPEC: InteriorPoolAabb = InteriorPoolAabb {
        call: CallSite {
            rva: 0x50E_7329,
            bytes: [0xE8, 0xE2, 0x02, 0x00, 0x00],
        },
        context_rva: 0x50E_7321,
        context_bytes: &[
            0x4A, 0x8B, 0x8C, 0x2B, 0x88, 0x01, 0x00, 0x00, 0xE8, 0xE2, 0x02, 0x00, 0x00, 0xC5,
            0xF8, 0x28, 0x08, 0xC5, 0xF8, 0x28, 0x50, 0x10, 0xC5, 0xF0, 0xC2, 0xC2, 0x02, 0xC5,
            0xF8, 0x50, 0xC0, 0xF6, 0xD0, 0xA8, 0x07, 0x0F, 0x85, 0x9C, 0x00, 0x00, 0x00,
        ],
        callee_rva: 0x50E_7610,
        callee_bytes: &[0x48, 0x8D, 0x41, 0x70, 0xC3],
        aabb_offset: 0x70,
    };

static FW_POOL_SPEC: Function = Function {
        rva: 0x524_7960,
        entry: &[
            0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83,
            0xEC, 0x48,
        ],
        rip_relative: &[],
    };

/// Installs the guards where the executable is the build they were written for
/// (LX_NO_TITLE_GUARDS=1 leaves the title as it is).
pub fn install(blake3_hex: &str, base: usize, image_size: usize) {
    if !blake3_hex.eq_ignore_ascii_case(BUILD) || std::env::var("LX_NO_TITLE_GUARDS").is_ok_and(|v| v == "1") {
        return;
    }
    global_cbuf_upload(base);
    interior_pool_aabb(base, image_size);
    fw_pool_guard(base, image_size);
    pool_destructor_guard(base, image_size);
    stub_caller_guard(base, image_size);
    crate::statlog::install(base, image_size);
}

static GLOBAL_CBUF_UPLOAD: AtomicUsize = AtomicUsize::new(0);
static GLOBAL_CBUF_RING1: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static GLOBAL_CBUF_RING1_READY: AtomicBool = AtomicBool::new(false);
static GLOBAL_CBUF_RING1_SKIPPED: AtomicU64 = AtomicU64::new(0);

/// Returns `true` when `global_cbuf_upload(ctx, table, buf)` (`0x144e310f0`)
/// would allocate `0x7fc` bytes from ring buffer pool 1 (`table != 0 && buf == 0`)
/// before startup task `0x3e459916` (`0x140cc8170`) has finished initializing
/// pool 1's backing base (`0x1477ae318`) and packed `(head, tail)` state
/// (`0x1477ae348`).
#[inline]
fn should_skip_global_cbuf_upload(
    table: u64,
    buf: u64,
    ring1_base: u64,
    ring1_state: u64,
) -> bool {
    table != 0 && buf == 0 && (ring1_base == 0 || ring1_state == 0)
}

extern "system" fn global_cbuf_upload_guarded(ctx: u64, table: u64, buf: u64) -> u64 {
    // SAFETY: relocated original `global_cbuf_upload` (`0x144e310f0`).
    let original: extern "system" fn(u64, u64, u64) -> u64 =
        unsafe { std::mem::transmute(GLOBAL_CBUF_UPLOAD.load(Ordering::Acquire)) };
    // Fast path: inline (`table == 0`) and dedicated-buffer (`buf != 0`) paths
    // never touch ring buffer pool 1; once pool 1 is initialized, it stays live
    // for the rest of the process (`0x1426784d0` only rotates non-null buffers).
    if table == 0 || buf != 0 || GLOBAL_CBUF_RING1_READY.load(Ordering::Acquire) {
        return original(ctx, table, buf);
    }
    let base_addr = GLOBAL_CBUF_RING1[0].load(Ordering::Relaxed);
    let state_addr = GLOBAL_CBUF_RING1[1].load(Ordering::Relaxed);
    // SAFETY: verified retail 1.0.2.1 8-byte-aligned globals in mapped image.
    // `0x140cc8170` writes `ring1_state` (`0x140cc8570`) before `ring1_base`
    // (`0x140cc8616`), so reading `ring1_base` before an Acquire fence ensures
    // pool 1 is completely initialized before latching `GLOBAL_CBUF_RING1_READY`.
    let ring1_base = unsafe { (base_addr as *const u64).read_volatile() };
    std::sync::atomic::fence(Ordering::Acquire);
    let ring1_state = unsafe { (state_addr as *const u64).read_volatile() };
    if should_skip_global_cbuf_upload(table, buf, ring1_base, ring1_state) {
        let skipped = GLOBAL_CBUF_RING1_SKIPPED.fetch_add(1, Ordering::Relaxed) + 1;
        if skipped == 1 || skipped.is_power_of_two() {
            tracing::info!(
                skipped,
                ring1_base = format_args!("{ring1_base:#x}"),
                ring1_state = format_args!("{ring1_state:#x}"),
                "hook: skipped early global constant buffer upload before ring pool 1 init"
            );
        }
        return 0;
    }
    GLOBAL_CBUF_RING1_READY.store(true, Ordering::Release);
    original(ctx, table, buf)
}

fn global_cbuf_upload(base: usize) {
    let cbuf = &CBUF_SPEC;
    GLOBAL_CBUF_RING1[0].store(base + cbuf.ring1_base, Ordering::Relaxed);
    GLOBAL_CBUF_RING1[1].store(base + cbuf.ring1_state, Ordering::Relaxed);
    GLOBAL_CBUF_RING1_READY.store(false, Ordering::Relaxed);
    let f = &cbuf.upload;
    // SAFETY: verified build hash, image mapped at `base`, title not running yet.
    match unsafe {
        larp_loader::detour(
            base + f.rva,
            f.entry,
            f.rip_relative,
            global_cbuf_upload_guarded as *const () as usize,
            &GLOBAL_CBUF_UPLOAD,
        )
    } {
        Ok(()) => tracing::debug!(
            rva = format_args!("{:#x}", f.rva),
            "hook: global_cbuf_upload guard placed"
        ),
        Err(e) => tracing::warn!(
            rva = format_args!("{:#x}", f.rva),
            error = %e,
            "hook: global_cbuf_upload guard not placed"
        ),
    }
}

const INTERIOR_AABB_OFFSET: usize = 0x70;

/// 16-byte aligned inverted AABB (`min > max`) returned only when an allocated
/// slot in pool `0x149e58198` has a null `+0x188` pointer; `title+0x50e7337`
/// checks `vcmpleps(min, max)` and skips the slot via `jne +0x50e73e6`.
#[repr(C, align(16))]
struct EmptyAabb {
    min: [f32; 4],
    max: [f32; 4],
}

static EMPTY_AABB: EmptyAabb = EmptyAabb {
    min: [1.0, 1.0, 1.0, 0.0],
    max: [-1.0, -1.0, -1.0, 0.0],
};

static INTERIOR_AABB_NULL_SKIPPED: AtomicU64 = AtomicU64::new(0);

#[cold]
#[inline(never)]
fn interior_aabb_null_fallback() -> usize {
    let skipped = INTERIOR_AABB_NULL_SKIPPED.fetch_add(1, Ordering::Relaxed) + 1;
    if skipped == 1 || skipped.is_power_of_two() {
        tracing::info!(
            skipped,
            "hook: skipped null interior bounds pointer during pool scan (title+0x50e7329)"
        );
    }
    (&raw const EMPTY_AABB) as usize
}

extern "system" fn interior_aabb_guarded(obj: usize) -> usize {
    if obj != 0 {
        return obj + INTERIOR_AABB_OFFSET;
    }
    interior_aabb_null_fallback()
}

fn interior_pool_aabb(base: usize, image_size: usize) {
    let spec = &INTERIOR_SPEC;
    if spec.aabb_offset != INTERIOR_AABB_OFFSET {
        tracing::warn!(
            expected = INTERIOR_AABB_OFFSET,
            got = spec.aabb_offset,
            "hook: interior pool AABB offset mismatch; skipped"
        );
        return;
    }
    let in_image = |rva: usize, len: usize| {
        rva.checked_add(len).is_some_and(|end| end <= image_size)
    };
    if !in_image(spec.context_rva, spec.context_bytes.len())
        || !in_image(spec.callee_rva, spec.callee_bytes.len())
        || !in_image(spec.call.rva, spec.call.bytes.len())
    {
        tracing::warn!(
            rva = format_args!("{:#x}", spec.call.rva),
            image_size = format_args!("{image_size:#x}"),
            "hook: interior pool AABB null guard not placed: RVA outside image"
        );
        return;
    }
    // SAFETY: `base..base + image_size` is the mapped title image; bounds verified above.
    let (context_ok, callee_ok) = unsafe {
        (
            std::slice::from_raw_parts(
                (base + spec.context_rva) as *const u8,
                spec.context_bytes.len(),
            ) == spec.context_bytes,
            std::slice::from_raw_parts(
                (base + spec.callee_rva) as *const u8,
                spec.callee_bytes.len(),
            ) == spec.callee_bytes,
        )
    };
    if !context_ok || !callee_ok {
        tracing::warn!(
            rva = format_args!("{:#x}", spec.call.rva),
            context_ok,
            callee_ok,
            "hook: interior pool AABB null guard bytes differ; skipped"
        );
        return;
    }
    // SAFETY: verified direct 5-byte `call rel32` site in mapped image; title not running yet.
    match unsafe {
        larp_loader::call_site(
            base + spec.call.rva,
            &spec.call.bytes,
            interior_aabb_guarded as *const () as usize,
        )
    } {
        Ok(()) => tracing::info!(
            site = format_args!("{:#x}", spec.call.rva),
            "hook: interior pool AABB null guard placed"
        ),
        Err(e) => tracing::warn!(
            rva = format_args!("{:#x}", spec.call.rva),
            error = %e,
            "hook: interior pool AABB null guard not placed"
        ),
    }
}

struct WinCriticalSection(UnsafeCell<CRITICAL_SECTION>);

// SAFETY: `CRITICAL_SECTION` is explicitly designed for concurrent access from
// any thread once initialized in-place at a fixed static address.
unsafe impl Send for WinCriticalSection {}
unsafe impl Sync for WinCriticalSection {}

// SAFETY: zero-initialized in `.bss`; initialized in-place via `FWPOOL_CS_INIT`
// before first use, never moved after `InitializeCriticalSectionAndSpinCount`.
static FWPOOL_CS: WinCriticalSection =
    WinCriticalSection(UnsafeCell::new(unsafe { std::mem::zeroed() }));
static FWPOOL_CS_INIT: Once = Once::new();
static FWPOOL_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static FWPOOL_CALLS: AtomicU64 = AtomicU64::new(0);
static FWPOOL_WAITS: AtomicU64 = AtomicU64::new(0);

fn critical_section() -> *mut CRITICAL_SECTION {
    FWPOOL_CS_INIT.call_once(|| {
        // SAFETY: `FWPOOL_CS` sits at a fixed static address for the process
        // lifetime; spin count 4000 avoids kernel transitions on short 8-worker bursts.
        unsafe { InitializeCriticalSectionAndSpinCount(FWPOOL_CS.0.get(), 4000) };
    });
    FWPOOL_CS.0.get()
}

struct CsLeaveGuard(*mut CRITICAL_SECTION);

impl Drop for CsLeaveGuard {
    fn drop(&mut self) {
        // SAFETY: matches the critical-section acquisition on the current thread.
        unsafe { LeaveCriticalSection(self.0) };
    }
}

/// Win64 ABI detour for `title+0x5247960` (`ecx = slot_idx`, void return, no
/// XMM args/returns). Holds the process-wide re-entrant `CRITICAL_SECTION`
/// across the original function body.
unsafe extern "C" fn guarded_fw_pool_worker(slot_idx: u32) {
    let lock = critical_section();
    // SAFETY: `lock` is initialized once before the detour is placed and stays
    // valid for the process lifetime; Win32 `CRITICAL_SECTION` is re-entrant
    // on the owning thread.
    unsafe {
        if TryEnterCriticalSection(lock) == 0 {
            FWPOOL_WAITS.fetch_add(1, Ordering::Relaxed);
            EnterCriticalSection(lock);
        }
    }
    let _leave = CsLeaveGuard(lock);
    FWPOOL_CALLS.fetch_add(1, Ordering::Relaxed);
    let orig_addr = FWPOOL_ORIGINAL.load(Ordering::Acquire);
    // SAFETY: `detour::detour` publishes the relocated trampoline with Release
    // ordering before patching `title+0x5247960`.
    let orig: unsafe extern "C" fn(u32) = unsafe { std::mem::transmute(orig_addr) };
    unsafe { orig(slot_idx) };
}


/// Detours title+0x5247960 under a re-entrant critical section, after its
/// 16-byte prologue matches.
fn fw_pool_guard(base: usize, image_size: usize) {
    let f = &FW_POOL_SPEC;
    if f.rva + f.entry.len() > image_size {
        return;
    }
    let target = base + f.rva;
    // SAFETY: inside the mapped image, checked above.
    let found = unsafe { std::slice::from_raw_parts(target as *const u8, f.entry.len()) };
    if found != f.entry {
        tracing::warn!("hook: fwPool race guard not placed: the prologue differs");
        return;
    }
    let _ = critical_section();
    // SAFETY: the verified prologue, no title thread running yet.
    match unsafe {
        larp_loader::detour(
            target,
            f.entry,
            f.rip_relative,
            guarded_fw_pool_worker as *const () as usize,
            &FWPOOL_ORIGINAL,
        )
    } {
        Ok(()) => tracing::info!("hook: fwPool load race guard placed"),
        Err(e) => tracing::warn!(error = %e, "hook: fwPool race guard not placed"),
    }
}

/// `title+0x3652d90`, a deleting destructor (`rcx` the object, `edx` bit 0: give it
/// back to its pool). Seen on 2026-12-12: `rcx` not from the pool, its index
/// 0x57e47080, and the pool's flag table read far outside itself (`+0x3652e11`).
const DTOR_RVA: usize = 0x365_2D90;
/// push r15; push r14; push r12; push rsi; push rdi; push rbx; sub rsp, 0x28.
const DTOR_ENTRY: &[u8] = &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28];
/// The pointer to the pool the destructor gives back to (`mov rcx, [rip+..]` at
/// `+0x3652de1`): base at +0, element size (u32) at +8.
const DTOR_POOL_RVA: usize = 0x9FE_EFC0;
/// The title masks an element's index with 0x1ffff.
const POOL_MOST: u64 = 0x2_0000;

static DTOR_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static DTOR_POOL: AtomicUsize = AtomicUsize::new(0);
static DTOR_SKIPPED: AtomicU64 = AtomicU64::new(0);

/// Whether `object` is an element of the pool at `base` with elements of `size` bytes.
fn pool_element(object: u64, base: u64, size: u32) -> bool {
    size != 0 && object >= base && (object - base) % u64::from(size) == 0 && (object - base) / u64::from(size) < POOL_MOST
}

unsafe extern "C" fn guarded_pool_destructor(object: usize, flags: u32) -> usize {
    // SAFETY: the relocated original, published before the detour.
    let original: unsafe extern "C" fn(usize, u32) -> usize =
        unsafe { std::mem::transmute(DTOR_ORIGINAL.load(Ordering::Acquire)) };
    let mut flags = flags;
    if flags & 1 != 0 {
        // SAFETY: a global of the mapped image; where it points to a pool, the
        // title itself reads its first two fields right after.
        let pool = unsafe { (DTOR_POOL.load(Ordering::Relaxed) as *const usize).read_volatile() };
        if pool != 0 {
            let (base, size) = unsafe { ((pool as *const u64).read_volatile(), ((pool + 8) as *const u32).read_volatile()) };
            if !pool_element(object as u64, base, size) {
                // Destroyed, not given back: a small leak instead of the crash.
                flags &= !1;
                let skipped = DTOR_SKIPPED.fetch_add(1, Ordering::Relaxed) + 1;
                if skipped == 1 || skipped.is_power_of_two() {
                    tracing::warn!(
                        skipped,
                        object = format_args!("{object:#x}"),
                        pool_base = format_args!("{base:#x}"),
                        element_size = size,
                        "hook: an object its pool never handed out was destroyed and not given back (title+0x3652d90)"
                    );
                }
            }
        }
    }
    // SAFETY: the title's own arguments, the free flag cleared at most.
    unsafe { original(object, flags) }
}

fn pool_destructor_guard(base: usize, image_size: usize) {
    if DTOR_POOL_RVA + 8 > image_size || DTOR_RVA + DTOR_ENTRY.len() > image_size {
        return;
    }
    let target = base + DTOR_RVA;
    // SAFETY: inside the mapped image, checked above.
    if unsafe { std::slice::from_raw_parts(target as *const u8, DTOR_ENTRY.len()) } != DTOR_ENTRY {
        tracing::warn!("hook: pool destructor guard not placed: the prologue differs");
        return;
    }
    DTOR_POOL.store(base + DTOR_POOL_RVA, Ordering::Relaxed);
    // SAFETY: the verified prologue, no title thread running yet.
    match unsafe {
        larp_loader::detour(target, DTOR_ENTRY, &[], guarded_pool_destructor as *const () as usize, &DTOR_ORIGINAL)
    } {
        Ok(()) => tracing::info!("hook: pool destructor guard placed"),
        Err(e) => tracing::warn!(error = %e, "hook: pool destructor guard not placed"),
    }
}

// An object already emptied reaches `title+0x50b1ff0` with a table whose slot
// +0x378 is the stub that zeroes an out parameter (`title+0x18ab70`: `mov rax, rdx;
// mov dword [rdx], 0; ret`). The caller passes no out parameter, so the store goes
// wherever rdx was left pointing (the crashes of 12/12, 13:23 and 21:42). The
// function's result is what `title+0x50b2140` returns, which it asks first: the
// guard returns that and leaves the rest of the function out.
const STUB_CALLER_RVA: usize = 0x50B_1FF0;
/// push r15; push r14; push rsi; push rdi; push rbp; push rbx; sub rsp, 0x28.
const STUB_CALLER_ENTRY: &[u8] = &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x28];
const STUB_CALLER_RESULT_RVA: usize = 0x50B_2140;
const OUT_STUB_RVA: usize = 0x18_AB70;
const STUB_SLOT: usize = 0x378;

static STUB_CALLER_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static STUB_CALLER_BASE: AtomicUsize = AtomicUsize::new(0);
static STUB_CALLER_SKIPPED: AtomicU64 = AtomicU64::new(0);

unsafe extern "system" fn guarded_stub_caller(object: usize, arg: u64) -> u64 {
    let base = STUB_CALLER_BASE.load(Ordering::Relaxed);
    // SAFETY: the object the title is about to read the table of itself.
    let slot = unsafe {
        let table = (object as *const usize).read_volatile();
        ((table + STUB_SLOT) as *const usize).read_volatile()
    };
    if slot == base + OUT_STUB_RVA {
        let skipped = STUB_CALLER_SKIPPED.fetch_add(1, Ordering::Relaxed) + 1;
        if skipped == 1 || skipped.is_power_of_two() {
            tracing::warn!(
                skipped,
                object = format_args!("{object:#x}"),
                "hook: an emptied object was asked for a result through an out-parameter stub (title+0x50b1ff0)"
            );
        }
        // SAFETY: the function the original calls first, with the same argument.
        let result: unsafe extern "system" fn(usize) -> u64 = unsafe { std::mem::transmute(base + STUB_CALLER_RESULT_RVA) };
        return unsafe { result(object) };
    }
    // SAFETY: the relocated original, published before the detour; the title's arguments.
    let original: unsafe extern "system" fn(usize, u64) -> u64 =
        unsafe { std::mem::transmute(STUB_CALLER_ORIGINAL.load(Ordering::Acquire)) };
    unsafe { original(object, arg) }
}

fn stub_caller_guard(base: usize, image_size: usize) {
    if STUB_CALLER_RVA + STUB_CALLER_ENTRY.len() > image_size || STUB_CALLER_RESULT_RVA + 16 > image_size {
        return;
    }
    let target = base + STUB_CALLER_RVA;
    // SAFETY: inside the mapped image, checked above.
    if unsafe { std::slice::from_raw_parts(target as *const u8, STUB_CALLER_ENTRY.len()) } != STUB_CALLER_ENTRY {
        tracing::warn!("hook: emptied object guard not placed: the prologue differs");
        return;
    }
    STUB_CALLER_BASE.store(base, Ordering::Relaxed);
    // SAFETY: the verified prologue, no title thread running yet.
    match unsafe {
        larp_loader::detour(target, STUB_CALLER_ENTRY, &[], guarded_stub_caller as *const () as usize, &STUB_CALLER_ORIGINAL)
    } {
        Ok(()) => tracing::info!("hook: emptied object guard placed"),
        Err(e) => tracing::warn!(error = %e, "hook: emptied object guard not placed"),
    }
}

#[test]
fn only_elements_of_the_pool_are_given_back() {
    assert!(pool_element(0x1000, 0x1000, 0x50));
    assert!(pool_element(0x1000 + 0x50 * 7, 0x1000, 0x50));
    assert!(!pool_element(0x1000 + 0x51, 0x1000, 0x50));
    assert!(!pool_element(0x0fb0, 0x1000, 0x50));
    assert!(!pool_element(0x1000 + 0x50 * 0x2_0000, 0x1000, 0x50));
    assert!(!pool_element(0x1000, 0x1000, 0));
}
