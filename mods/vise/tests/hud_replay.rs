//! Which HUD sprites a tick leaves to draw again (port/hud_replay.hpp), over whole frames of a title that shows a
//! sprite for one frame (tests/hud_replay_tests.cpp).

use std::ffi::{CStr, CString, c_char};

unsafe extern "C" {
    fn vise_hud_replay_test(name: *const c_char) -> *const c_char;
}

fn run(case: &str) {
    let name = CString::new(case).unwrap();
    let failure = unsafe { vise_hud_replay_test(name.as_ptr()) };
    if !failure.is_null() {
        let why = unsafe { CStr::from_ptr(failure) }.to_string_lossy();
        panic!("{case}: {why}");
    }
}

#[test]
fn a_hud_shows_once_in_every_frame_at_a_fixed_cadence() {
    run("fixed_cadence_never_blinks");
}

#[test]
fn a_replay_between_the_ticks_of_a_fixed_cadence_is_no_missed_frame() {
    run("only_missed_frames_are_counted");
}

#[test]
fn a_closed_hud_is_gone_after_the_tick_that_closed_it() {
    run("closed_hud_is_gone");
}

#[test]
fn a_dispatch_in_a_frames_second_tick_still_counts() {
    run("late_dispatch_counts");
}

#[test]
fn a_second_dispatch_in_a_frame_keeps_the_firsts_sprites() {
    run("second_dispatch_keeps_the_first");
}

#[test]
fn a_frame_the_observer_replayed_is_not_drawn_again() {
    run("observer_replay_is_not_repeated");
}

#[test]
fn out_of_phase_loader_and_real_frames_never_blink() {
    run("observer_out_of_phase_never_blinks");
}

#[test]
fn observer_gap_limit_and_wraparound() {
    run("observer_respects_gap_and_wraparound");
}
