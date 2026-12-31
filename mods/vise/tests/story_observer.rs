//! Per-frame non-story thread filtering for Story Flow script-observer probes (port/story_observer.hpp).

use std::ffi::{CStr, CString, c_char};

unsafe extern "C" {
    fn vise_story_observer_test(name: *const c_char) -> *const c_char;
}

fn run(case: &str) {
    let name = CString::new(case).unwrap();
    let failure = unsafe { vise_story_observer_test(name.as_ptr()) };
    if !failure.is_null() {
        let why = unsafe { CStr::from_ptr(failure) }.to_string_lossy();
        panic!("{case}: {why}");
    }
}

#[test]
fn deduplicates_rejected_non_story_threads_within_a_frame() {
    run("dedups_rejected_non_story_within_frame");
}

#[test]
fn story_thread_is_never_throttled_across_same_frame_visits() {
    run("story_thread_never_throttled");
}

#[test]
fn early_return_without_rejection_is_reprobed_in_same_frame() {
    run("early_return_reprobed_same_frame");
}

#[test]
fn probes_threads_again_on_the_next_frame() {
    run("resets_on_new_frame");
}

#[test]
fn reset_allows_reprobing_in_the_same_frame() {
    run("reset_clears_same_frame");
}

#[test]
fn overflow_threads_past_capacity_are_still_probed() {
    run("overflow_still_probes");
}
