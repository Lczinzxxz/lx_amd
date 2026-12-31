//! The phone's page keys from the PengVIn host and the phone comms hooks that go through the game
//! UI api (port/phone_social_platform.hpp), against a fake host and api
//! (tests/phone_social_host.cpp).

use std::ffi::{CStr, CString, c_char};

unsafe extern "C" {
    fn vise_phone_social_test(name: *const c_char) -> *const c_char;
}

fn run(case: &str) {
    let name = CString::new(case).unwrap();
    let failure = unsafe { vise_phone_social_test(name.as_ptr()) };
    if !failure.is_null() {
        let why = unsafe { CStr::from_ptr(failure) }.to_string_lossy();
        panic!("{case}: {why}");
    }
}

#[test]
fn the_pad_gives_xinput_dpad_bits_and_left_stick() {
    run("pad_maps_dpad_and_left_stick_as_xinput");
}

#[test]
fn the_pad_read_last_is_kept_and_the_next_one_found() {
    run("pad_keeps_the_slot_read_last_and_finds_the_next");
}

#[test]
fn keys_and_window_focus_come_from_the_host() {
    run("keys_and_window_come_from_the_host");
}

#[test]
fn feed_posts_go_through_the_game_ui_api() {
    run("feed_posts_through_the_api");
}

#[test]
fn call_screens_go_through_the_game_ui_api() {
    run("call_screens_go_through_the_api");
}

#[test]
fn notifications_become_a_card_without_the_phones_own() {
    run("notifications_fall_back_to_a_card");
}
