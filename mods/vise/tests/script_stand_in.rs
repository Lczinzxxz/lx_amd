//! Which script of the title the work runs in when the title does not find the elected one (port/script_stand_in.hpp).

use std::ffi::{CStr, CString, c_char};

unsafe extern "C" {
    fn vise_script_stand_in_test(name: *const c_char) -> *const c_char;
}

fn run(case: &str) {
    let name = CString::new(case).unwrap();
    let failure = unsafe { vise_script_stand_in_test(name.as_ptr()) };
    if !failure.is_null() {
        let why = unsafe { CStr::from_ptr(failure) }.to_string_lossy();
        panic!("{case}: {why}");
    }
}

#[test]
fn found_is_left_alone() {
    run("found_is_left_alone");
}

#[test]
fn never_found_gets_steadiest() {
    run("never_found_gets_steadiest");
}

#[test]
fn short_wait_returns() {
    run("short_wait_returns");
}

#[test]
fn keeps_stand_in() {
    run("keeps_stand_in");
}

#[test]
fn ended_replaced() {
    run("ended_replaced");
}

#[test]
fn ended_back_to_elected() {
    run("ended_back_to_elected");
}

#[test]
fn not_found_any_more_replaced() {
    run("not_found_any_more_replaced");
}
