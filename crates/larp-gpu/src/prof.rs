//! `LARP_PROFILE_CPU=1` (off): a sampling profiler of the process's busiest threads, to see where the
//! title's main and render threads, our translator workers and the DirectStorage workers spend their
//! time. A diagnostic: runtime only, no effect on a pipeline, and nothing runs while the switch is off
//! (the hooks below are one relaxed load).
//!
//! Every `LARP_PROFILE_CPU_US` microseconds (default 1000) the sampler thread suspends each of the
//! `LARP_PROFILE_CPU_THREADS` (default 8) threads that used the most CPU in the last quarter second, and
//! the title's main thread always, reads where each one stands (`GetThreadContext`: the instruction
//! pointer and the stack pointer), copies 1 KiB of its stack and resumes it: tens of microseconds per
//! thread, with no allocation, no lock and no log inside that window. Everything else (which module
//! the address is in, wait or run, the callers) is worked out afterwards.
//!
//! - A thread stopped in a system call that waits (`NtWaitForSingleObject`, `NtDelayExecution`, ...) is
//!   counted as waiting, with the call as the place; in any other system call as "sys"; else as running.
//! - Places: the title's image and ours by 16-byte bucket (raw RVAs: ours resolve with the build's PDB),
//!   other DLLs by their nearest export.
//! - Callers are a guess: the first two words of the stack copy that point into the title's or our
//!   code right after a `call`. They are the call sites of a wait, and the title function above a hot
//!   leaf; they can be stale.
//! - The sampler runs above the title's priority so that a thread it has stopped is never kept
//!   stopped by it being preempted; it sleeps almost all the time (a few percent of one core).
//!
//! Every 30 s one log block with the shares by thread class and module, the top places, the top waits
//! with their call sites and the busiest threads; at the end the same for the whole run; and the whole
//! counts as a tab-separated file beside the log (`<log>.profile.tsv`).

mod agg;

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, Once};
use std::time::{Duration, Instant};

use agg::{Agg, Kind, Loc, Module, Names, Overhead, State, ThreadFacts};
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::Debug::{CONTEXT, CONTEXT_CONTROL_AMD64, GetThreadContext, ReadProcessMemory};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32,
    TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, GetCurrentProcess, GetCurrentProcessId, GetCurrentThread,
    GetCurrentThreadId, GetThreadDescription, GetThreadTimes, OpenThread, ResumeThread, SetThreadPriority, SetWaitableTimer,
    SuspendThread, THREAD_GET_CONTEXT, THREAD_PRIORITY_HIGHEST, THREAD_QUERY_INFORMATION, THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME,
    WaitForSingleObject,
};

pub use agg::{ROLE_PRESENT, ROLE_SUBMIT};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn QueryThreadCycleTime(thread: HANDLE, cycles: *mut u64) -> i32;
    fn QueryProcessCycleTime(process: HANDLE, cycles: *mut u64) -> i32;
}

/// The switch, after [`start`].
static ENABLED: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);
static DONE: AtomicBool = AtomicBool::new(false);
static MAIN_THREAD: AtomicU32 = AtomicU32::new(0);
/// How many title images are registered (the sampler looks again when it changes).
static IMAGES_SEEN: AtomicUsize = AtomicUsize::new(0);

struct Registry {
    /// Threads that run title code, with their `ROLE_*` bits.
    threads: Vec<(u32, u32)>,
    /// Images the loader mapped for the title: base, size, file name.
    images: Vec<(usize, usize, String)>,
}

impl Registry {
    fn thread(&mut self, tid: u32, roles: u32) {
        match self.threads.iter_mut().find(|(t, _)| *t == tid) {
            Some((_, r)) => *r |= roles,
            None => self.threads.push((tid, roles)),
        }
    }
}

static REGISTRY: Mutex<Registry> = Mutex::new(Registry {
    threads: Vec::new(),
    images: Vec::new(),
});

fn registry() -> std::sync::MutexGuard<'static, Registry> {
    REGISTRY.lock().unwrap_or_else(|e| e.into_inner())
}

/// The loader mapped a title image (or DLL): its samples are the title's, with raw RVAs. Always
/// recorded: it is a handful of calls per run.
pub fn title_image(base: usize, size: usize, name: &str) {
    let mut r = registry();
    r.images.retain(|(b, _, _)| *b != base);
    r.images.push((base, size, name.to_owned()));
    IMAGES_SEEN.store(r.images.len(), Relaxed);
}

/// A title image was unmapped again.
pub fn forget_image(base: usize) {
    let mut r = registry();
    r.images.retain(|(b, _, _)| *b != base);
    IMAGES_SEEN.store(r.images.len(), Relaxed);
}

/// Whether `LARP_PROFILE_CPU` is on and running.
#[inline]
pub fn enabled() -> bool {
    ENABLED.load(Relaxed)
}

/// Called once by the title's main thread before its entry point: reads the switches and starts the
/// sampler if `LARP_PROFILE_CPU` is on, and takes the calling thread as the main thread.
pub fn main_thread() {
    start();
    if enabled() {
        // SAFETY: no arguments.
        let tid = unsafe { GetCurrentThreadId() };
        MAIN_THREAD.store(tid, Relaxed);
        registry().thread(tid, 0);
    }
}

/// The calling thread runs title code.
#[inline]
pub fn title_thread() {
    if enabled() {
        // SAFETY: no arguments.
        let tid = unsafe { GetCurrentThreadId() };
        registry().thread(tid, 0);
    }
}

thread_local! {
    static NOTED: Cell<u32> = const { Cell::new(0) };
}

/// The calling thread does `role` (`ROLE_SUBMIT`, `ROLE_PRESENT`): its class says so.
#[inline]
pub fn role(role: u32) {
    if enabled() {
        note_role(role);
    }
}

#[cold]
fn note_role(role: u32) {
    if NOTED.with(|n| n.get()) & role != 0 {
        return;
    }
    NOTED.with(|n| n.set(n.get() | role));
    // SAFETY: no arguments.
    let tid = unsafe { GetCurrentThreadId() };
    registry().thread(tid, role);
}

fn env_number(name: &str, default: u64, least: u64, most: u64) -> u64 {
    match std::env::var(name).ok().map(|v| v.trim().parse::<u64>()) {
        None => default,
        Some(Ok(n)) => n.clamp(least, most),
        Some(Err(_)) => {
            tracing::warn!("{name}: not a number; {default} used");
            default
        }
    }
}

/// Starts the sampler if `LARP_PROFILE_CPU` is on (once).
pub fn start() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        if !larp_core::switch::on("LARP_PROFILE_CPU") {
            return;
        }
        let config = Config {
            interval: Duration::from_micros(env_number("LARP_PROFILE_CPU_US", 1000, 200, 20_000)),
            hot: env_number("LARP_PROFILE_CPU_THREADS", 8, 1, 32) as usize,
            tsv: tsv_path(),
        };
        tracing::info!(
            interval_us = config.interval.as_micros() as u64,
            busiest_threads = config.hot,
            file = %config.tsv.display(),
            "profile: sampling the busiest threads (LARP_PROFILE_CPU); a report every 30 s, the whole run's counts in the file"
        );
        ENABLED.store(true, Relaxed);
        if let Err(error) = std::thread::Builder::new().name("larp-profile".into()).spawn(move || sample(config)) {
            ENABLED.store(false, Relaxed);
            tracing::warn!(%error, "profile: no sampler thread; nothing is sampled");
        }
    });
}

/// The title is ending: the sampler stops, logs the whole run and writes the file.
pub fn finish() {
    if !enabled() || STOP.swap(true, Relaxed) {
        return;
    }
    let until = Instant::now() + Duration::from_secs(5);
    while !DONE.load(Relaxed) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn tsv_path() -> PathBuf {
    match std::env::var_os("LARP_LOG_FILE").filter(|v| !v.is_empty()) {
        Some(log) => PathBuf::from(log).with_extension("profile.tsv"),
        // SAFETY: no arguments.
        None => std::env::temp_dir().join(format!("larp-profile-{}.tsv", unsafe { GetCurrentProcessId() })),
    }
}

struct Config {
    interval: Duration,
    hot: usize,
    tsv: PathBuf,
}

/// A thread the sampler can look at.
struct Target {
    handle: HANDLE,
    name: String,
    /// Refreshes since its name was last asked for while it had none.
    name_age: u32,
    start: usize,
    class: u16,
    cycles: u64,
    /// Cycles used since the last refresh.
    delta: u64,
}

/// What `capture` read from a stopped thread.
struct Raw {
    rip: usize,
    rsp: usize,
    stack: [u8; STACK_COPY],
    stack_len: usize,
}

const STACK_COPY: usize = 1024;
const REFRESH: Duration = Duration::from_millis(250);
const REPORT: Duration = Duration::from_secs(30);

/// The sampler thread's state.
struct Sampler {
    config: Config,
    names: Names,
    /// Module ranges by base, as indexes into `names.modules`.
    ranges: Vec<(usize, usize, u16)>,
    modules_read: Option<Instant>,
    images_seen: usize,
    own_base: usize,
    targets: HashMap<u32, Target>,
    hot: Vec<u32>,
    window: Agg,
    total: Agg,
    over: Overhead,
    raw: Raw,
    own_tid: u32,
    process: HANDLE,
}

fn sample(config: Config) {
    // SAFETY: our own thread's pseudo handle.
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
    }
    larp_tracy::thread_name("larp: profile sampler");
    let mut s = Sampler {
        config,
        names: Names::default(),
        ranges: Vec::new(),
        modules_read: None,
        images_seen: usize::MAX,
        // SAFETY: the null name is the process's own image.
        own_base: unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize,
        targets: HashMap::new(),
        hot: Vec::new(),
        window: Agg::default(),
        total: Agg::default(),
        over: Overhead::default(),
        raw: Raw { rip: 0, rsp: 0, stack: [0; STACK_COPY], stack_len: 0 },
        // SAFETY: no arguments.
        own_tid: unsafe { GetCurrentThreadId() },
        // SAFETY: no arguments.
        process: unsafe { GetCurrentProcess() },
    };
    s.run();
    DONE.store(true, Relaxed);
}

impl Sampler {
    fn run(&mut self) {
        let timer = Timer::new();
        let interval = self.config.interval;
        let mut next = Instant::now();
        let mut refreshed = Instant::now().checked_sub(REFRESH).unwrap_or_else(Instant::now);
        let mut reported = Instant::now();
        let mut last_process_cycles = 0u64;
        // Keep the samples immediately before the first world frame when a
        // loading hitch would be diluted in the usual 30-second report.
        let mut map_windows = larp_core::switch::on("LX_DXR_PROFILE_MAP_ENTRY").then(VecDeque::new);
        let mut map_reported = false;
        loop {
            let now = Instant::now();
            if STOP.load(Relaxed) {
                break;
            }
            if now.duration_since(refreshed) >= REFRESH {
                refreshed = now;
                self.refresh(&mut last_process_cycles);
            }
            self.tick();
            if let Some(windows) = map_windows.as_mut() {
                if crate::world::world_since().is_some() {
                    let mut began = reported;
                    for (started, counts) in windows.drain(..) {
                        began = began.min(started);
                        self.total.merge(&counts);
                    }
                    self.report("before the first world frame", now.duration_since(began).as_secs_f64(), true);
                    map_reported = true;
                    break;
                }
                if now.duration_since(reported) >= Duration::from_millis(500) {
                    windows.push_back((reported, std::mem::take(&mut self.window)));
                    if windows.len() > 3 {
                        windows.pop_front();
                    }
                    reported = now;
                }
            } else if now.duration_since(reported) >= REPORT {
                let secs = now.duration_since(reported).as_secs_f64();
                reported = now;
                self.report("last 30 s", secs, false);
            }
            next += interval;
            let now = Instant::now();
            match next.checked_duration_since(now) {
                Some(wait) => timer.sleep(wait),
                None => {
                    self.over.missed_ticks += 1;
                    // Far behind (the machine stalled): start again, not a burst of samples.
                    if now.duration_since(next) > interval * 8 {
                        next = now;
                    }
                }
            }
        }
        if !map_reported {
            let secs = Instant::now().duration_since(reported).as_secs_f64();
            self.report("whole run", secs, true);
        }
        for t in self.targets.values() {
            if !t.handle.is_null() {
                // SAFETY: a handle this thread opened.
                unsafe { CloseHandle(t.handle) };
            }
        }
    }

    /// The process's threads now: opens new ones, drops gone ones, counts the cycles each used since the
    /// last look, names their classes and picks the ones to sample.
    fn refresh(&mut self, last_process_cycles: &mut u64) {
        let live = process_threads();
        self.targets.retain(|tid, t| {
            let keep = live.contains(tid);
            if !keep && !t.handle.is_null() {
                // SAFETY: a handle this thread opened.
                unsafe { CloseHandle(t.handle) };
            }
            keep
        });
        let (main, registered, images) = {
            let r = registry();
            (MAIN_THREAD.load(Relaxed), r.threads.iter().copied().collect::<HashMap<u32, u32>>(), IMAGES_SEEN.load(Relaxed))
        };
        if images != self.images_seen {
            self.read_modules();
        }
        for &tid in &live {
            if tid == self.own_tid {
                continue;
            }
            if let std::collections::hash_map::Entry::Vacant(slot) = self.targets.entry(tid) {
                // SAFETY: opening a thread of this process by its id.
                let handle = unsafe { OpenThread(THREAD_QUERY_INFORMATION | THREAD_QUERY_LIMITED_INFORMATION | THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT, 0, tid) };
                let start = if handle.is_null() { 0 } else { start_address(handle) };
                // The first look only sets the baseline the next one counts from.
                let mut cycles = 0u64;
                // SAFETY: a handle with query rights and a cycle counter to fill.
                if !handle.is_null() && unsafe { QueryThreadCycleTime(handle, &mut cycles) } == 0 {
                    cycles = 0;
                }
                slot.insert(Target { handle, name: String::new(), name_age: 0, start, class: 0, cycles, delta: 0 });
            }
        }
        let tids: Vec<u32> = self.targets.keys().copied().collect();
        for tid in &tids {
            let (handle, age, start, mut name) = {
                let t = self.targets.get_mut(tid).expect("target kept");
                (t.handle, t.name_age, t.start, std::mem::take(&mut t.name))
            };
            if handle.is_null() {
                if let Some(t) = self.targets.get_mut(tid) {
                    t.name = name;
                }
                continue;
            }
            // A thread that had no name when it started may name itself later: asked again every 4 s.
            if name.is_empty() && age % 16 == 0 {
                name = thread_name(handle);
            }
            let mut cycles = 0u64;
            // SAFETY: a handle with query rights and a cycle counter to fill.
            let ok = unsafe { QueryThreadCycleTime(handle, &mut cycles) } != 0;
            let facts_start = self.find(start).map(|(m, _)| (self.names.modules[m as usize].kind, self.names.modules[m as usize].name.clone()));
            let is_title = registered.contains_key(tid);
            let roles = registered.get(tid).copied().unwrap_or(0);
            let class = agg::class_name(&ThreadFacts {
                main: *tid == main,
                roles,
                title: is_title,
                name: &name,
                start: facts_start.as_ref().map(|(k, n)| (*k, n.as_str())),
            });
            let class = self.names.class(&class);
            let t = self.targets.get_mut(tid).expect("target kept");
            t.name = name;
            t.name_age = age.wrapping_add(1);
            t.class = class;
            t.delta = 0;
            if ok {
                t.delta = cycles.saturating_sub(t.cycles);
                t.cycles = cycles;
                let delta = t.delta;
                if delta > 0 {
                    self.window.add_cycles(*tid, class, delta);
                }
            }
        }
        let mut process = 0u64;
        // SAFETY: the process pseudo handle and a cycle counter to fill.
        if unsafe { QueryProcessCycleTime(self.process, &mut process) } != 0 {
            if *last_process_cycles != 0 {
                self.window.process_cycles += process.saturating_sub(*last_process_cycles);
            }
            *last_process_cycles = process;
        }
        // The busiest of the last quarter second, and the main thread.
        let mut busiest: Vec<(u32, u64)> = self.targets.iter().filter(|(_, t)| !t.handle.is_null() && t.delta > 0).map(|(tid, t)| (*tid, t.delta)).collect();
        busiest.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        self.hot = busiest.iter().take(self.config.hot).map(|(tid, _)| *tid).collect();
        if main != 0 && self.targets.get(&main).is_some_and(|t| !t.handle.is_null()) && !self.hot.contains(&main) {
            self.hot.push(main);
        }
    }

    /// One pass over the hot threads.
    fn tick(&mut self) {
        self.over.ticks += 1;
        let hot = std::mem::take(&mut self.hot);
        for &tid in &hot {
            let Some(t) = self.targets.get(&tid) else { continue };
            let (handle, class) = (t.handle, t.class);
            let window = capture(handle, &mut self.raw);
            if let Some(us) = window {
                self.over.suspends += 1;
                self.over.suspended_us += us;
                self.over.suspend_max_us = self.over.suspend_max_us.max(us);
                self.record(tid, class);
            }
        }
        self.hot = hot;
    }

    /// Counts the sample in `self.raw` for thread `tid`.
    fn record(&mut self, tid: u32, class: u16) {
        let rip = self.raw.rip;
        let leaf = self.locate(rip);
        let state = self.state_of(rip, leaf);
        let (c1, c2) = self.callers();
        self.window.add(tid, class, state, leaf, c1, c2);
    }

    /// The module and bucket of `addr`, looking at the modules again (at most once a second) for an
    /// address in none.
    fn locate(&mut self, addr: usize) -> Loc {
        if let Some((m, rva)) = self.find(addr) {
            return Loc { module: m, bucket: self.names.modules[m as usize].bucket(rva) };
        }
        if self.modules_read.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
            self.read_modules();
            if let Some((m, rva)) = self.find(addr) {
                return Loc { module: m, bucket: self.names.modules[m as usize].bucket(rva) };
            }
        }
        Loc { module: agg::ANON, bucket: (addr >> 16) as u32 }
    }

    /// The module `addr` is in and its RVA; reads a DLL's exports the first time it is asked.
    fn find(&mut self, addr: usize) -> Option<(u16, u32)> {
        let at = self.ranges.partition_point(|&(base, _, _)| base <= addr).checked_sub(1)?;
        let (base, end, module) = self.ranges[at];
        if addr >= end {
            return None;
        }
        let m = &mut self.names.modules[module as usize];
        if m.kind == Kind::Dll && !m.exports_read {
            m.exports_read = true;
            m.exports = read_exports(m.base, m.size);
        }
        Some((module, (addr - base) as u32))
    }

    /// Running, or in a system call (waiting or not).
    fn state_of(&self, addr: usize, leaf: Loc) -> State {
        let m = &self.names.modules[leaf.module as usize];
        if m.kind != Kind::Dll || !(m.name.eq_ignore_ascii_case("ntdll.dll") || m.name.eq_ignore_ascii_case("win32u.dll")) {
            return State::Run;
        }
        let rva = (addr - m.base) as u32;
        match m.nearest(rva) {
            // A system call stub is a few dozen bytes; its return is where a stopped thread stands.
            Some((export, name)) if rva - export <= 0x40 => agg::syscall_state(name).unwrap_or(State::Run),
            _ => State::Run,
        }
    }

    /// The first two places in the title's or our code that the stack copy has a return address to.
    fn callers(&mut self) -> (Loc, Loc) {
        let mut found = [Loc::NONE; 2];
        let mut n = 0;
        for i in 0..self.raw.stack_len / 8 {
            let word = u64::from_le_bytes(self.raw.stack[i * 8..i * 8 + 8].try_into().expect("8 bytes")) as usize;
            if word < 0x1_0000 || word >> 47 != 0 {
                continue;
            }
            let Some(at) = self.ranges.partition_point(|&(base, _, _)| base <= word).checked_sub(1) else { continue };
            let (base, end, module) = self.ranges[at];
            let kind = self.names.modules[module as usize].kind;
            if word >= end || word < base + 8 || !matches!(kind, Kind::Title | Kind::Ours) {
                continue;
            }
            let mut before = [0u8; 8];
            // SAFETY: eight bytes inside a mapped module, read through the system so that a page that
            // cannot be read is an error and not a fault.
            let ok = unsafe { ReadProcessMemory(self.process, (word - 8) as *const c_void, before.as_mut_ptr().cast(), 8, std::ptr::null_mut()) } != 0;
            if !ok || !agg::follows_call(&before) {
                continue;
            }
            let loc = Loc { module, bucket: self.names.modules[module as usize].bucket((word - base) as u32) };
            if n == 1 && loc == found[0] {
                continue;
            }
            found[n] = loc;
            n += 1;
            if n == 2 {
                break;
            }
        }
        (found[0], found[1])
    }

    /// Reads the process's modules and the title's images.
    fn read_modules(&mut self) {
        self.modules_read = Some(Instant::now());
        let (images, seen) = {
            let r = registry();
            (r.images.clone(), r.images.len())
        };
        self.images_seen = seen;
        let mut found: Vec<(usize, usize, String, Kind)> = images.into_iter().map(|(b, s, n)| (b, s, n, Kind::Title)).collect();
        // SAFETY: a snapshot of this process's modules, walked with a sized entry and closed.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, GetCurrentProcessId());
            if snapshot != INVALID_HANDLE_VALUE {
                let mut entry: MODULEENTRY32W = std::mem::zeroed();
                entry.dwSize = size_of::<MODULEENTRY32W>() as u32;
                let mut more = Module32FirstW(snapshot, &mut entry) != 0;
                while more {
                    let len = entry.szModule.iter().position(|&c| c == 0).unwrap_or(entry.szModule.len());
                    let name = String::from_utf16_lossy(&entry.szModule[..len]);
                    let base = entry.modBaseAddr as usize;
                    let kind = if base == self.own_base { Kind::Ours } else { Kind::Dll };
                    found.push((base, entry.modBaseSize as usize, name, kind));
                    more = Module32NextW(snapshot, &mut entry) != 0;
                }
                CloseHandle(snapshot);
            }
        }
        for (base, size, name, kind) in found {
            // A module keeps its index (the counts refer to it) and a title image wins over a module list entry.
            if self.names.modules.iter().any(|m| m.base == base && m.size == size && m.kind == kind) {
                continue;
            }
            if kind != Kind::Title && self.names.modules.iter().any(|m| m.base == base && m.kind == Kind::Title) {
                continue;
            }
            self.names.add_module(Module::new(&name, kind, base, size));
        }
        // The newest module at a base is the live one (an unloaded DLL's address can be reused).
        let mut ranges: Vec<(usize, usize, u16)> = Vec::new();
        for (i, m) in self.names.modules.iter().enumerate().skip(1) {
            ranges.retain(|&(b, e, _)| e <= m.base || b >= m.base + m.size);
            ranges.push((m.base, m.base + m.size, i as u16));
        }
        ranges.sort_unstable();
        self.ranges = ranges;
    }

    fn report(&mut self, label: &str, secs: f64, last: bool) {
        // SAFETY: a thread handle of our own and four times to fill.
        self.over.sampler_cpu_ms = unsafe {
            let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
            let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
            if GetThreadTimes(GetCurrentThread(), &mut created, &mut exited, &mut kernel, &mut user) != 0 {
                let n = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
                (n(kernel) + n(user)) / 10_000
            } else {
                0
            }
        };
        let note = format!("interval_us={} hot_threads={} {}", self.config.interval.as_micros(), self.config.hot, exe_stamp(self.own_base));
        let text = if last {
            self.total.merge(&self.window);
            self.window.clear();
            agg::render(&self.total, &self.names, label, secs, &self.over, 25)
        } else {
            let text = agg::render(&self.window, &self.names, label, secs, &self.over, 25);
            self.total.merge(&self.window);
            self.window.clear();
            text
        };
        tracing::info!("{text}");
        let tsv = agg::to_tsv(&self.total, &self.names, &note);
        if let Err(error) = write_atomically(&self.config.tsv, &tsv) {
            tracing::warn!(%error, file = %self.config.tsv.display(), "profile: the counts file was not written");
        }
    }
}

/// The program's link time and size, to match a PDB to the run that wrote the counts.
fn exe_stamp(base: usize) -> String {
    // SAFETY: the process's own image is mapped with its headers: `e_lfanew` at 0x3c, then the file
    // header's time stamp at +8 and the optional header's `SizeOfImage` at +0x50.
    unsafe {
        let nt = base + ((base + 0x3c) as *const u32).read_unaligned() as usize;
        let (stamp, size) = (((nt + 8) as *const u32).read_unaligned(), ((nt + 0x50) as *const u32).read_unaligned());
        format!("exe_stamp={stamp:08x} exe_size={size:x}")
    }
}

fn write_atomically(path: &std::path::Path, text: &str) -> Result<(), String> {
    larp_core::ensure_outside_repo(path).map_err(|e| e.to_string())?;
    let temp = path.with_extension("tsv.tmp");
    std::fs::write(&temp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&temp, path).map_err(|e| e.to_string())
}

/// Stops `handle`'s thread, reads its instruction and stack pointers and 1 KiB of its stack, and resumes
/// it: the microseconds it was stopped, or `None` if it could not be read. Nothing here allocates, takes a
/// lock or logs.
fn capture(handle: HANDLE, raw: &mut Raw) -> Option<u64> {
    let mut before = 0i64;
    let mut after = 0i64;
    // SAFETY: `handle` has suspend/resume and context rights; the context is zeroed and flagged for
    // the control registers (rip, rsp); the stack read goes through the system, so an unreadable
    // address is an error; the thread is resumed whatever happens.
    unsafe {
        windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut before);
        if SuspendThread(handle) == u32::MAX {
            return None;
        }
        let mut context: CONTEXT = std::mem::zeroed();
        context.ContextFlags = CONTEXT_CONTROL_AMD64;
        let ok = GetThreadContext(handle, &mut context) != 0;
        raw.stack_len = 0;
        if ok {
            raw.rip = context.Rip as usize;
            raw.rsp = context.Rsp as usize;
            let mut read = 0usize;
            ReadProcessMemory(GetCurrentProcess(), raw.rsp as *const c_void, raw.stack.as_mut_ptr().cast(), STACK_COPY, &mut read);
            raw.stack_len = read.min(STACK_COPY) & !7;
        }
        ResumeThread(handle);
        windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut after);
        if !ok {
            return None;
        }
    }
    Some(ticks_to_us(after - before))
}

fn ticks_to_us(ticks: i64) -> u64 {
    static FREQUENCY: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    let f = *FREQUENCY.get_or_init(|| {
        let mut f = 0i64;
        // SAFETY: a counter to fill.
        unsafe { windows_sys::Win32::System::Performance::QueryPerformanceFrequency(&mut f) };
        f.max(1)
    });
    (ticks.max(0) as u64).saturating_mul(1_000_000) / f as u64
}

/// The process's thread ids now.
fn process_threads() -> Vec<u32> {
    let mut threads = Vec::new();
    // SAFETY: a snapshot of the system's threads, walked with a sized entry and closed.
    unsafe {
        let process = GetCurrentProcessId();
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return threads;
        }
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        let mut more = Thread32First(snapshot, &mut entry) != 0;
        while more {
            if entry.th32OwnerProcessID == process {
                threads.push(entry.th32ThreadID);
            }
            more = Thread32Next(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    threads
}

/// The name a thread gave itself, or empty.
fn thread_name(handle: HANDLE) -> String {
    let mut text: windows_sys::core::PWSTR = std::ptr::null_mut();
    // SAFETY: a thread handle with query rights; the system allocates the text, which is freed below.
    unsafe {
        if GetThreadDescription(handle, &mut text) < 0 || text.is_null() {
            return String::new();
        }
        let mut len = 0;
        while *text.add(len) != 0 && len < 256 {
            len += 1;
        }
        let name = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        windows_sys::Win32::Foundation::LocalFree(text.cast());
        name
    }
}

/// The address a thread started at (`NtQueryInformationThread`, class 9), or 0.
fn start_address(handle: HANDLE) -> usize {
    type Query = unsafe extern "system" fn(HANDLE, u32, *mut c_void, u32, *mut u32) -> i32;
    static QUERY: std::sync::OnceLock<Option<Query>> = std::sync::OnceLock::new();
    let query = QUERY.get_or_init(|| {
        let name: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
        // SAFETY: ntdll is loaded in every process; the symbol has this signature.
        unsafe {
            let module = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(name.as_ptr());
            let f = windows_sys::Win32::System::LibraryLoader::GetProcAddress(module, c"NtQueryInformationThread".as_ptr().cast());
            f.map(|f| std::mem::transmute::<unsafe extern "system" fn() -> isize, Query>(f))
        }
    });
    let Some(query) = query else { return 0 };
    let mut start = 0usize;
    // SAFETY: a thread handle with query rights and a pointer-sized buffer.
    let status = unsafe { query(handle, 9, (&raw mut start).cast(), size_of::<usize>() as u32, std::ptr::null_mut()) };
    if status < 0 { 0 } else { start }
}

/// The exports of the module mapped at `base`, by RVA (read through the system: an unreadable table is an
/// empty list, not a fault).
fn read_exports(base: usize, size: usize) -> Vec<(u32, String)> {
    let read = |rva: u32, len: usize| -> Option<Vec<u8>> {
        if rva as usize >= size || len == 0 || len > 1 << 24 {
            return None;
        }
        let mut buffer = vec![0u8; len];
        let mut got = 0usize;
        // SAFETY: a range of a mapped module, read through the system into a buffer of `len`.
        let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), (base + rva as usize) as *const c_void, buffer.as_mut_ptr().cast(), len, &mut got) };
        (ok != 0 || got > 0).then(|| {
            buffer.truncate(got);
            buffer
        })
    };
    agg::parse_exports(&read, size)
}

/// A waitable timer that wakes the sampler within a fraction of a millisecond, or a plain sleep.
struct Timer(HANDLE);

impl Timer {
    fn new() -> Timer {
        // SAFETY: an unnamed high-resolution timer (Windows 10 1803 and later), or null.
        Timer(unsafe { CreateWaitableTimerExW(std::ptr::null(), std::ptr::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, 0x1F_0003) })
    }

    fn sleep(&self, wait: Duration) {
        if !self.0.is_null() {
            let due = -((wait.as_nanos() / 100) as i64).max(1);
            // SAFETY: our own timer; `due` is a relative time in 100 ns units.
            unsafe {
                if SetWaitableTimer(self.0, &due, 0, None, std::ptr::null(), 0) != 0 {
                    WaitForSingleObject(self.0, 50);
                    return;
                }
            }
        }
        std::thread::sleep(wait);
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the timer this thread created.
            unsafe { CloseHandle(self.0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_of_a_loaded_system_module_are_found_by_rva() {
        let name: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
        // SAFETY: ntdll is loaded in every process.
        let base = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(name.as_ptr()) } as usize;
        assert_ne!(base, 0);
        // The mapped image's SizeOfImage: NT headers + 0x50.
        let size = unsafe {
            let nt = base + ((base + 0x3c) as *const u32).read_unaligned() as usize;
            ((nt + 0x50) as *const u32).read_unaligned() as usize
        };
        let exports = read_exports(base, size);
        assert!(exports.len() > 1000, "{} exports", exports.len());
        assert!(exports.windows(2).all(|w| w[0].0 < w[1].0), "ascending and without repeats");
        let wait = exports.iter().find(|(_, n)| n == "NtWaitForSingleObject").expect("NtWaitForSingleObject");
        // The address of the function, from the loader, is the export's.
        let proc = unsafe { windows_sys::Win32::System::LibraryLoader::GetProcAddress(base as _, c"NtWaitForSingleObject".as_ptr().cast()) }.unwrap() as usize;
        assert_eq!(base + wait.0 as usize, proc);
        // Nt and Zw names share an address: the Nt one is kept.
        assert!(!exports.iter().any(|(_, n)| n == "ZwWaitForSingleObject"));
    }

    #[test]
    #[ignore = "needs the OS to hand out thread contexts; run by hand with --ignored"]
    fn the_sampler_sees_a_thread_that_waits_and_one_that_runs() {
        use std::sync::atomic::AtomicBool;
        use std::sync::{Arc, Barrier};
        let stop = Arc::new(AtomicBool::new(false));
        let ready = Arc::new(Barrier::new(3));
        let (s1, r1) = (stop.clone(), ready.clone());
        let sleeper = std::thread::spawn(move || {
            r1.wait();
            while !s1.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let (s2, r2) = (stop.clone(), ready.clone());
        let spinner = std::thread::spawn(move || {
            r2.wait();
            let mut x = 1u64;
            while !s2.load(Relaxed) {
                x = std::hint::black_box(x.wrapping_mul(6364136223846793005).wrapping_add(1));
            }
            x
        });
        ready.wait();
        std::thread::sleep(Duration::from_millis(50));

        let mut s = Sampler {
            config: Config { interval: Duration::from_millis(1), hot: 8, tsv: PathBuf::new() },
            names: Names::default(),
            ranges: Vec::new(),
            modules_read: None,
            images_seen: usize::MAX,
            // SAFETY: the process's own image.
            own_base: unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize,
            targets: HashMap::new(),
            hot: Vec::new(),
            window: Agg::default(),
            total: Agg::default(),
            over: Overhead::default(),
            raw: Raw { rip: 0, rsp: 0, stack: [0; STACK_COPY], stack_len: 0 },
            own_tid: unsafe { GetCurrentThreadId() },
            process: unsafe { GetCurrentProcess() },
        };
        let mut cycles = 0;
        s.refresh(&mut cycles);
        std::thread::sleep(Duration::from_millis(300));
        s.refresh(&mut cycles);
        // Sample every thread that has a handle, not only the busiest: the tests' other threads are idle.
        s.hot = s.targets.iter().filter(|(_, t)| !t.handle.is_null()).map(|(tid, _)| *tid).collect();
        for _ in 0..200 {
            s.tick();
            std::thread::sleep(Duration::from_millis(1));
        }
        stop.store(true, Relaxed);
        sleeper.join().unwrap();
        spinner.join().unwrap();

        // A timing test: a shared, busy CI runner cannot keep a 1 ms rhythm, so it only runs elsewhere.
        if std::env::var_os("CI").is_some() {
            return;
        }
        let a = &s.window;
        assert!(a.samples > 200, "{} samples", a.samples);
        let wait: u64 = a.threads.values().map(|t| t.wait).sum();
        let run: u64 = a.threads.values().map(|t| t.run).sum();
        assert!(wait > 0, "some thread was seen waiting");
        assert!(run > 0, "the spinning thread was seen running");
        assert!(s.over.suspends > 0 && s.over.suspend_max_us < 50_000);
        // The waits are named by their system call.
        let named = a.leaf.iter().any(|(k, _)| k.state == State::Wait && s.names.place(k.at).contains("!Nt"));
        assert!(named, "a wait names its system call");
        // A thread with no name is classed by the module its start address is in (the test's own threads: ours).
        assert!(s.names.classes.iter().any(|c| c == "ours:unnamed"), "{:?}", s.names.classes);
        let text = agg::render(a, &s.names, "test", 1.0, &s.over, 25);
        assert!(text.contains("waiting"), "{text}");

        // The end-of-run report writes the counts file the offline tool reads (kept when a path is asked for).
        let keep = std::env::var_os("LARP_PROFILE_CPU_TEST_TSV").map(PathBuf::from);
        let path = keep.clone().unwrap_or_else(|| std::env::temp_dir().join(format!("larp-profile-test-{}.tsv", std::process::id())));
        s.config.tsv = path.clone();
        s.report("whole run", 1.0, true);
        let tsv = std::fs::read_to_string(&path).expect("the counts file");
        if keep.is_none() {
            let _ = std::fs::remove_file(&path);
        }
        assert!(tsv.starts_with("# larp profile v1\tinterval_us=1000 hot_threads=8 exe_stamp="), "{}", tsv.lines().next().unwrap_or(""));
        assert!(tsv.lines().any(|l| l.starts_with("M\t") && l.contains("\tdll\tntdll.dll\t")));
        assert!(tsv.lines().any(|l| l.starts_with("L\t")));
        assert!(tsv.lines().last().is_some_and(|l| l.starts_with("P\t")));
    }
}
