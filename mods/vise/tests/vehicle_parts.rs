//! Unit tests for ViceHook's vehicle_parts_snapshot (cap bounds, null size query, pending add/remove).

use std::ffi::{CStr, CString, c_char};

unsafe extern "C" {
    fn vise_vehicle_parts_test(name: *const c_char) -> *const c_char;
}

fn run(case: &str) {
    let name = CString::new(case).unwrap();
    let failure = unsafe { vise_vehicle_parts_test(name.as_ptr()) };
    if !failure.is_null() {
        let why = unsafe { CStr::from_ptr(failure) }.to_string_lossy();
        panic!("{case}: {why}");
    }
}

#[test]
fn small_cap_does_not_overflow_and_returns_total() {
    run("small_cap_does_not_overflow_and_returns_total");
}

#[test]
fn null_buffer_size_query_returns_total() {
    run("null_buffer_size_query_returns_total");
}
