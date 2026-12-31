#![cfg(target_os = "linux")]
//! The port side of the clothing natives (upstream native_items/store/counter.cpp) that runs without
//! the game: their hooks as detour-chain links (port/native_clothing_hooks.cpp) against a fake host,
//! and their Windows calls (port/native_clothing_win32.*) against real memory and files
//! (tests/native_clothing_host.cpp). Also the byte checks that read the title's own code rather than
//! PengVIn's patches over it: port/title_code.hpp, the code locator and Story Flow's resolve.

use std::ffi::{CStr, CString, c_char};

unsafe extern "C" {
    fn vise_native_clothing_test(name: *const c_char) -> *const c_char;
}

fn run(case: &str) {
    let name = CString::new(case).unwrap();
    let failure = unsafe { vise_native_clothing_test(name.as_ptr()) };
    if !failure.is_null() {
        let why = unsafe { CStr::from_ptr(failure) }.to_string_lossy();
        panic!("{case}: {why}");
    }
}

#[test]
fn a_hook_is_one_chain_link_until_it_is_taken_out() {
    run("hooks_link_once_and_unlink");
}

#[test]
fn refused_hooks_and_removals_keep_what_is_true() {
    run("hooks_refusals_keep_nothing");
}

#[test]
fn preload_paths_convert_between_utf8_and_wide() {
    run("utf8_and_wide_round_trip");
}

#[test]
fn item_records_get_zeroed_writable_pages() {
    run("committed_pages_are_zeroed_and_writable");
}

#[test]
fn the_preload_list_is_read_replaced_and_deleted_as_on_windows() {
    run("preload_file_calls_behave_as_windows");
}

#[test]
fn byte_checks_before_hooks_read_the_titles_own_code() {
    run("title_code_reads_the_executable_bytes");
}

#[test]
fn story_flow_matches_and_decodes_the_titles_own_code() {
    run("story_flow_reads_the_titles_own_code");
}

#[test]
fn code_locator_expectations_and_displacements_read_the_titles_own_code() {
    run("locator_checks_and_decodes_the_titles_own_code");
}
