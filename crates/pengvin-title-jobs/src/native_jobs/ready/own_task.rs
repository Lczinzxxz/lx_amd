//! A job of the title that waits for the task it is part of never ends: the task is done only after the job.
//! It happens when a script runs inside an entity's own update and a call in it (`FREEZE_ENTITY_POSITION`
//! on that entity, from the benchmark, a mod or the script hook) first waits for the entity's update.
//! The part of the task before the job is done and the part behind it has not begun, so there is nothing
//! to wait for: that one wait returns at once, every other goes to the title's own code.

use super::Job;
use pengvin_loader::detour::detour;
use std::cell::Cell;
use std::ptr;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

const WAIT: usize = 0x542_c600;
const WAIT_LEN: usize = 0x118;
const WAIT_BLAKE3: &str = "1d028173b6b4b4bd0ea8bf5413526f39708b1ea9eec2c8e41a483161e43d301c";
/// Five pushes, whole instructions and none relative.
const WAIT_HEAD: usize = 7;

/// The bodies of a task's jobs, and where in the job its task stands.
const PARTS: [(usize, usize); 5] = [
    (0x48b_4600, 0x20),
    (0x48b_4670, 0x20),
    (0x48b_47c0, 0x20),
    (0x48b_4840, 0x20),
    (0x48b_4960, 0x30),
];

type Wait = unsafe extern "win64" fn(*mut u8, *const u8, u8);

static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static BASE: AtomicUsize = AtomicUsize::new(0);
static PASSED: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static RUNNING: Cell<*const Job> = const { Cell::new(ptr::null()) };
}

/// Runs `body` as `job`'s, for the waits in it.
#[inline(always)]
pub(super) fn within<R>(job: *const Job, body: impl FnOnce() -> R) -> R {
    let before = RUNNING.replace(job);
    let result = body();
    RUNNING.set(before);
    result
}

unsafe fn task_of(job: *const Job, base: usize) -> *const u8 {
    if job.is_null() {
        return ptr::null();
    }
    let run = unsafe { (*job).run }.wrapping_sub(base);
    PARTS
        .iter()
        .find(|part| part.0 == run)
        .map_or(ptr::null(), |part| unsafe { job.byte_add(part.1).cast::<*const u8>().read() })
}

unsafe extern "win64" fn wait(scheduler: *mut u8, task: *const u8, stage: u8) {
    let own = unsafe { task_of(RUNNING.get(), BASE.load(Ordering::Relaxed)) };
    if !task.is_null() && own == task {
        let times = PASSED.fetch_add(1, Ordering::Relaxed) + 1;
        if times.is_power_of_two() {
            tracing::warn!(times, stage, "job queue: a job asked to wait for its own task, which would never end: passed by");
        }
        return;
    }
    unsafe {
        let original = std::mem::transmute::<usize, Wait>(ORIGINAL.load(Ordering::Acquire));
        original(scheduler, task, stage);
    }
}

pub(super) unsafe fn install(base: usize) {
    let at = base + WAIT;
    let code = unsafe { std::slice::from_raw_parts(at as *const u8, WAIT_LEN) };
    if blake3::hash(&pengvin_loader::title_code(code)).to_hex().as_str() != WAIT_BLAKE3 {
        tracing::warn!("job queue: a job's wait for its own task is not caught, instructions differ");
        return;
    }
    BASE.store(base, Ordering::Relaxed);
    let head = code[..WAIT_HEAD].to_vec();
    match unsafe { detour(at, &head, &[], wait as *const () as usize, &ORIGINAL) } {
        Ok(()) => tracing::info!("job queue: a job's wait for its own task is passed by"),
        Err(error) => tracing::warn!(%error, "job queue: a job's wait for its own task is not caught"),
    }
}
