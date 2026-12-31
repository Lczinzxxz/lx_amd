//! The update reminder (port/update_reminder_platform.cpp, core_dll.cpp 0.9.7's UpdateCheckSession,
//! set_update_reminder_native and draw_outdated_release_watermark on PengVIn's http.get and the HUD draw
//! API) against a fake host http table and draw API (tests/update_reminder_tests.cpp).

use std::ffi::{CStr, CString, c_char};

unsafe extern "C" {
    fn vise_update_reminder_test(name: *const c_char) -> *const c_char;
}

fn run(case: &str) {
    let name = CString::new(case).unwrap();
    let failure = unsafe { vise_update_reminder_test(name.as_ptr()) };
    if !failure.is_null() {
        let why = unsafe { CStr::from_ptr(failure) }.to_string_lossy();
        panic!("{case}: {why}");
    }
}

#[test]
fn the_request_is_upstreams_url_headers_and_timeouts() {
    run("request_matches_upstream");
}

#[test]
fn the_user_agent_takes_64_bytes_of_the_version() {
    run("request_version_cut_at_64");
}

#[test]
fn start_sends_one_get() {
    run("start_sends_one_get");
}

#[test]
fn a_newer_release_shows_the_watermark() {
    run("newer_release_shows_watermark");
}

#[test]
fn the_same_release_stays_hidden() {
    run("same_release_stays_hidden");
}

#[test]
fn errors_statuses_and_bodies_without_a_tag_record_a_failed_check() {
    run("failed_answers_record_a_failed_check");
}

#[test]
fn a_tag_is_applied_as_upstream_parses_it() {
    run("applied_answer_records_the_tag");
}

#[test]
fn an_answer_while_stopping_is_dropped() {
    run("stopping_drops_the_answer");
}

#[test]
fn a_failed_get_through_the_session_records_a_failed_check() {
    run("session_failure_records_a_failed_check");
}

#[test]
fn a_refused_get_records_a_failed_check() {
    run("refused_get_records_a_failed_check");
}

#[test]
fn a_host_without_http_records_a_failed_check() {
    run("no_http_table_records_a_failed_check");
}

#[test]
fn a_disabled_reminder_waits_for_the_native() {
    run("disabled_waits_for_the_native");
}

#[test]
fn without_the_overlay_nothing_is_fetched() {
    run("overlay_off_never_fetches");
}

#[test]
fn stop_cancels_the_get() {
    run("stop_cancels_the_get");
}

#[test]
fn the_watermark_sits_where_imgui_puts_it() {
    run("layout_matches_imgui");
}

#[test]
fn the_watermark_is_two_grey_lines_at_16_px() {
    run("watermark_draws_two_grey_lines");
}

#[test]
fn the_watermark_is_hidden_unless_outdated_and_enabled() {
    run("watermark_hidden_unless_outdated");
}
