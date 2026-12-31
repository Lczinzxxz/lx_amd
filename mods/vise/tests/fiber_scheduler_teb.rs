#![cfg(target_os = "linux")]
//! Regression test verifying `vise::core::FiberScheduler` swaps Win64 TEB stack bounds
//! (`gs:[0x08]` StackBase / `gs:[0x10]` StackLimit) to the active fiber stack on Linux x86_64
//! and restores them on yield, normal finish, and caught C++ exceptions.
#![cfg(unix)]

use std::ffi::{CStr, c_char};

unsafe extern "C" {
    fn vise_fiber_scheduler_teb_test() -> *const c_char;
}

#[test]
fn fiber_scheduler_swaps_and_restores_teb_stack_bounds() {
    let failure = unsafe { vise_fiber_scheduler_teb_test() };
    if !failure.is_null() {
        let why = unsafe { CStr::from_ptr(failure) }.to_string_lossy();
        panic!("fiber_scheduler TEB test failed: {why}");
    }
}
