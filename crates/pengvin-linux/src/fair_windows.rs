//! A thread behind the others still gets a turn now and then while the processor is full.
//!
//! Linux gives the lowest priority one or two percent of a busy processor. Windows gives it nothing for about four
//! seconds, whoever waits for a lock it holds: the title stood still for five to seven seconds at a time on a PC whose
//! processor was full. So the threads put below normal are looked at every [`TICK`]: one that has not moved for
//! [`STILL`] runs as the others do until it has moved, for a tick at least.
//!
//! One that sleeps cannot be told from one that waits for its turn: it is raised too, and is put back as soon as it runs.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, Once};
use std::time::Duration;

use crate::winapi;

const TICK: Duration = Duration::from_millis(10);
/// Ticks without a move before a thread is raised.
const STILL: u32 = 10;

struct Low {
    tid: u32,
    handle: usize,
    wanted: i32,
    cycles: u64,
    still: u32,
    raised: bool,
}

static LOW: Mutex<Vec<Low>> = Mutex::new(Vec::new());
/// Threads that moved within a tick of being raised, and that after at least [`STILL`] without a turn.
static HELPED: AtomicU32 = AtomicU32::new(0);

fn low() -> MutexGuard<'static, Vec<Low>> {
    LOW.lock().unwrap_or_else(|e| e.into_inner())
}

/// (Test) `PENGVIN_TEST_FAIR=0` leaves the threads to Windows.
fn on() -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var_os("PENGVIN_TEST_FAIR").is_none_or(|asked| asked != "0"));
    *ON
}

fn cycles(handle: usize) -> u64 {
    let mut cycles = 0;
    // SAFETY: a thread handle of ours, and a local to write to.
    unsafe { winapi::QueryThreadCycleTime(handle as winapi::HANDLE, &mut cycles) };
    cycles
}

fn set(handle: usize, priority: i32) {
    // SAFETY: a thread handle of ours.
    unsafe { winapi::SetThreadPriority(handle as winapi::HANDLE, priority) };
}

fn close(low: &Low) {
    // SAFETY: the handle was opened by `note` and is dropped with its entry.
    unsafe { winapi::CloseHandle(low.handle as winapi::HANDLE) };
}

/// Sets the priority of the thread `tid`, which is to be looked after if it is below normal.
/// False where the thread cannot be opened.
pub(crate) fn note(tid: u32, priority: i32) -> bool {
    if !on() {
        return false;
    }
    let mut all = low();
    if let Some(at) = all.iter().position(|low| low.tid == tid) {
        close(&all.swap_remove(at));
    }
    if priority >= winapi::THREAD_PRIORITY_NORMAL {
        return false;
    }
    const ACCESS: u32 = winapi::THREAD_QUERY_LIMITED_INFORMATION | winapi::THREAD_SET_LIMITED_INFORMATION | 0x0010_0000;
    // SAFETY: a plain call; the handle is kept with the entry.
    let handle = unsafe { winapi::OpenThread(ACCESS, winapi::FALSE, tid) } as usize;
    if handle == 0 {
        return false;
    }
    set(handle, priority);
    all.push(Low { tid, handle, wanted: priority, cycles: cycles(handle), still: 0, raised: false });
    drop(all);
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("pengvin-fair".into()).stack_size(64 << 10).spawn(watch);
    });
    true
}

/// The priority asked for, while the thread may be raised.
pub(crate) fn wanted(tid: u32) -> Option<i32> {
    low().iter().find(|low| low.tid == tid).map(|low| low.wanted)
}

/// How often a raised thread moved at once.
pub fn helped() -> u32 {
    HELPED.load(Ordering::Relaxed)
}

fn watch() {
    // SAFETY: the pseudo handle of this thread.
    unsafe { winapi::SetThreadPriority(winapi::GetCurrentThread(), winapi::THREAD_PRIORITY_TIME_CRITICAL) };
    let mut tick = 0u32;
    loop {
        std::thread::sleep(TICK);
        tick = tick.wrapping_add(1);
        let mut all = low();
        if tick.is_multiple_of(100) {
            all.retain(|low| {
                // SAFETY: a thread handle of ours; signaled once the thread has ended.
                let ended = unsafe { winapi::WaitForSingleObject(low.handle as winapi::HANDLE, 0) } == 0;
                if ended {
                    close(low);
                }
                !ended
            });
        }
        for low in all.iter_mut() {
            let now = cycles(low.handle);
            let moved = std::mem::replace(&mut low.cycles, now) != now;
            if low.raised && moved {
                set(low.handle, low.wanted);
                (low.raised, low.still) = (false, 0);
                HELPED.fetch_add(1, Ordering::Relaxed);
            } else if moved {
                low.still = 0;
            } else if !low.raised {
                low.still += 1;
                if low.still >= STILL {
                    set(low.handle, winapi::THREAD_PRIORITY_NORMAL);
                    low.raised = true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::time::Instant;

    /// On one processor another thread keeps busy: the low one still ends its bit of work soon.
    #[test]
    fn a_low_thread_gets_its_turn_on_a_full_processor() {
        let over = Arc::new(AtomicBool::new(false));
        let pin = || {
            // SAFETY: the pseudo handle of the calling thread.
            unsafe { winapi::SetThreadAffinityMask(winapi::GetCurrentThread(), 1) };
        };
        let busy = std::thread::spawn({
            let over = over.clone();
            move || {
                pin();
                while !over.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            }
        });
        let took = std::thread::spawn(move || {
            crate::sys::set_priority(0, 19).unwrap();
            pin();
            let started = Instant::now();
            for _ in 0..5 {
                std::thread::yield_now();
                std::hint::black_box((0..10_000).sum::<u64>());
            }
            started.elapsed()
        })
        .join()
        .unwrap();
        over.store(true, Ordering::Relaxed);
        busy.join().unwrap();
        assert!(took < Duration::from_millis(1500), "{took:?}");
    }
}
