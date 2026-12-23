//! The title's `Sleep`, passed to the host with the call's place in the
//! title noted for the frame's waits (`larp_gpu::framewaits`): its
//! polls sleep where its render thread ends a frame and where one of its
//! pools has run out, and only the place tells those apart.
#![allow(non_snake_case)]

use crate::{HleModule, hle_export, runtime};

/// `Sleep(ms)`: the return address is the place, and it is on the stack
/// only here, before any frame of ours.
#[unsafe(naked)]
extern "system" fn Sleep(_ms: u32) {
    core::arch::naked_asm!("mov rdx, [rsp]", "jmp {from}", from = sym sleep_from)
}

thread_local! {
    /// This thread's sleeps of 2 ms or less so far, and its processor time and the clock
    /// at the 100th.
    static SHORT: std::cell::Cell<(u32, u64, Option<std::time::Instant>)> =
        const { std::cell::Cell::new((0, 0, None)) };
}

/// The title paces its sound with threads that sleep 1 and 2 ms over and over and signal
/// the mixer between. A thread that has slept so 600 times and worked under 30 % of the time
/// between its 100th and 600th such sleep is taken for one of them: up to three are put in
/// Windows' class for sound threads (`LARP_SOUND_THREADS=1` only). A pacer that ends gives its
/// slot back ([`PacerSlot`], jaxe v2026.12.14.1: the title's loading screens have pacers of their
/// own, which end; they kept their slots, and the pacers of play found none); one that found every
/// slot taken is judged again after another 600 short sleeps, until it gets one.
fn pacer() {
    if !super::audio::sound_threads() {
        return;
    }
    let (n, cpu, at) = SHORT.get();
    if n > 600 {
        return;
    }
    let n = n + 1;
    if n == 100 {
        SHORT.set((n, thread_cpu(), Some(std::time::Instant::now())));
        return;
    }
    SHORT.set((n, cpu, at));
    if n != 600 {
        return;
    }
    let Some(at) = at else { return };
    let wall = (at.elapsed().as_nanos() / 100) as u64;
    let busy = thread_cpu().saturating_sub(cpu) * 100 / wall.max(1);
    let pacing = busy < 30;
    let class = pacing && take_slot();
    if pacing && !class {
        // Judged again once it has slept short another 600 times.
        SHORT.set((0, 0, None));
        let refused = REFUSED.get();
        REFUSED.set(refused + 1);
        if refused > 0 {
            // Said once, the first time.
            return;
        }
    }
    tracing::info!(busy_percent = busy, class, "a thread of the title sleeps 1 and 2 ms over and over");
}

/// The slots of [`sound_pacers`] in use: pacers in the sound class now.
static PACERS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A slot of [`PACERS`] the calling thread holds, with its task in the sound class: when the thread
/// ends, the thread leaves the class and the slot is free for the next pacer.
struct PacerSlot(usize);

impl Drop for PacerSlot {
    fn drop(&mut self) {
        super::audio::leave_sound_class(self.0);
        PACERS.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

thread_local! {
    /// The slot this thread holds, if any.
    static SLOT: std::cell::RefCell<Option<PacerSlot>> = const { std::cell::RefCell::new(None) };
    /// Times this thread was taken for a pacer and found no free slot.
    static REFUSED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Takes a free slot of [`sound_pacers`] for the calling thread and puts it in the sound class;
/// false if none is free or Windows refused.
fn take_slot() -> bool {
    use std::sync::atomic::Ordering;
    let max = sound_pacers();
    if PACERS
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < max).then_some(n + 1))
        .is_err()
    {
        return false;
    }
    match super::audio::sound_class_task() {
        Some(task) => {
            SLOT.with_borrow_mut(|slot| *slot = Some(PacerSlot(task)));
            true
        }
        None => {
            PACERS.fetch_sub(1, Ordering::AcqRel);
            false
        }
    }
}

/// The most pacing threads [`pacer`] puts in the sound class: `LARP_SOUND_PACERS=<1..32>`, three
/// when unset or not a number.
fn sound_pacers() -> u32 {
    static MAX: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MAX.get_or_init(|| parse_sound_pacers(std::env::var("LARP_SOUND_PACERS").ok().as_deref()))
}

/// [`sound_pacers`] of the switch's value.
fn parse_sound_pacers(value: Option<&str>) -> u32 {
    value.and_then(|v| v.trim().parse::<u32>().ok()).filter(|&n| n >= 1).map_or(3, |n| n.min(32))
}

#[cfg(test)]
mod pacer_tests {
    use super::parse_sound_pacers;

    #[test]
    fn the_number_of_pacers_is_three_unless_asked_otherwise() {
        assert_eq!(parse_sound_pacers(None), 3);
        assert_eq!(parse_sound_pacers(Some("x")), 3);
        assert_eq!(parse_sound_pacers(Some("0")), 3);
        assert_eq!(parse_sound_pacers(Some(" 5 ")), 5);
        assert_eq!(parse_sound_pacers(Some("99")), 32);
    }
}

/// The calling thread's processor time, in 100 ns.
fn thread_cpu() -> u64 {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut born, mut gone, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: the current thread's times into the four.
    unsafe { GetThreadTimes(GetCurrentThread(), &mut born, &mut gone, &mut kernel, &mut user) };
    let ticks = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    ticks(kernel) + ticks(user)
}

/// `Sleep(ms)` called from `caller`.
extern "system" fn sleep_from(ms: u32, caller: usize) {
    // An offset past the image's end is a caller above the title, and
    // reads as one.
    let place = runtime::main_image().and_then(|base| caller.checked_sub(base)).unwrap_or(0);
    if ms <= 2 {
        pacer();
    }
    // SAFETY: plain wait.
    larp_gpu::framewaits::title_sleep(place, ms, || unsafe { windows_sys::Win32::System::Threading::Sleep(ms) });
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "waits",
        dlls: &["kernel32.dll", "kernelbase.dll", "api-ms-win-core-synch-*"],
        exports: vec![hle_export!(Sleep)],
    }
}
