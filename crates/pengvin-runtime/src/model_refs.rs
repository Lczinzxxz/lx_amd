//! Who takes and who lets go of the title's model references (1.0.2.1), a diagnosis switch
//! (`PENGVIN_MODEL_REFS=1`).
//!
//! Every model definition (CBaseModelInfo, the 192-byte pool of size hash 0x1efc75e3) has a u16 reference count
//! in the array at `*(+0x77accc8)`, by model index (`& 0x3fffff`). `+0x4ed8230` adds one (`lock inc`),
//! `+0x4e89be0` takes one away (`lock dec`; at zero it marks the model in the bitset at `*(+0x77accd8)`). When a
//! model-type file unloads, `+0x5247960` deletes only its models whose count is zero: the rest stay in the pool.
//! Under PengVIn about 19,000 more models stay than under larp on the same flight, most with a count of one, and
//! the pool only fills. Detours on both count calls by return address and remember each model's last adder;
//! every 10 s `<state home>/model-refs/<pid>.tsv` gets the calls per site and, for the models still referenced,
//! how many each site added last.

use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering};

pub(crate) const ADD: usize = 0x4ed_8230;
/// `and ecx, 0x3fffff` (6 bytes); the only jump back lands after it.
pub(crate) const ADD_BYTES: [u8; 6] = [0x81, 0xe1, 0xff, 0xff, 0x3f, 0x00];
pub(crate) const RELEASE: usize = 0x4e8_9be0;
/// `sub rsp, 0x28; mov eax, ecx` (6 bytes); its jumps land later.
pub(crate) const RELEASE_BYTES: [u8; 6] = [0x48, 0x83, 0xec, 0x28, 0x89, 0xc8];
const ARRAY: usize = 0x77a_ccc8;

const SITES: usize = 128;
const MODELS: usize = 1 << 22;

struct Table {
    at: [AtomicUsize; SITES],
    calls: [AtomicU64; SITES],
}

impl Table {
    const fn new() -> Self {
        Self { at: [const { AtomicUsize::new(0) }; SITES], calls: [const { AtomicU64::new(0) }; SITES] }
    }

    /// The slot of return address `from` (1-based), counted once more; 0 when the table is full.
    fn count(&self, from: usize) -> u8 {
        let mut i = (from.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 57) % SITES;
        for _ in 0..SITES {
            let at = self.at[i].load(Ordering::Relaxed);
            if at == from
                || (at == 0
                    && match self.at[i].compare_exchange(0, from, Ordering::Relaxed, Ordering::Relaxed) {
                        Ok(_) => true,
                        Err(now) => now == from,
                    })
            {
                self.calls[i].fetch_add(1, Ordering::Relaxed);
                return (i + 1) as u8;
            }
            i = (i + 1) % SITES;
        }
        0
    }
}

static ADDS: Table = Table::new();
static RELEASES: Table = Table::new();
static LAST_ADDER: [AtomicU8; MODELS] = [const { AtomicU8::new(0) }; MODELS];
static ADD_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static RELEASE_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static BASE: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn wanted() -> bool {
    std::env::var("PENGVIN_MODEL_REFS").is_ok_and(|v| v == "1")
}

/// # Safety
/// The title at `base` is mapped, its bytes at `ADD` and `RELEASE` are `ADD_BYTES` and `RELEASE_BYTES`, and no
/// title thread runs yet.
pub(crate) unsafe fn install(base: usize) -> Result<(), pengvin_loader::detour::DetourError> {
    BASE.store(base, Ordering::Relaxed);
    // SAFETY: the caller's promise; whole instructions, no branch, nothing PC-relative.
    unsafe {
        pengvin_loader::detour::detour(base + ADD, &ADD_BYTES, &[], add_entry as *const () as usize, &ADD_ORIGINAL)?;
        pengvin_loader::detour::detour(base + RELEASE, &RELEASE_BYTES, &[], release_entry as *const () as usize, &RELEASE_ORIGINAL)?;
        pengvin_loader::detour::detour(base + REMOVE, &REMOVE_BYTES, &[], remove_entry as *const () as usize, &REMOVE_ORIGINAL)?;
        pengvin_loader::detour::detour(base + PASS, &PASS_BYTES, &[], pass_entry as *const () as usize, &PASS_ORIGINAL)?;
        pengvin_loader::detour::detour(base + PLACE, &PLACE_BYTES, &[], place_hook as *const () as usize, &PLACE_ORIGINAL)?;
        pengvin_loader::detour::detour(base + EXEC, &EXEC_BYTES, &[], exec_hook as *const () as usize, &EXEC_ORIGINAL)?;
        pengvin_loader::detour::detour(base + UNREQ, &UNREQ_BYTES, &[], unreq_hook as *const () as usize, &UNREQ_ORIGINAL)?;
        pengvin_loader::detour::detour(base + MERGE, &MERGE_BYTES, &[], merge_hook as *const () as usize, &MERGE_ORIGINAL)?;
    }
    {
        let force = std::env::var("PENGVIN_STARVE_TEST").is_ok_and(|v| v == "1");
        let _ = std::thread::Builder::new().name("starved watch".into()).spawn(move || watch_starved(base, force));
    }
    if let Err(e) = std::thread::Builder::new().name("pengvin model refs".into()).spawn(report) {
        tracing::warn!(%e, "model refs: no report thread");
    }
    tracing::info!("model refs: AddRef +0x4ed8230 and Release +0x4e89be0 are counted (PENGVIN_MODEL_REFS)");
    Ok(())
}

/// Counts, then goes on to the function as it was with ecx as it came.
#[unsafe(naked)]
extern "win64" fn add_entry() {
    core::arch::naked_asm!(
        "mov rdx, [rsp]",
        "push rcx",
        "sub rsp, 0x20",
        "call {f}",
        "add rsp, 0x20",
        "pop rcx",
        "jmp qword ptr [rip + {o}]",
        f = sym added,
        o = sym ADD_ORIGINAL,
    )
}

#[unsafe(naked)]
extern "win64" fn release_entry() {
    core::arch::naked_asm!(
        "mov rdx, [rsp]",
        "push rcx",
        "sub rsp, 0x20",
        "call {f}",
        "add rsp, 0x20",
        "pop rcx",
        "jmp qword ptr [rip + {o}]",
        f = sym released,
        o = sym RELEASE_ORIGINAL,
    )
}

extern "win64" fn added(index: u32, from: usize) {
    let slot = ADDS.count(from);
    let index = (index & 0x3f_ffff) as usize;
    if index != 0x3f_ffff {
        LAST_ADDER[index].store(slot, Ordering::Relaxed);
    }
}

extern "win64" fn released(_index: u32, from: usize) {
    RELEASES.count(from);
}

fn report() {
    let dir = pengvin_core::paths::state_home().join("model-refs");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("{}.tsv", std::process::id()));
    let start = std::time::Instant::now();
    loop {
        std::thread::sleep(std::time::Duration::from_secs(10));
        let base = BASE.load(Ordering::Relaxed);
        let second = start.elapsed().as_secs();
        let mut out = String::new();
        let mut held = [0u64; SITES + 1];
        let mut refs = [0u64; SITES + 1];
        // +0x77accc0 capacity, +0x77accc4 count (u32), +0x77accc8 the array.
        let mut head = [0u8; 16];
        if pengvin_linux::mem::read(base + ARRAY - 8, &mut head).is_ok() {
            let len = u32::from_le_bytes(head[0..4].try_into().expect("four")).max(u32::from_le_bytes(head[4..8].try_into().expect("four")));
            let array = usize::from_le_bytes(head[8..16].try_into().expect("eight"));
            let mut counts = vec![0u8; (len as usize).min(MODELS) * 2];
            if array != 0 && pengvin_linux::mem::read(array, &mut counts).is_ok() {
                for (i, c) in counts.chunks_exact(2).enumerate() {
                    let n = u16::from_le_bytes([c[0], c[1]]);
                    if n != 0 && n < 0x8000 {
                        let s = LAST_ADDER[i].load(Ordering::Relaxed) as usize;
                        held[s] += 1;
                        refs[s] += u64::from(n);
                    }
                }
            }
        }
        for (kind, table) in [("add", &ADDS), ("release", &RELEASES)] {
            for i in 0..SITES {
                let at = table.at[i].load(Ordering::Relaxed);
                if at != 0 {
                    let calls = table.calls[i].load(Ordering::Relaxed);
                    let (h, r) = if kind == "add" { (held[i + 1], refs[i + 1]) } else { (0, 0) };
                    out += &format!("{second}\t{kind}\t+{:#x}\t{calls}\t{h}\t{r}\n", at.wrapping_sub(base));
                }
            }
        }
        // The last adder by model index, one byte each (1-based slots of the add rows' order in `ADDS`).
        let last: Vec<u8> = LAST_ADDER.iter().map(|a| a.load(Ordering::Relaxed)).collect();
        let _ = std::fs::write(dir.join(format!("{}.last", std::process::id())), &last);
        let slots: String = (0..SITES)
            .map(|i| format!("{}\t+{:#x}\n", i + 1, ADDS.at[i].load(Ordering::Relaxed).wrapping_sub(base)))
            .collect();
        let _ = std::fs::write(dir.join(format!("{}.slots", std::process::id())), slots);
        let _ = std::fs::write(dir.join(format!("{}.chains", std::process::id())), chains());
        let _ = std::fs::write(dir.join(format!("{}.passes", std::process::id())), passes());
        let _ = std::fs::write(dir.join(format!("{}.places", std::process::id())), places());
        let _ = std::fs::write(dir.join(format!("{}.deltas", std::process::id())), deltas());
        let _ = std::fs::write(dir.join(format!("{}.unreq", std::process::id())), unreqs());
        let _ = std::fs::write(dir.join(format!("{}.execs", std::process::id())), execs());
        let _ = std::fs::write(dir.join(format!("{}.slots_dump", std::process::id())), slots_dump());
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(format!("{}.globals", std::process::id())))
            .and_then(|mut f| std::io::Write::write_all(&mut f, globals(second).as_bytes()));
        out += &format!(
            "{second}\tstarved\t{}\t{}\t{}\t0\n",
            STARVED_SAMPLES.load(Ordering::Relaxed),
            STARVED_SEEN.load(Ordering::Relaxed),
            STARVED_RISES.load(Ordering::Relaxed)
        );
        out += &format!("{second}\tadd\tnone\t0\t{}\t{}\n", held[0], refs[0]);
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut f| std::io::Write::write_all(&mut f, out.as_bytes()));
    }
}

/// MapTypesStore's remove (vtable 0x1461ceea0 slot 9): releases the model references a model-type file took.
const REMOVE: usize = 0x4e8_9b80;
/// `push rsi; push rdi; push rbx; sub rsp, 0x20` (7 bytes).
const REMOVE_BYTES: [u8; 7] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20];
static REMOVE_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
const CHAINS: usize = 256;
const DEPTH: usize = 6;
static CHAIN_AT: [[AtomicUsize; DEPTH]; CHAINS] = [const { [const { AtomicUsize::new(0) }; DEPTH] }; CHAINS];
static CHAIN_CALLS: [AtomicU64; CHAINS] = [const { AtomicU64::new(0) }; CHAINS];
static CHAIN_KEY: [AtomicU64; CHAINS] = [const { AtomicU64::new(0) }; CHAINS];

/// Keeps the four argument registers, hands the address of the return address to [`removed`].
#[unsafe(naked)]
extern "win64" fn remove_entry() {
    core::arch::naked_asm!(
        "push rcx",
        "push rdx",
        "push r8",
        "push r9",
        "lea rcx, [rsp + 0x20]",
        "sub rsp, 0x28",
        "call {f}",
        "add rsp, 0x28",
        "pop r9",
        "pop r8",
        "pop rdx",
        "pop rcx",
        "jmp qword ptr [rip + {o}]",
        f = sym removed,
        o = sym REMOVE_ORIGINAL,
    )
}

/// Return addresses on the stack: values inside the title's code that follow a call instruction.
extern "win64" fn removed(stack: *const usize, object: usize) {
    object_removed(object);
    let base = BASE.load(Ordering::Relaxed);
    let (lo, hi) = (base + 0x1000, base + 0x5f4_0000);
    let mut chain = [0usize; DEPTH];
    let mut n = 0;
    for i in 0..256 {
        if n == DEPTH {
            break;
        }
        // SAFETY: our own thread's stack, 2 KiB above the hook's frame (title stacks are far larger).
        let v = unsafe { stack.add(i).read() };
        if v < lo + 8 || v >= hi {
            continue;
        }
        // SAFETY: inside the title's mapped code.
        let b = |k: usize| unsafe { ((v - k) as *const u8).read() };
        let call = b(5) == 0xe8
            || (b(2) == 0xff && (b(1) >> 3) & 7 == 2)
            || (b(3) == 0xff && (b(2) >> 3) & 7 == 2)
            || (b(6) == 0xff && (b(5) >> 3) & 7 == 2)
            || (b(7) == 0xff && (b(6) >> 3) & 7 == 2);
        if call {
            chain[n] = v - base;
            n += 1;
        }
    }
    let key = chain.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &a| (h ^ a as u64).wrapping_mul(0x100_0000_01b3)) | 1;
    let mut i = (key >> 56) as usize % CHAINS;
    for _ in 0..CHAINS {
        let k = CHAIN_KEY[i].load(Ordering::Relaxed);
        if k == key {
            CHAIN_CALLS[i].fetch_add(1, Ordering::Relaxed);
            return;
        }
        if k == 0 && CHAIN_KEY[i].compare_exchange(0, key, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
            for (d, &a) in chain.iter().enumerate() {
                CHAIN_AT[i][d].store(a, Ordering::Relaxed);
            }
            CHAIN_CALLS[i].fetch_add(1, Ordering::Relaxed);
            return;
        }
        i = (i + 1) % CHAINS;
    }
}

fn chains() -> String {
    let mut out = String::new();
    for i in 0..CHAINS {
        let calls = CHAIN_CALLS[i].load(Ordering::Relaxed);
        if calls != 0 {
            let at: Vec<String> = CHAIN_AT[i].iter().map(|a| format!("+{:#x}", a.load(Ordering::Relaxed))).collect();
            out += &format!("{calls}\t{}\n", at.join(" "));
        }
    }
    out
}

/// The title's `g_mem_stream_starved` (a byte the streaming update reads each frame: set, it evicts every
/// unrequired object; the title clears it).
const STARVED: usize = 0x98d_26d0;
static STARVED_SEEN: AtomicU64 = AtomicU64::new(0);
static STARVED_RISES: AtomicU64 = AtomicU64::new(0);
static STARVED_SAMPLES: AtomicU64 = AtomicU64::new(0);

/// Samples the flag every millisecond; with `force`, sets it at each sample it finds clear (a test).
fn watch_starved(base: usize, force: bool) {
    let at = (base + STARVED) as *mut u8;
    let mut was = false;
    loop {
        std::thread::sleep(std::time::Duration::from_millis(1));
        // SAFETY: a byte of the title's .data, mapped for the process's life (a racy flag, as the title's own).
        let set = unsafe { at.read_volatile() } != 0;
        STARVED_SAMPLES.fetch_add(1, Ordering::Relaxed);
        if set {
            STARVED_SEEN.fetch_add(1, Ordering::Relaxed);
            if !was {
                STARVED_RISES.fetch_add(1, Ordering::Relaxed);
            }
        } else if force {
            // SAFETY: as above.
            unsafe { at.write_volatile(1) };
        }
        was = set;
    }
}

/// The streaming engine's removal pass `fn(engine, phase)`: removes what was queued for `phase` (0..17).
const PASS: usize = 0x9d_94a0;
/// `push r15; push r14; push r13; push r12` (8 bytes).
const PASS_BYTES: [u8; 8] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54];
static PASS_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static PASS_CALLS: [AtomicU64; 32] = [const { AtomicU64::new(0) }; 32];
static PASS_QUEUED: [AtomicU64; 32] = [const { AtomicU64::new(0) }; 32];
static PASS_FROM: Table = Table::new();

#[unsafe(naked)]
extern "win64" fn pass_entry() {
    core::arch::naked_asm!(
        "push rcx",
        "push rdx",
        "push r8",
        "push r9",
        "mov r8, [rsp + 0x20]",
        "sub rsp, 0x28",
        "call {f}",
        "add rsp, 0x28",
        "pop r9",
        "pop r8",
        "pop rdx",
        "pop rcx",
        "jmp qword ptr [rip + {o}]",
        f = sym passed,
        o = sym PASS_ORIGINAL,
    )
}

/// Counts the pass by phase and caller, and the requests waiting in its queue (`engine + 0x167b0 + 8 * phase`,
/// a list linked at +0x80).
extern "win64" fn passed(engine: usize, phase: u32, from: usize) {
    let p = (phase as usize) & 31;
    PASS_CALLS[p].fetch_add(1, Ordering::Relaxed);
    PASS_FROM.count(from);
    let mut n = 0u64;
    // SAFETY: the title's engine object and its queue's nodes, read racily for a count (diagnosis only).
    let mut at = unsafe { ((engine + 0x167b0 + 8 * p) as *const usize).read_volatile() };
    while at != 0 && n < 100_000 {
        n += 1;
        at = unsafe { ((at + 0x80) as *const usize).read_volatile() };
    }
    PASS_QUEUED[p].fetch_add(n, Ordering::Relaxed);
}

fn passes() -> String {
    let base = BASE.load(Ordering::Relaxed);
    let mut out = String::new();
    for p in 0..32 {
        let c = PASS_CALLS[p].load(Ordering::Relaxed);
        if c != 0 {
            out += &format!("phase\t{p}\t{c}\t{}\n", PASS_QUEUED[p].load(Ordering::Relaxed));
        }
    }
    for i in 0..SITES {
        let at = PASS_FROM.at[i].load(Ordering::Relaxed);
        if at != 0 {
            out += &format!("from\t+{:#x}\t{}\n", at.wrapping_sub(base), PASS_FROM.calls[i].load(Ordering::Relaxed));
        }
    }
    out
}

/// MapTypesStore's place `fn(store, index)`: builds the file's object (0xa0 bytes) into the index's slot
/// (`+0x4da24a0(store_pool, index)`, the slot's first word) and takes a reference on each of its models.
const PLACE: usize = 0x4ed_7ea0;
const PLACE_BYTES: [u8; 8] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54];
static PLACE_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
/// The slot lookup the place makes first: `fn(&store_pool, index) -> *mut slot`.
const SLOT_OF: usize = 0x4da_24a0;
const STORE_POOL: usize = 0x7c2_1ac8;

struct Places {
    /// Live objects by the object's address: their index.
    live: std::collections::HashMap<usize, u32>,
    /// Live objects per index.
    per_index: std::collections::HashMap<u32, u32>,
    placed: u64,
    removed: u64,
    removed_unknown: u64,
    /// Places into an index whose last object was never removed.
    again: u64,
    /// Places whose slot already held an object (the old one overwritten).
    overwrote: u64,
    /// Places and removes by index since the start.
    history: std::collections::BTreeMap<u32, (u32, u32)>,
}

static PLACES: std::sync::Mutex<Option<Places>> = std::sync::Mutex::new(None);

extern "win64" fn place_hook(store: usize, index: u32) -> u64 {
    let base = BASE.load(Ordering::Relaxed);
    // SAFETY: the title's slot lookup, as the place itself calls it first, on the title's thread.
    let slot_of: extern "win64" fn(usize, u32) -> *const usize = unsafe { std::mem::transmute(base + SLOT_OF) };
    let slot = slot_of(base + STORE_POOL, index);
    // SAFETY: the slot the title returned.
    let before = if slot.is_null() { 0 } else { unsafe { slot.read_volatile() } };
    let original: extern "win64" fn(usize, u32) -> u64 = unsafe { std::mem::transmute(PLACE_ORIGINAL.load(Ordering::Acquire)) };
    let out = original(store, index);
    let after = if slot.is_null() { 0 } else { unsafe { slot.read_volatile() } };
    let mut guard = PLACES.lock().unwrap_or_else(|p| p.into_inner());
    let p = guard.get_or_insert_with(|| Places {
        live: Default::default(),
        per_index: Default::default(),
        placed: 0,
        removed: 0,
        removed_unknown: 0,
        again: 0,
        overwrote: 0,
        history: Default::default(),
    });
    p.history.entry(index).or_default().0 += 1;
    p.placed += 1;
    if before != 0 {
        p.overwrote += 1;
    }
    let n = p.per_index.entry(index).or_insert(0);
    if *n > 0 {
        p.again += 1;
    }
    *n += 1;
    if after != 0 {
        p.live.insert(after, index);
    }
    out
}

/// From the remove's hook: `object` is the file's object being let go.
fn object_removed(object: usize) {
    let mut guard = PLACES.lock().unwrap_or_else(|p| p.into_inner());
    let Some(p) = guard.as_mut() else { return };
    p.removed += 1;
    match p.live.remove(&object) {
        Some(index) => {
            p.history.entry(index).or_default().1 += 1;
            if let Some(n) = p.per_index.get_mut(&index) {
                *n = n.saturating_sub(1);
            }
        }
        None => p.removed_unknown += 1,
    }
}

fn places() -> String {
    let guard = PLACES.lock().unwrap_or_else(|p| p.into_inner());
    let Some(p) = guard.as_ref() else { return String::new() };
    let indices = p.per_index.values().filter(|&&n| n > 0).count();
    let doubled = p.per_index.values().filter(|&&n| n > 1).count();
    format!(
        "placed\t{}\nremoved\t{}\nremoved_unknown\t{}\nlive_objects\t{}\nlive_indices\t{indices}\nindices_doubled\t{doubled}\nplaced_again_unremoved\t{}\noverwrote_slot\t{}\n",
        p.placed, p.removed, p.removed_unknown, p.live.len(), p.again, p.overwrote
    )
}

/// Two stretches of the title's streaming memory globals, as 64-bit words, appended every 10 s (diagnosis).
const GLOBALS: [(usize, usize); 2] = [(0x98d_2680, 0x180), (0x9c3_e040, 0x100)];

fn globals(second: u64) -> String {
    let base = BASE.load(Ordering::Relaxed);
    let mut out = String::new();
    // The streaming engine (`*(+0x764b240)`): its words at +0x16700 (the frame's request filter and its normal
    // value), and the flags `9da980` reads beside the starved one.
    // SAFETY: the title's .data and its engine object, mapped while the title runs (racy reads).
    let engine = unsafe { ((base + 0x764_b240) as *const usize).read_volatile() };
    if engine != 0 {
        let v = unsafe { ((engine + 0x16700) as *const u64).read_volatile() };
        out += &format!("{second}\tengine+0x16700\t{v:#x}\n");
    }
    for at in [0xab7_31e0usize, 0x6dd_7c48] {
        let v = unsafe { ((base + at) as *const u64).read_volatile() };
        out += &format!("{second}\t+{at:#x}\t{v:#x}\n");
    }
    for (at, len) in GLOBALS {
        for o in (0..len).step_by(8) {
            // SAFETY: the title's .data, mapped for the process's life (racy reads of counters).
            let v = unsafe { ((base + at + o) as *const u64).read_volatile() };
            out += &format!("{second}\t+{:#x}\t{v:#x}\n", at + o);
        }
    }
    out
}

/// Every MapTypesStore slot placed this session: index, places, removes, and the slot's bytes.
fn slots_dump() -> String {
    let base = BASE.load(Ordering::Relaxed);
    let store = base + STORE_POOL;
    let guard = PLACES.lock().unwrap_or_else(|p| p.into_inner());
    let Some(p) = guard.as_ref() else { return String::new() };
    let Some((&last, _)) = p.history.last_key_value() else { return String::new() };
    // SAFETY: the store object in the title's .data and its slot array (racy reads, diagnosis only).
    let (array, size) = unsafe { (((store + 0x38) as *const usize).read_volatile(), ((store + 0x40) as *const u32).read_volatile() as usize) };
    let mut out = String::new();
    let head: Vec<String> = (0..0x80).step_by(8).map(|o| format!("{:x}", unsafe { ((store + o) as *const u64).read_volatile() })).collect();
    out += &format!("store\t{}\n", head.join(" "));
    if array == 0 || size == 0 || size > 0x100 {
        return out;
    }
    let _ = last;
    // Only indices placed this session: the slot array is committed as it grows, so other indices may not be.
    for (&i, &(placed, removed)) in &p.history {
        let bytes: Vec<String> = (0..size).map(|o| format!("{:02x}", unsafe { ((array + (i & 0x3f_ffff) as usize * size + o) as *const u8).read_volatile() })).collect();
        out += &format!("{i}\t{placed}\t{removed}\t{}\n", bytes.concat());
    }
    out
}

/// The removal pass's executor `fn(engine, request) -> status`: the request's streaming id at +0 (module in the
/// bits above 22).
const EXEC: usize = 0x258_ca80;
/// `push r14; push rsi; push rdi; push rbx; sub rsp, 0x28` (9 bytes).
const EXEC_BYTES: [u8; 9] = [0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x28];
static EXEC_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static EXEC_BY_MODULE: [AtomicU64; 128] = [const { AtomicU64::new(0) }; 128];
static EXEC_DONE_BY_MODULE: [AtomicU64; 128] = [const { AtomicU64::new(0) }; 128];

extern "win64" fn exec_hook(engine: usize, request: usize) -> u64 {
    // SAFETY: the request the pass hands its executor.
    let id = unsafe { (request as *const u32).read_volatile() };
    let module = module_slot(id);
    EXEC_BY_MODULE[module].fetch_add(1, Ordering::Relaxed);
    // SAFETY: the function as it was, same signature.
    let original: extern "win64" fn(usize, usize) -> u64 = unsafe { std::mem::transmute(EXEC_ORIGINAL.load(Ordering::Acquire)) };
    let out = original(engine, request);
    if out as u8 == 4 {
        EXEC_DONE_BY_MODULE[module].fetch_add(1, Ordering::Relaxed);
    }
    out
}

fn execs() -> String {
    (0..128)
        .filter(|&m| EXEC_BY_MODULE[m].load(Ordering::Relaxed) != 0)
        .map(|m| {
            let name = MODULE_NAMES.lock().unwrap_or_else(|p| p.into_inner()).get(m).map(|n| n.1.clone()).unwrap_or_default();
            format!("module\t{name}\t{}\t{}\n", EXEC_BY_MODULE[m].load(Ordering::Relaxed), EXEC_DONE_BY_MODULE[m].load(Ordering::Relaxed))
        })
        .collect()
}

/// The module table's slot for the module of streaming `id`, by the module's name (inline at +0x18).
static MODULE_NAMES: std::sync::Mutex<Vec<(usize, String)>> = std::sync::Mutex::new(Vec::new());

fn module_slot(id: u32) -> usize {
    let base = BASE.load(Ordering::Relaxed);
    // SAFETY: the title's id-to-module lookup `fn(table, count, id) -> &module` with its own table, as the
    // executor calls it.
    let module = unsafe {
        let find: extern "win64" fn(usize, u32, u32) -> *const usize = std::mem::transmute(base + 0x4da_24e0);
        let table = ((base + 0xabc_d200) as *const usize).read_volatile();
        let count = u32::from(((base + 0xabc_d208) as *const u16).read_volatile());
        let at = find(table, count, id);
        if at.is_null() { 0 } else { at.read_volatile() }
    };
    let mut names = MODULE_NAMES.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(i) = names.iter().position(|&(m, _)| m == module) {
        return i.min(127);
    }
    let name = if module == 0 {
        "none".to_string()
    } else {
        // SAFETY: the module object's inline name (24 bytes at +0x18).
        let bytes: Vec<u8> = (0..24).map(|o| unsafe { ((module + 0x18 + o) as *const u8).read_volatile() }).collect();
        String::from_utf8_lossy(bytes.split(|&b| b == 0).next().unwrap_or_default()).into_owned()
    };
    names.push((module, name));
    (names.len() - 1).min(127)
}

/// The streaming item test `fn(&item) -> bool` (true: keep): +0 id, +0xc/+0xe/+0x14 u16 counts, +0x18 status,
/// +0x19 flags against a mask from the byte at +0x788fba0, +0x1a flags (0x180: kept).
const UNREQ: usize = 0x4f8_2ed0;
const UNREQ_BYTES: [u8; 9] = [0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x28];
static UNREQ_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
/// For MapTypesStore items: [calls, kept, flags 0x180, count c, count 14, flags 19, count e, passed to module].
static UNREQ_TYPES: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
static UNREQ_ALL: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

extern "win64" fn unreq_hook(item: usize) -> u64 {
    let base = BASE.load(Ordering::Relaxed);
    // SAFETY: the item the title hands the test (a copy on its stack).
    let (id, c, e, f14, b19, w1a) = unsafe {
        (
            (item as *const u32).read_volatile(),
            ((item + 0xc) as *const u16).read_volatile(),
            ((item + 0xe) as *const u16).read_volatile(),
            ((item + 0x14) as *const u16).read_volatile(),
            ((item + 0x19) as *const u8).read_volatile(),
            ((item + 0x1a) as *const u16).read_volatile(),
        )
    };
    let mask = (u32::from(unsafe { ((base + 0x788_fba0) as *const u8).read_volatile() }) << 3) | 0xf3;
    let original: extern "win64" fn(usize) -> u64 = unsafe { std::mem::transmute(UNREQ_ORIGINAL.load(Ordering::Acquire)) };
    let out = original(item);
    let types = {
        let m = module_slot(id);
        MODULE_NAMES.lock().unwrap_or_else(|p| p.into_inner()).get(m).is_some_and(|n| n.1 == "MapTypesStore")
    };
    let row = if types { &UNREQ_TYPES } else { &UNREQ_ALL };
    row[0].fetch_add(1, Ordering::Relaxed);
    if out as u8 & 1 != 0 {
        row[1].fetch_add(1, Ordering::Relaxed);
    }
    let reason = if w1a & 0x180 != 0 {
        2
    } else if c != 0 {
        3
    } else if f14 != 0 {
        4
    } else if u32::from(b19) & mask != 0 {
        5
    } else if e != 0 {
        6
    } else {
        7
    };
    row[reason].fetch_add(1, Ordering::Relaxed);
    out
}

fn unreqs() -> String {
    let line = |name: &str, row: &[AtomicU64; 8]| {
        let v: Vec<String> = row.iter().map(|a| a.load(Ordering::Relaxed).to_string()).collect();
        format!("{name}\t{}\n", v.join("\t"))
    };
    format!(
        "what\tcalls\tkept\tflags180\tcount_c\tcount_14\tflags19\tcount_e\tto_module\n{}{}",
        line("MapTypesStore", &UNREQ_TYPES),
        line("others", &UNREQ_ALL)
    )
}

/// The merge of the workers' request deltas `fn(engine, &{workers, count})`: each worker (0x2ca8 bytes) holds at
/// +0 a count and at +8 entries of 16 bytes {id, u16 +4, u32 +8, u16 +0xc}.
const MERGE: usize = 0x9d_afb0;
const MERGE_BYTES: [u8; 8] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54];
static MERGE_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
/// MapTypesStore deltas by (u16 +4, module of the u32 +8, u16 +0xc).
static DELTAS: std::sync::Mutex<Option<std::collections::HashMap<(u16, String, u16), u64>>> = std::sync::Mutex::new(None);

extern "win64" fn merge_hook(engine: usize, list: usize) -> u64 {
    // SAFETY: the list the title hands its merge, read before the merge consumes it (on the title's thread).
    unsafe {
        let workers = (list as *const usize).read_volatile();
        let count = ((list + 8) as *const u32).read_volatile() as usize;
        let mut found = Vec::new();
        for w in 0..count.min(64) {
            let worker = workers + w * 0x2ca8;
            let n = (worker as *const u32).read_volatile() as usize;
            let entries = ((worker + 8) as *const usize).read_volatile();
            if entries == 0 {
                continue;
            }
            for k in 0..n.min(100_000) {
                let e = entries + k * 16;
                let id = (e as *const u32).read_volatile();
                if id & 0xfff_ffff == 0xfff_ffff {
                    continue;
                }
                found.push((id, ((e + 4) as *const u16).read_volatile(), ((e + 8) as *const u32).read_volatile(), ((e + 0xc) as *const u16).read_volatile()));
            }
        }
        for (id, a, b, c) in found {
            let m = module_slot(id);
            let is_types = MODULE_NAMES.lock().unwrap_or_else(|p| p.into_inner()).get(m).is_some_and(|n| n.1 == "MapTypesStore");
            if !is_types {
                continue;
            }
            let bname = if b & 0xfff_ffff == 0xfff_ffff {
                "none".to_string()
            } else {
                let mb = module_slot(b);
                MODULE_NAMES.lock().unwrap_or_else(|p| p.into_inner()).get(mb).map(|n| n.1.clone()).unwrap_or_default()
            };
            *DELTAS.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(Default::default).entry((a, bname, c)).or_insert(0) += 1;
        }
    }
    let original: extern "win64" fn(usize, usize) -> u64 = unsafe { std::mem::transmute(MERGE_ORIGINAL.load(Ordering::Acquire)) };
    original(engine, list)
}

fn deltas() -> String {
    let guard = DELTAS.lock().unwrap_or_else(|p| p.into_inner());
    let Some(d) = guard.as_ref() else { return String::new() };
    let mut v: Vec<_> = d.iter().collect();
    v.sort_by(|a, b| b.1.cmp(a.1));
    v.iter().take(60).map(|((a, b, c), n)| format!("{n}\tprio {a:#x}\tby {b}\tdelta {c:#x}\n")).collect()
}
