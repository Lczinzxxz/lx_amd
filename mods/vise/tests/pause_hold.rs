//! When scripts and plugins wait because the game is paused (port/pause_hold.hpp).

use std::ffi::{CStr, CString, c_char};

unsafe extern "C" {
    fn vise_pause_hold_test(name: *const c_char) -> *const c_char;
}

fn run(case: &str) {
    let name = CString::new(case).unwrap();
    let failure = unsafe { vise_pause_hold_test(name.as_ptr()) };
    if !failure.is_null() {
        let why = unsafe { CStr::from_ptr(failure) }.to_string_lossy();
        panic!("{case}: {why}");
    }
}

#[test]
fn play_is_not_held() {
    run("play_is_not_held");
}

#[test]
fn still_timer_alone_is_not_held() {
    run("still_timer_alone_is_not_held");
}

#[test]
fn menu_holds() {
    run("menu_holds");
}

#[test]
fn hidden_menu_page_holds() {
    run("hidden_menu_page_holds");
}

#[test]
fn resume_ends_at_once() {
    run("resume_ends_at_once");
}

#[test]
fn loaded_save_ends_it() {
    run("loaded_save_ends_it");
}
