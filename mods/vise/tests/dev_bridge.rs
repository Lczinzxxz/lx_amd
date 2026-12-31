#![cfg(target_os = "linux")]
//! VISE's DevBridge (upstream's HTTP server with port/dev_bridge_platform.cpp) against a fake host
//! (tests/dev_bridge_host.cpp), over real HTTP on 127.0.0.1.
#![cfg(unix)]

use std::ffi::{CStr, CString, c_char};

unsafe extern "C" {
    fn vise_dev_bridge_test(name: *const c_char) -> *const c_char;
}

fn run(case: &str) {
    let name = CString::new(case).unwrap();
    let failure = unsafe { vise_dev_bridge_test(name.as_ptr()) };
    if !failure.is_null() {
        let why = unsafe { CStr::from_ptr(failure) }.to_string_lossy();
        panic!("{case}: {why}");
    }
}

#[test]
fn health_answers_with_the_token_and_follows_the_session() {
    run("health_and_auth");
}

#[test]
fn eval_and_plugins_are_unavailable_until_the_plugins_start() {
    run("eval_and_plugins_follow_the_session");
}

#[test]
fn menu_actions_posted_to_the_bridge_reach_the_menu() {
    run("menu_actions_reach_the_menu");
}

#[test]
fn log_lines_keep_the_time_they_were_written() {
    run("logs_keep_their_time");
}

#[test]
fn screenshot_is_the_frame_the_card_grab_reads() {
    run("screenshot_comes_from_the_card_grab");
}

#[test]
fn hosts_without_a_listener_log_why_the_bridge_did_not_start() {
    run("hosts_without_a_listener_refuse");
}

#[test]
fn the_bridge_stays_off_unless_vise_ini_turns_it_on() {
    run("off_unless_enabled");
}

#[test]
fn the_mcp_setting_starts_the_bridge_on_a_preset_port_and_writes_devbridge_json() {
    run("setting_starts_the_bridge_for_the_mcp_tooling");
}

#[test]
fn the_mcp_setting_does_not_retry_a_listener_the_host_refuses() {
    run("setting_stops_at_a_refused_listener");
}
