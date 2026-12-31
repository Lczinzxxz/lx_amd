//! `dev.gpu.start_heaps_on_demand`: the title's three start heaps get their memory where something
//! is placed (`pengvin_hle::start_heaps`).

use pengvin_game::hooks::StartHeaps;
use pengvin_loader::replace::{Entry, ReplaceError, replace_all};

/// # Safety
/// `base` is the mapped retail image, whose bytes `hooks` was checked against
/// (`pengvin_game::hooks::for_build`), and no title thread has run yet.
pub unsafe fn place(base: usize, hooks: &StartHeaps) -> Result<(), ReplaceError> {
    use pengvin_hle::start_heaps;
    let entry = Entry {
        name: "start_heaps.allocate",
        at: base + hooks.allocate.rva,
        expected: hooks.allocate.entry,
        with: start_heaps::allocate as *const () as usize,
    };
    // SAFETY: as this function's contract; the stand-in has the signature of what it replaces and
    // lives for the process.
    unsafe { replace_all(&[entry], &[]) }?;
    // Only now: a heap left to the stand-in would otherwise have nothing that backs it.
    start_heaps::set_title(start_heaps::Title {
        allocate: base + hooks.allocation(),
        lock: base + hooks.lock.rva,
        unlock: base + hooks.unlock.rva,
    });
    Ok(())
}
