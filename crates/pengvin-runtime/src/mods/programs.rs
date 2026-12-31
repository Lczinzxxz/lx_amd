//! The programs table (ABI v1.4): programs started for mods by [`pengvin_linux::programs`]'s
//! helper, which [`start`] starts before the title cuts its network, or else as mods load,
//! before the card opens.

use std::ffi::CStr;
#[cfg(unix)]
use std::ffi::OsStr;
#[cfg(unix)]
use std::os::fd::{BorrowedFd, IntoRawFd};
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::path::Path;
#[cfg(unix)]
use std::sync::OnceLock;

#[cfg(unix)]
use pengvin_linux::programs::{HELPER, Helper, MOST_EXTRA, OFFLINE};
use pengvin_mod::programs::{ProgramRun, ProgramStarted};

#[cfg(unix)]
static STARTED: OnceLock<Option<Helper>> = OnceLock::new();

/// The most arguments a program may have, its name counted.
const MOST_ARGS: u32 = 4096;

/// Starts the helper: this program again, as [`HELPER`], and [`OFFLINE`] unless a mod to load
/// asked for the network. Once; a helper that cannot start leaves `run` answering `ENOSYS`.
#[cfg(unix)]
pub(super) fn start(network: bool) {
    let args: &[&str] = if network { &[HELPER] } else { &[HELPER, OFFLINE] };
    STARTED.get_or_init(|| match Helper::start(Path::new("/proc/self/exe"), args) {
        Ok(helper) => Some(helper),
        Err(why) => {
            tracing::warn!("mods: programs cannot be started for mods: {why}");
            None
        }
    });
}

/// Starts the program `run` names and fills `started`. 0 or an errno: `EACCES` for the network
/// asked for by a mod whose package did not.
#[cfg(unix)]
pub(super) unsafe extern "C" fn run(ctx: usize, run: *const ProgramRun, started: *mut ProgramStarted) -> i32 {
    if run.is_null() || started.is_null() {
        return libc::EINVAL;
    }
    // SAFETY: the mod lends tables that start with their `size`, for this call only.
    let (run_size, started_size) = unsafe {
        (
            run.cast::<u32>().read_unaligned(),
            started.cast::<u32>().read_unaligned(),
        )
    };
    if run_size < ProgramRun::SIZE_V1_4 || started_size < ProgramStarted::SIZE_V1_4 {
        return libc::EINVAL;
    }
    // SAFETY: `size` says the v1.4 fields are there.
    let r = unsafe { run.read_unaligned() };
    if r.argc == 0
        || r.argc > MOST_ARGS
        || r.argv.is_null()
        || r.extra as usize > MOST_EXTRA
        || r.flags & !ProgramRun::NETWORK != 0
    {
        return libc::EINVAL;
    }
    if r.flags & ProgramRun::NETWORK != 0 && ctx == 0 {
        return libc::EACCES;
    }
    let Some(Some(helper)) = STARTED.get() else {
        return libc::ENOSYS;
    };
    // SAFETY: the mod lends `argc` strings, each ended by a NUL, for this call.
    let pointers = unsafe { std::slice::from_raw_parts(r.argv, r.argc as usize) };
    if pointers.iter().any(|p| p.is_null()) {
        return libc::EINVAL;
    }
    // SAFETY: as above.
    let argv: Vec<&OsStr> = pointers
        .iter()
        .map(|&p| OsStr::from_bytes(unsafe { CStr::from_ptr(p) }.to_bytes()))
        .collect();
    // SAFETY: the mod lends its input descriptor, open, for this call.
    let input = (r.input >= 0).then(|| unsafe { BorrowedFd::borrow_raw(r.input) });
    let network = r.flags == ProgramRun::NETWORK;
    let program = match helper.run(&argv, input, r.extra as usize, network) {
        Ok(program) => program,
        Err(e) => return e.raw_os_error().unwrap_or(libc::EIO),
    };
    let mut extra = [-1; 8];
    for (slot, file) in extra.iter_mut().zip(program.extra) {
        *slot = file.into_raw_fd();
    }
    // SAFETY: `started` holds at least the v1.4 fields; the descriptors become the mod's.
    unsafe {
        let started = &mut *started;
        started.pid = program.pid;
        started.output = program.output.into_raw_fd();
        started.errors = program.errors.into_raw_fd();
        started.extra = extra;
    }
    0
}

/// Programs start from the title's own process on Windows: no helper.
#[cfg(windows)]
pub(super) fn start(_network: bool) {}

/// As on Linux, but `started` holds handles, which fit an `i32`, and a program is not cut off from the
/// network: only a mod whose package says so may ask for it.
#[cfg(windows)]
pub(super) unsafe extern "C" fn run(ctx: usize, run: *const ProgramRun, started: *mut ProgramStarted) -> i32 {
    use pengvin_linux::programs;
    use std::os::windows::io::{BorrowedHandle, IntoRawHandle};
    if run.is_null() || started.is_null() {
        return libc::EINVAL;
    }
    // SAFETY: the mod lends tables that start with their `size`, for this call only.
    let (run_size, started_size) = unsafe { (run.cast::<u32>().read_unaligned(), started.cast::<u32>().read_unaligned()) };
    if run_size < ProgramRun::SIZE_V1_4 || started_size < ProgramStarted::SIZE_V1_4 {
        return libc::EINVAL;
    }
    // SAFETY: `size` says the v1.4 fields are there.
    let r = unsafe { run.read_unaligned() };
    if r.argc == 0
        || r.argc > MOST_ARGS
        || r.argv.is_null()
        || r.extra as usize > programs::MOST_EXTRA
        || r.flags & !ProgramRun::NETWORK != 0
    {
        return libc::EINVAL;
    }
    if r.flags & ProgramRun::NETWORK != 0 && ctx == 0 {
        return libc::EACCES;
    }
    // SAFETY: the mod lends `argc` strings, each ended by a NUL, for this call.
    let pointers = unsafe { std::slice::from_raw_parts(r.argv, r.argc as usize) };
    if pointers.iter().any(|p| p.is_null()) {
        return libc::EINVAL;
    }
    // SAFETY: as above.
    let Ok(argv) = pointers.iter().map(|&p| unsafe { CStr::from_ptr(p) }.to_str()).collect::<Result<Vec<_>, _>>() else {
        return libc::EINVAL;
    };
    // SAFETY: the mod lends its input handle, open, for this call.
    let input = (r.input >= 0).then(|| unsafe { BorrowedHandle::borrow_raw(r.input as isize as *mut _) });
    let program = match programs::run(&argv, input, r.extra as usize) {
        Ok(program) => program,
        Err(e) => return e.raw_os_error().unwrap_or(libc::EIO),
    };
    // Windows keeps handles to 32 bits that mean something.
    let given = |file: std::fs::File| file.into_raw_handle() as isize as i32;
    let mut extra = [-1; 8];
    for (slot, file) in extra.iter_mut().zip(program.extra) {
        *slot = given(file);
    }
    // SAFETY: `started` holds at least the v1.4 fields; the handles become the mod's.
    unsafe {
        let started = &mut *started;
        started.pid = program.pid;
        started.output = given(program.output);
        started.errors = given(program.errors);
        started.extra = extra;
    }
    0
}
