use std::sync::OnceLock;
use std::time::Duration;

use crate::winapi;

fn qpc_freq() -> u64 {
    static FREQ: OnceLock<u64> = OnceLock::new();
    *FREQ.get_or_init(|| {
        let mut f = 0i64;
        // SAFETY: valid out-pointer; QPF always succeeds on Windows XP+.
        unsafe { winapi::QueryPerformanceFrequency(&mut f) };
        (f as u64).max(1)
    })
}

pub fn qpc_raw() -> u64 {
    let mut c = 0i64;
    // SAFETY: valid out-pointer; QPC always succeeds on Windows XP+.
    unsafe { winapi::QueryPerformanceCounter(&mut c) };
    c.max(0) as u64
}

pub fn qpc_to_duration(ticks: u64) -> Duration {
    let freq = u128::from(qpc_freq());
    let ticks = u128::from(ticks);
    let secs = ticks / freq;
    let rem = ticks % freq;
    let nanos = (rem * 1_000_000_000) / freq;
    Duration::new(secs as u64, nanos as u32)
}

pub fn monotonic() -> Duration {
    qpc_to_duration(qpc_raw())
}

pub fn monotonic_raw() -> Duration {
    monotonic()
}

pub fn wall() -> Duration {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
}

/// When a wait or sleep ends: never, or at an absolute time on [`monotonic`] or [`wall`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deadline {
    Never,
    Monotonic(Duration),
    Realtime(Duration),
}

/// What [`crate::futex::wait_any`] takes for a deadline.
pub(crate) fn timespec(at: Duration) -> Duration {
    at
}

impl Deadline {
    /// What is left in Windows' units of 100 ns, rounded up; `None` without an end.
    pub(crate) fn remaining_ticks(self) -> Option<i64> {
        let (now, target) = match self {
            Deadline::Never => return None,
            Deadline::Monotonic(at) => (monotonic(), at),
            Deadline::Realtime(at) => (wall(), at),
        };
        Some(target.saturating_sub(now).as_nanos().div_ceil(100).min(i64::MAX as u128) as i64)
    }

    pub(crate) fn remaining_ms(self) -> u32 {
        let now = match self {
            Deadline::Never => return winapi::INFINITE,
            Deadline::Monotonic(_) => monotonic(),
            Deadline::Realtime(_) => wall(),
        };
        let target = match self {
            Deadline::Never => unreachable!(),
            Deadline::Monotonic(d) | Deadline::Realtime(d) => d,
        };
        if target <= now {
            return 0;
        }
        let rem = target - now;
        // Rounded up: a wait must not end before its time.
        rem.as_nanos().div_ceil(1_000_000).min(u128::from(winapi::INFINITE - 1)) as u32
    }
}

thread_local! {
    static HI_RES_TIMER: winapi::HANDLE = {
        if let Some(create) = winapi::create_waitable_timer_ex_w() {
            // SAFETY: creates a per-thread anonymous high-resolution waitable timer.
            let h = unsafe {
                create(
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    winapi::CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    winapi::TIMER_ALL_ACCESS,
                )
            };
            if !h.is_null() {
                h
            } else {
                // SAFETY: fallback to standard resolution timer.
                unsafe {
                    create(
                        std::ptr::null_mut(),
                        std::ptr::null(),
                        0,
                        winapi::TIMER_ALL_ACCESS,
                    )
                }
            }
        } else {
            std::ptr::null_mut()
        }
    };
}

/// Sleeps until `deadline`; [`Deadline::Never`] never returns.
pub fn sleep_until(deadline: Deadline) {
    let target = match deadline {
        Deadline::Never => loop {
            sleep(Duration::from_secs(3_600));
        },
        Deadline::Monotonic(at) => at,
        Deadline::Realtime(at) => {
            let now_w = wall();
            if at <= now_w {
                return;
            }
            monotonic().saturating_add(at - now_w)
        }
    };
    const SPIN_TAIL: Duration = Duration::from_micros(200);
    loop {
        let now = monotonic();
        if now >= target {
            return;
        }
        let rem = target - now;
        if rem > SPIN_TAIL {
            let coarse = rem - SPIN_TAIL;
            let slept = HI_RES_TIMER.with(|&h| {
                if h.is_null() {
                    return false;
                }
                let due_100ns = -((coarse.as_nanos() / 100).max(1) as i64);
                // SAFETY: `h` is a valid thread-local waitable timer handle.
                unsafe {
                    if winapi::SetWaitableTimer(
                        h,
                        &due_100ns,
                        0,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        winapi::FALSE,
                    ) == 0
                    {
                        return false;
                    }
                    winapi::WaitForSingleObject(h, winapi::INFINITE);
                }
                true
            });
            if !slept {
                let ms = (coarse.as_millis() as u32).max(1);
                // SAFETY: Sleep takes a millisecond count.
                unsafe { winapi::Sleep(ms) };
            }
        } else {
            std::hint::spin_loop();
        }
    }
}

pub fn sleep(span: Duration) {
    sleep_until(Deadline::Monotonic(monotonic().saturating_add(span)));
}
