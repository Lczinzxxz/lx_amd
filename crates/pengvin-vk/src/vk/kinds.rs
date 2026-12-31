//! (Test, `PENGVIN_CARD_KINDS=<file>`) What the card spends its time on, by kind of command and by program, from the
//! stamps PengVIn's own Mesa writes after every command: the measure of PengVIn's profiler, whose recorder is
//! made for Linux. Ten-second windows go to the file; `notes/win/card_kinds.py` sets them beside a Linux recording.

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use super::context::{VkBufferAlloc, VkContext};
use super::ffi::{
    VK_BUFFER_USAGE_TRANSFER_DST_BIT, VK_MEMORY_PROPERTY_HOST_CACHED_BIT, VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
    VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT, VkCommandBuffer, VkDevice,
};

const CHUNK: usize = 1024;
const CHUNKS: usize = 8192;
/// Chunks given back wait behind this many others, for lists the card runs again.
const RESTING: usize = CHUNKS / 4;
const NEVER_RAN: Duration = Duration::from_secs(20);
const WINDOW: Duration = Duration::from_secs(10);

const FACT_COMMANDS: u32 = 14;
const FACT_DETAILS: u32 = 49;
const KIND_BARRIER: u64 = 22;
const KIND_FLUSH: u64 = 23;

#[repr(C)]
struct Hooks {
    schema: u64,
    user: *mut c_void,
    fact: extern "C" fn(*mut c_void, u32, *const u64, u32),
    state: extern "C" fn(*mut c_void, u64, *const u64, u32) -> u64,
    room: extern "C" fn(*mut c_void, u64, *mut u32) -> u64,
    deep: extern "C" fn(*mut c_void, u64) -> u32,
    origin: extern "C" fn(*mut c_void) -> u64,
}
// SAFETY: written once, `user` is null.
unsafe impl Send for Hooks {}
// SAFETY: as above.
unsafe impl Sync for Hooks {}

type SetHooks = unsafe extern "system" fn(VkDevice, *const Hooks) -> i32;
type Begin = unsafe extern "system" fn(VkCommandBuffer, u64);
type End = unsafe extern "system" fn(VkCommandBuffer, *mut u32, *mut u32);

#[derive(Default)]
struct Open {
    chunks: Vec<u32>,
    packed: Vec<u64>,
    details: Vec<u64>,
}

struct Closed {
    open: Open,
    total: usize,
    at: Instant,
}

#[derive(Default)]
struct Lists {
    of_cmd: HashMap<u64, u64>,
    open: HashMap<u64, Open>,
    free: Vec<u32>,
    resting: VecDeque<u32>,
    closed: Vec<Closed>,
    states: HashMap<Vec<u64>, u64>,
}

struct Kinds {
    begin: Begin,
    end: End,
    buffer: VkBufferAlloc,
    ms_a_tick: f64,
    lists: Mutex<Lists>,
}
// SAFETY: the buffer is mapped for the whole run; its words are read and written volatile, a chunk by one owner.
unsafe impl Send for Kinds {}
// SAFETY: as above.
unsafe impl Sync for Kinds {}

static KINDS: OnceLock<Option<Kinds>> = OnceLock::new();
static HOOKS: OnceLock<Hooks> = OnceLock::new();
static NEXT: AtomicU64 = AtomicU64::new(1);
/// A driver's pipeline or shader object: what it is called. A program's number: its hash in the title's files.
static NAMES: Mutex<Option<HashMap<u64, String>>> = Mutex::new(None);
static HASHES: Mutex<Option<HashMap<u32, u64>>> = Mutex::new(None);

fn file() -> Option<&'static std::path::PathBuf> {
    static FILE: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    FILE.get_or_init(|| std::env::var_os("PENGVIN_CARD_KINDS").map(Into::into)).as_ref()
}

#[inline]
pub fn on() -> bool {
    file().is_some()
}

fn locked<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn note_hash(program: u32, hash: u64) {
    if on() && hash != 0 {
        locked(&HASHES).get_or_insert_with(Default::default).insert(program, hash);
    }
}

pub fn note_program(driver: u64, program: u32) {
    if on() {
        locked(&NAMES).get_or_insert_with(Default::default).insert(driver, format!("#{program}"));
    }
}

pub fn note_ours(driver: u64, what: &str) {
    if on() {
        locked(&NAMES).get_or_insert_with(Default::default).insert(driver, format!("ours:{}", what.replace(' ', "_")));
    }
}

fn kinds() -> Option<&'static Kinds> {
    file()?;
    // the context's own first lists come before it is there.
    if KINDS.get().is_none() && !VkContext::opened().is_some() {
        return None;
    }
    KINDS
        .get_or_init(|| {
            let made = start();
            if made.is_none() {
                tracing::error!("card kinds: this driver writes no stamps");
            }
            made
        })
        .as_ref()
}

fn start() -> Option<Kinds> {
    let ctx = VkContext::global().ok()?;
    let found = |name: &std::ffi::CStr| {
        // SAFETY: a live device and a name that ends in a zero.
        let found = unsafe { (ctx.inst.get_device_proc_addr)(ctx.device, name.as_ptr()) };
        if found.is_none() {
            tracing::error!(?name, "card kinds: the driver has no such function");
        }
        found
    };
    let (set, begin, end) =
        (found(c"vkSetProbeHooksPENGVIN")?, found(c"vkCmdBeginStampsPENGVIN")?, found(c"vkCmdEndStampsPENGVIN")?);
    // SAFETY: the shapes these three functions have in PengVIn's Mesa (`radv_pengvin_probe.h`).
    let (set, begin, end) = unsafe {
        type Any = unsafe extern "system" fn();
        (std::mem::transmute::<Any, SetHooks>(set), std::mem::transmute::<Any, Begin>(begin), std::mem::transmute::<Any, End>(end))
    };
    let props = VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT | VK_MEMORY_PROPERTY_HOST_CACHED_BIT;
    let buffer = ctx.create_shared_buffer((CHUNK * CHUNKS * 8) as u64, VK_BUFFER_USAGE_TRANSFER_DST_BIT, props, true)
        .inspect_err(|why| tracing::error!(%why, "card kinds: no buffer"))
        .ok()?;
    if buffer.mapped.is_null() || buffer.device_address == 0 {
        tracing::error!(mapped = ?buffer.mapped, address = buffer.device_address, "card kinds: the buffer cannot be used");
        return None;
    }
    let hooks = HOOKS.get_or_init(|| Hooks {
        schema: pengvin_probe::facts::digest(),
        user: std::ptr::null_mut(),
        fact,
        state,
        room,
        deep,
        origin,
    });
    // SAFETY: `hooks` lives as long as the process.
    let answer = unsafe { set(ctx.device, hooks) };
    if answer != 0 {
        tracing::error!(answer, "card kinds: the driver refuses the hooks");
        return None;
    }
    std::thread::Builder::new().name("card-kinds".into()).spawn(read).ok()?;
    let lists = Lists { free: (0..CHUNKS as u32).rev().collect(), ..Lists::default() };
    Some(Kinds { begin, end, buffer, ms_a_tick: f64::from(ctx.properties.limits.timestamp_period) / 1e6, lists: Mutex::new(lists) })
}

fn made() -> Option<&'static Kinds> {
    KINDS.get().and_then(Option::as_ref)
}

extern "C" fn origin(_: *mut c_void) -> u64 {
    0
}

extern "C" fn deep(_: *mut c_void, _: u64) -> u32 {
    0
}

extern "C" fn fact(_: *mut c_void, code: u32, fields: *const u64, count: u32) {
    let (Some(kinds), false) = (made(), fields.is_null() || count < 2) else { return };
    if code != FACT_COMMANDS && code != FACT_DETAILS {
        return;
    }
    // SAFETY: the driver gives `count` words.
    let fields = unsafe { std::slice::from_raw_parts(fields, count as usize) };
    if let Some(open) = locked(&kinds.lists).open.get_mut(&fields[0]) {
        if code == FACT_COMMANDS { &mut open.packed } else { &mut open.details }.extend_from_slice(&fields[2..]);
    }
}

extern "C" fn state(_: *mut c_void, pipeline: u64, programs: *const u64, count: u32) -> u64 {
    let Some(kinds) = made() else { return 0 };
    let mut key = vec![pipeline];
    if !programs.is_null() {
        // SAFETY: the driver gives `count` words.
        key.extend_from_slice(unsafe { std::slice::from_raw_parts(programs, count as usize) });
    }
    key.retain(|&handle| handle != 0);
    let mut lists = locked(&kinds.lists);
    let next = lists.states.len() as u64 + 1;
    *lists.states.entry(key).or_insert(next)
}

extern "C" fn room(_: *mut c_void, list: u64, capacity: *mut u32) -> u64 {
    let Some(kinds) = made() else { return 0 };
    let mut lists = locked(&kinds.lists);
    let lists = &mut *lists;
    let Some(open) = lists.open.get_mut(&list) else { return 0 };
    let Some(chunk) = lists.free.pop() else { return 0 };
    open.chunks.push(chunk);
    // SAFETY: a chunk nobody else holds, inside the mapped buffer; `capacity` is the driver's own word.
    unsafe {
        std::ptr::write_bytes(kinds.buffer.mapped.cast::<u64>().add(chunk as usize * CHUNK), 0, CHUNK);
        if !capacity.is_null() {
            *capacity = CHUNK as u32;
        }
    }
    kinds.buffer.device_address + (chunk as usize * CHUNK * 8) as u64
}

pub fn began(cmd: VkCommandBuffer) {
    let Some(kinds) = kinds() else { return };
    let id = NEXT.fetch_add(1, Relaxed);
    {
        let mut lists = locked(&kinds.lists);
        if let Some(old) = lists.of_cmd.insert(cmd as u64, id)
            && let Some(old) = lists.open.remove(&old)
        {
            lists.resting.extend(old.chunks);
        }
        lists.open.insert(id, Open::default());
    }
    // SAFETY: a command buffer that is being recorded.
    super::tape::run(cmd, move |cmd| unsafe { (kinds.begin)(cmd, id) });
}

pub fn ending(cmd: VkCommandBuffer) {
    if !on() {
        return;
    }
    let Some(kinds) = made() else { return };
    let Some(id) = locked(&kinds.lists).of_cmd.remove(&(cmd as u64)) else { return };
    super::tape::run(cmd, move |cmd| {
        let (mut stamped, mut unstamped) = (0, 0);
        // SAFETY: as in `began`. The driver gives its commands to `fact` in this call.
        unsafe { (kinds.end)(cmd, &mut stamped, &mut unstamped) };
        let mut lists = locked(&kinds.lists);
        if let Some(open) = lists.open.remove(&id)
            && !open.chunks.is_empty()
        {
            lists.closed.push(Closed { open, total: stamped as usize + 1, at: Instant::now() });
        }
    });
}

#[derive(Default)]
struct Window {
    /// By kind and state (for a flush or barrier: by its bits): ticks and commands.
    rows: HashMap<(u64, u64), (u64, u64)>,
    /// Begin and end, the first and the last program.
    lists: Vec<(u64, u64, u64, u64)>,
    never: u64,
}

/// At the device's loss: the commands around the first unfinished one of each list the card had begun.
pub fn lost() {
    let Some(kinds) = made() else { return };
    // the reader takes the lists closed last within its 5 ms.
    std::thread::sleep(Duration::from_millis(30));
    let waiting = locked(&WAITING);
    let named = names(kinds);
    let mut told = 0;
    for (list, closed) in waiting.iter().enumerate() {
        let stamp = |i: usize| kinds.stamp(&closed.open, i);
        if stamp(0) == 0 || stamp(closed.total - 1) != 0 {
            continue;
        }
        let done = (1..closed.total).find(|&i| stamp(i) == 0).unwrap_or(closed.total) - 1;
        let around: Vec<String> = (done.saturating_sub(4)..(done + 8).min(closed.open.packed.len()))
            .map(|i| {
                let packed = closed.open.packed[i];
                let what = named.get(&(packed >> 32 & 0xff_ffff)).cloned().unwrap_or_default();
                format!("{}{i}:{} {what} call {}", if stamp(i + 1) == 0 { "" } else { "done " }, packed >> 56, packed as u32)
            })
            .collect();
        tracing::error!(list, done, of = closed.total - 1, around = around.join(" | "), "card kinds: a list the card had begun");
        told += 1;
    }
    tracing::error!(told, waiting = waiting.len(), "card kinds: lists begun and not finished at the loss");
}

fn names(kinds: &Kinds) -> HashMap<u64, String> {
    let (names, hashes) = (locked(&NAMES).clone().unwrap_or_default(), locked(&HASHES).clone().unwrap_or_default());
    let name = |handle: &u64| match names.get(handle) {
        Some(name) => match name.strip_prefix('#').and_then(|id| id.parse().ok()).and_then(|id: u32| hashes.get(&id)) {
            Some(hash) => format!("{hash:016x}"),
            None => name.clone(),
        },
        None => format!("?{handle:x}"),
    };
    let states = &locked(&kinds.lists).states;
    states.iter().map(|(key, &id)| (id, key.iter().map(name).collect::<Vec<_>>().join("+"))).collect()
}

impl Kinds {
    fn stamp(&self, open: &Open, i: usize) -> u64 {
        let Some(&chunk) = open.chunks.get(i / CHUNK) else { return 0 };
        // SAFETY: inside a chunk this list holds.
        unsafe { self.buffer.mapped.cast::<u64>().add(chunk as usize * CHUNK + i % CHUNK).read_volatile() }
    }
}

static WAITING: Mutex<Vec<Closed>> = Mutex::new(Vec::new());

fn read() {
    let Some(kinds) = KINDS.wait() else { return };
    let mut window = Window::default();
    let (mut from, mut first) = (Instant::now(), crate::frame::current());
    loop {
        std::thread::sleep(Duration::from_millis(5));
        let mut waiting = locked(&WAITING);
        waiting.append(&mut locked(&kinds.lists).closed);
        let mut back = Vec::new();
        waiting.retain_mut(|list| {
            let stamp = |i: usize| kinds.stamp(&list.open, i);
            let last = stamp(list.total - 1);
            if last == 0 {
                if list.at.elapsed() < NEVER_RAN {
                    return true;
                }
                window.never += 1;
            } else {
                let mut before = stamp(0);
                let mut programs = list.open.packed.iter().map(|packed| packed >> 32 & 0xff_ffff).filter(|&which| which != 0);
                let first = programs.next().unwrap_or(0);
                window.lists.push((before, last, first, programs.next_back().unwrap_or(first)));
                for (i, &packed) in list.open.packed.iter().enumerate().take(list.total - 1) {
                    let now = stamp(i + 1);
                    let kind = packed >> 56;
                    let which = if kind == KIND_FLUSH || kind == KIND_BARRIER {
                        list.open.details.get(i).copied().unwrap_or(0)
                    } else {
                        packed >> 32 & 0xff_ffff
                    };
                    let row = window.rows.entry((kind, which)).or_default();
                    row.0 += now.saturating_sub(before);
                    row.1 += 1;
                    before = before.max(now);
                }
            }
            back.append(&mut list.open.chunks);
            false
        });
        drop(waiting);
        {
            let mut lists = locked(&kinds.lists);
            lists.resting.extend(back);
            while lists.resting.len() > RESTING {
                let chunk = lists.resting.pop_front().unwrap_or_default();
                lists.free.push(chunk);
            }
        }
        if from.elapsed() >= WINDOW {
            let frames = crate::frame::current().saturating_sub(first);
            if let Err(why) = report(kinds, &mut window, frames, from.elapsed()) {
                tracing::error!(%why, "card kinds: not written");
            }
            window = Window::default();
            (from, first) = (Instant::now(), crate::frame::current());
        }
    }
}

fn report(kinds: &Kinds, window: &mut Window, frames: u64, took: Duration) -> std::io::Result<()> {
    let Some(file) = file() else { return Ok(()) };
    if window.lists.is_empty() || frames == 0 {
        return Ok(());
    }
    let a_frame = kinds.ms_a_tick / frames as f64;
    window.lists.sort_unstable();
    let (mut until, mut gap, mut busy) = (window.lists[0].0, 0, 0);
    // The pauses of the card between two lists, by length: what is lost between submissions, and what to waiting.
    const LONGEST_US: [f64; 8] = [1.0, 3.0, 10.0, 30.0, 100.0, 300.0, 1000.0, f64::MAX];
    let mut pauses = [(0u64, 0u64); LONGEST_US.len()];
    let mut waits: HashMap<(u64, u64), (u64, u64)> = HashMap::new();
    let mut previous = 0;
    for &(begin, end, first, last) in &window.lists {
        let pause = begin.saturating_sub(until);
        if pause != 0 {
            let us = pause as f64 * kinds.ms_a_tick * 1000.0;
            let row = &mut pauses[LONGEST_US.iter().position(|&longest| us < longest).unwrap_or(LONGEST_US.len() - 1)];
            *row = (row.0 + 1, row.1 + pause);
            if us > 100.0 {
                let row = waits.entry((previous, first)).or_default();
                *row = (row.0 + 1, row.1 + pause);
            }
        }
        gap += pause;
        busy += end.saturating_sub(begin.max(until));
        if end > until {
            previous = last;
        }
        until = until.max(end);
    }
    let sum: u64 = window.rows.values().map(|row| row.0).sum();
    let mut out = std::io::BufWriter::new(std::fs::OpenOptions::new().create(true).append(true).open(file)?);
    writeln!(
        out,
        "window frames {frames} secs {:.1} sum_ms {:.3} busy_ms {:.3} gap_ms {:.3} lists {:.1} never {}",
        took.as_secs_f64(),
        sum as f64 * a_frame,
        busy as f64 * a_frame,
        gap as f64 * a_frame,
        window.lists.len() as f64 / frames as f64,
        window.never
    )?;
    for (longest, (count, ticks)) in LONGEST_US.iter().zip(pauses) {
        writeln!(out, "pause under_us {longest:.0} a_frame {:.2} ms {:.3}", count as f64 / frames as f64, ticks as f64 * a_frame)?;
    }
    let named = names(kinds);
    let name = |which: u64| named.get(&which).map_or("-", String::as_str);
    let mut waits: Vec<_> = waits.into_iter().collect();
    waits.sort_unstable_by_key(|(_, (_, ticks))| std::cmp::Reverse(*ticks));
    for ((before, after), (count, ticks)) in waits.into_iter().take(12) {
        writeln!(out, "wait {:.3} {:.2} {} -> {}", ticks as f64 * a_frame, count as f64 / frames as f64, name(before), name(after))?;
    }
    let mut rows: Vec<_> = window.rows.iter().collect();
    rows.sort_unstable_by_key(|(_, row)| std::cmp::Reverse(row.0));
    for (&(kind, which), &(ticks, count)) in rows {
        let what = if kind == KIND_FLUSH || kind == KIND_BARRIER {
            format!("bits:{which:x}")
        } else {
            named.get(&which).cloned().unwrap_or_else(|| "-".to_owned())
        };
        writeln!(out, "row {:.5} {:.2} {kind} {what}", ticks as f64 * a_frame, count as f64 / frames as f64)?;
    }
    out.flush()
}
