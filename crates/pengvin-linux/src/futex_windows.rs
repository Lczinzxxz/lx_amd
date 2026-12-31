//! Linux' futex calls made of Windows' `WaitOnAddress`, so that `wait.rs`, `work_pool.rs` and every lock run the same
//! code on both. A sleeper stands in a table under the address of each word it waits on and sleeps on a flag of its
//! own thread; a wake takes sleepers out of the table one by one. So a wait on several words costs no more wakes than
//! Linux' `futex_waitv`, a wake can name the sleepers it means by a mask, and a wake nobody waits for takes no lock.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use crate::clock::Deadline;
use crate::winapi;

pub(crate) const MAX_WORDS: usize = 128;
const ANY: u32 = u32::MAX;
const BUCKETS: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Woke {
    /// A wake came.
    Woken,
    /// The word no longer held what was expected.
    Again,
    TimedOut,
    /// A signal ended the wait: never on Windows.
    Interrupted,
}

struct Sleeper {
    at: usize,
    mask: u32,
    /// The sleeping thread's flag. Alive while the entry stands: its thread takes the entry out before it goes on.
    flag: *const AtomicU32,
    tid: u32,
}

// SAFETY: the flag is an atomic of a thread that cannot leave its wait while the entry is in the table.
unsafe impl Send for Sleeper {}

#[repr(align(64))]
struct Bucket {
    /// Sleepers here or about to be: a wake that sees none takes no lock.
    count: AtomicU32,
    sleepers: Mutex<Vec<Sleeper>>,
}

static TABLE: [Bucket; BUCKETS] =
    [const { Bucket { count: AtomicU32::new(0), sleepers: Mutex::new(Vec::new()) } }; BUCKETS];

impl Bucket {
    fn of(at: usize) -> &'static Self {
        &TABLE[(at >> 2).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (usize::BITS - BUCKETS.trailing_zeros())]
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Sleeper>> {
        self.sleepers.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Puts this thread to `word`'s sleepers, unless the word has changed.
    fn enter(word: &AtomicU32, expected: u32, mask: u32, flag: &AtomicU32, tid: u32) -> bool {
        let at = word.as_ptr() as usize;
        let bucket = Self::of(at);
        bucket.count.fetch_add(1, Ordering::SeqCst);
        // With the fence in `wake_bitset_at`: either the waker sees this count, or this load sees its word.
        fence(Ordering::SeqCst);
        let mut sleepers = bucket.lock();
        if word.load(Ordering::SeqCst) != expected {
            drop(sleepers);
            bucket.count.fetch_sub(1, Ordering::Relaxed);
            return false;
        }
        sleepers.push(Sleeper { at, mask, flag, tid });
        true
    }

    /// Takes this thread out again, if no wake has.
    fn leave(word: &AtomicU32, flag: &AtomicU32) {
        let at = word.as_ptr() as usize;
        let bucket = Self::of(at);
        let mut sleepers = bucket.lock();
        if let Some(i) = sleepers.iter().position(|s| s.at == at && std::ptr::eq(s.flag, flag)) {
            sleepers.remove(i);
            drop(sleepers);
            bucket.count.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

/// A thread's flag: it runs, a wake has come, it asks the system for sleep.
const RUNS: u32 = 0;
const WOKEN: u32 = 1;
const SLEEPS: u32 = 2;

/// The two calls `WaitOnAddress` itself stands on. It keeps a table of its own of who sleeps where and spins before it
/// sleeps; here the table above has said already whom to wake. A wake that comes early is kept by the system for the
/// next sleep, and one meant for something else only makes a sleeper look at its flag again.
#[derive(Clone, Copy)]
struct Direct {
    wait: unsafe extern "system" fn(*const c_void, *const i64) -> i32,
    alert: unsafe extern "system" fn(usize) -> i32,
}

fn direct() -> Option<Direct> {
    static CALLS: LazyLock<Option<Direct>> = LazyLock::new(|| {
        // (Test) `PENGVIN_TEST_PLAIN_WAITS=1`: `WaitOnAddress`, as before.
        if std::env::var_os("PENGVIN_TEST_PLAIN_WAITS").is_some() {
            return None;
        }
        let ntdll: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
        // SAFETY: names that end in a zero, and the shapes ntdll has given both calls since Windows 8.
        unsafe {
            let ntdll = winapi::GetModuleHandleW(ntdll.as_ptr());
            let wait = winapi::GetProcAddress(ntdll, c"NtWaitForAlertByThreadId".as_ptr().cast());
            let alert = winapi::GetProcAddress(ntdll, c"NtAlertThreadByThreadId".as_ptr().cast());
            (!wait.is_null() && !alert.is_null())
                .then(|| Direct { wait: std::mem::transmute_copy(&wait), alert: std::mem::transmute_copy(&alert) })
        }
    });
    *CALLS
}

/// (Test) `PENGVIN_TEST_WAIT_COST=1`: how many sleeps and wakes, and the processor's cycles they are charged with.
pub struct Cost {
    pub calls: AtomicU64,
    pub cycles: AtomicU64,
    /// By the power of two of the cycles.
    pub sizes: [AtomicU64; 32],
}

impl Cost {
    const fn new() -> Self {
        Self { calls: AtomicU64::new(0), cycles: AtomicU64::new(0), sizes: [const { AtomicU64::new(0) }; 32] }
    }
}

pub static SLEPT: Cost = Cost::new();
pub static ALERTED: Cost = Cost::new();

pub fn costs_counted() -> bool {
    static ON: LazyLock<bool> = LazyLock::new(|| std::env::var_os("PENGVIN_TEST_WAIT_COST").is_some());
    *ON
}

#[inline(always)]
fn counted<T>(cost: &Cost, call: impl FnOnce() -> T) -> T {
    if !costs_counted() {
        return call();
    }
    unsafe extern "system" {
        fn GetCurrentThread() -> *mut c_void;
        fn QueryThreadCycleTime(thread: *mut c_void, cycles: *mut u64) -> i32;
    }
    let now = || {
        let mut cycles = 0;
        // SAFETY: this thread's own count.
        unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) };
        cycles
    };
    let before = now();
    let done = call();
    let took = now() - before;
    cost.calls.fetch_add(1, Ordering::Relaxed);
    cost.cycles.fetch_add(took, Ordering::Relaxed);
    cost.sizes[(took.max(1).ilog2() as usize).min(31)].fetch_add(1, Ordering::Relaxed);
    done
}

fn sleep(flag: &AtomicU32, deadline: Deadline) -> bool {
    let Some(direct) = direct() else { return sleep_on_address(flag, deadline) };
    if flag.compare_exchange(RUNS, SLEEPS, Ordering::AcqRel, Ordering::Acquire).is_err() {
        return true;
    }
    const ALERTED: i32 = 0x101;
    // Told in units of 100 ns: rounded up to a millisecond, a wait of 6.94 ms for a refresh ended after 8 ms.
    let mut left = deadline.remaining_ticks();
    loop {
        // Awake again, unless the wake came just now.
        if left == Some(0) && flag.compare_exchange(SLEEPS, RUNS, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            return false;
        }
        // Who wakes a sleeper also alerts it, once. The alert must be taken here even when the flag tells of the wake
        // first: left over, it would end the next wait of this thread inside Windows' own locks.
        let coming = flag.load(Ordering::Acquire) == WOKEN;
        // Below zero: from now on.
        let time = left.map(|left| -left);
        let time = time.as_ref().filter(|_| !coming).map_or(std::ptr::null(), std::ptr::from_ref);
        // SAFETY: the address is only a mark for debuggers; the time is read before the call returns.
        let status = counted(&SLEPT, || unsafe { (direct.wait)(flag.as_ptr().cast(), time) });
        if status == ALERTED && flag.load(Ordering::Acquire) == WOKEN {
            return true;
        }
        left = deadline.remaining_ticks();
    }
}

/// Sleeps on this thread's own flag until a waker sets it or `deadline`; whether it was set.
fn sleep_on_address(flag: &AtomicU32, deadline: Deadline) -> bool {
    let wait_on = winapi::wait_on_address();
    while flag.load(Ordering::Acquire) == 0 {
        let ms = deadline.remaining_ms();
        if ms == 0 {
            return false;
        }
        let Some(wait_on) = wait_on else {
            std::thread::yield_now();
            continue;
        };
        let asleep = 0u32;
        // SAFETY: both are aligned live u32s.
        unsafe { wait_on(flag.as_ptr().cast(), (&raw const asleep).cast_mut().cast(), size_of::<u32>(), ms) };
    }
    true
}

fn wait_on<'a>(count: usize, word: impl Fn(usize) -> (&'a AtomicU32, u32), deadline: Deadline, mask: u32) -> Woke {
    thread_local! {
        static FLAG: AtomicU32 = const { AtomicU32::new(0) };
    }
    FLAG.with(|flag| {
        flag.store(RUNS, Ordering::Relaxed);
        let tid = crate::sys::tid();
        let entered = (0..count).take_while(|&i| Bucket::enter(word(i).0, word(i).1, mask, flag, tid)).count();
        let slept = entered == count;
        if slept {
            sleep(flag, deadline);
        }
        for i in 0..entered {
            Bucket::leave(word(i).0, flag);
        }
        // A wake taken while the entries went counts: the waker was told so.
        if flag.load(Ordering::Acquire) == WOKEN {
            Woke::Woken
        } else if slept {
            Woke::TimedOut
        } else {
            Woke::Again
        }
    })
}

/// Sleeps while `word` holds `expected`, until a [`wake`] or `deadline`.
pub fn wait(word: &AtomicU32, expected: u32, deadline: Deadline) -> Woke {
    wait_bitset(word, expected, deadline, ANY)
}

pub(crate) fn wait_bitset(word: &AtomicU32, expected: u32, deadline: Deadline, mask: u32) -> Woke {
    wait_on(1, |_| (word, expected), deadline, mask)
}

pub(crate) fn wait_any<'a>(
    count: usize,
    word: impl Fn(usize) -> (&'a AtomicU32, u32),
    deadline: Option<&Duration>,
) -> Woke {
    let deadline = deadline.map_or(Deadline::Never, |&at| Deadline::Monotonic(at));
    wait_on(count.min(MAX_WORDS), word, deadline, ANY)
}

/// Wakes at most `n` waiters on `word`; how many it woke.
pub fn wake(word: &AtomicU32, n: u32) -> u32 {
    wake_at(word.as_ptr(), n)
}

pub(crate) fn wake_at(at: *const u32, n: u32) -> u32 {
    wake_bitset_at(at, n, ANY)
}

pub(crate) fn wake_bitset_at(at: *const u32, n: u32, mask: u32) -> u32 {
    let at = at as usize;
    let bucket = Bucket::of(at);
    fence(Ordering::SeqCst);
    let mut woken = 0;
    while woken < n && bucket.count.load(Ordering::SeqCst) != 0 {
        let mut sleepers = bucket.lock();
        let Some(i) = sleepers.iter().position(|s| s.at == at && s.mask & mask != 0) else {
            break;
        };
        let Sleeper { flag, tid, .. } = sleepers.remove(i);
        // SAFETY: the sleeper cannot leave its wait before it has had this lock.
        let was = unsafe { (*flag).swap(WOKEN, Ordering::AcqRel) };
        drop(sleepers);
        bucket.count.fetch_sub(1, Ordering::Relaxed);
        // One that another of its words has woken already is no answer to this wake.
        if was != WOKEN {
            woken += 1;
            if let Some(direct) = direct() {
                if was == SLEEPS {
                    // SAFETY: a number; a thread that has ended since is not found.
                    counted(&ALERTED, || unsafe { (direct.alert)(tid as usize) });
                }
            } else if let Some(wake) = winapi::wake_by_address_single() {
                // SAFETY: the address is only a key here; nothing is read through it.
                unsafe { wake(flag.cast_mut().cast()) };
            }
        }
    }
    woken
}

pub(crate) fn has_waitv() -> bool {
    true
}
