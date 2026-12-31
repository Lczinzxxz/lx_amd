//! Regression test for `game_ui_map_sprite_lookup` forwarding stock keys to the title's lookup
//! using the title's Windows x64 ABI (`VISE_GAME_CALL` / `ms_abi`).

use std::ffi::{CStr, CString, c_char};
use std::sync::{Mutex, PoisonError};

unsafe extern "C" {
    fn vise_host_sprite_budget_test() -> bool;
    fn vise_map_sprite_lookup_test(name: *const c_char) -> *const c_char;
}

/// The cases share the C++ side's lookup, counters and failure text, so they run one at a time.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn run(case: &str) {
    // Held until the failure text is read. A case that failed does not fail the other.
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let name = CString::new(case).unwrap();
    let failure = unsafe { vise_map_sprite_lookup_test(name.as_ptr()) };
    if !failure.is_null() {
        let why = unsafe { CStr::from_ptr(failure) }.to_string_lossy();
        panic!("{case}: {why}");
    }
}

#[test]
fn forwards_stock_key_under_ms_abi_when_idle() {
    run("forwards_stock_key_under_ms_abi_when_idle");
}

#[test]
fn forwards_unswapped_stock_key_when_swaps_are_live() {
    run("forwards_unswapped_stock_key_when_swaps_are_live");
}

#[test]
fn counts_successful_host_sprite_draws_only() {
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    assert!(unsafe { vise_host_sprite_budget_test() });
}

#[test]
fn settings_to_text_preserves_original_return_value() {
    run("settings_to_text_preserves_original_return_value");
}
