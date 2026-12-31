//! The QoL worker's decisions (port/qol_logic.hpp; upstream qol_worker.cpp 0.9.7's rules on the host's
//! calls): controller vs keyboard/mouse activity, the cursor's state, the title screen's sample grid and
//! colour test, and the skip's try/timing state machine (tests/qol_tests.cpp).

use std::ffi::{CStr, CString, c_char};

unsafe extern "C" {
    fn vise_qol_test(name: *const c_char) -> *const c_char;
}

fn run(case: &str) {
    let name = CString::new(case).unwrap();
    let failure = unsafe { vise_qol_test(name.as_ptr()) };
    if !failure.is_null() {
        let why = unsafe { CStr::from_ptr(failure) }.to_string_lossy();
        panic!("{case}: {why}");
    }
}

#[test]
fn pad_activity_is_quantized_as_upstreams_xinput_reader() {
    run("pad_signature_quantizes_as_xinput");
}

#[test]
fn keyboard_and_mouse_activity_counts_input_only() {
    run("kbm_counter_counts_input_only");
}

#[test]
fn the_cursor_hides_while_the_pad_was_used_last() {
    run("activity_follows_the_last_device");
}

#[test]
fn the_host_is_told_only_when_the_cursor_changes() {
    run("cursor_is_told_only_on_change");
}

#[test]
fn the_title_screen_is_sampled_on_upstreams_grid() {
    run("title_points_are_upstreams_grid");
}

#[test]
fn the_title_screen_needs_seven_of_nine_points() {
    run("title_colour_needs_seven_of_nine");
}

#[test]
fn skip_tries_follow_upstreams_timing() {
    run("title_tries_follow_upstreams_timing");
}

#[test]
fn without_the_pad_route_every_try_taps_keys() {
    run("title_without_pad_filter_taps_keys");
}

#[test]
fn skip_tries_are_capped_and_the_flat_wait_restarts() {
    run("title_tries_are_capped_and_flat_restarts");
}

#[test]
fn the_watcher_gives_up_after_three_minutes() {
    run("title_gives_up_after_three_minutes");
}

#[test]
fn the_pad_a_press_is_held_until_due() {
    run("pad_pulse_holds_a_until_due");
}
