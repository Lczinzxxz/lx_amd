//! The spawn natives' task tokens and ped collector (port/script_tasks.hpp, core_dll.cpp 0.9.7's logic on the
//! host's memory calls) against fake title memory (tests/script_tasks_tests.cpp).

use std::ffi::{CStr, CString, c_char};

unsafe extern "C" {
    fn vise_script_tasks_test(name: *const c_char) -> *const c_char;
}

fn run(case: &str) {
    let name = CString::new(case).unwrap();
    let failure = unsafe { vise_script_tasks_test(name.as_ptr()) };
    if !failure.is_null() {
        let why = unsafe { CStr::from_ptr(failure) }.to_string_lossy();
        panic!("{case}: {why}");
    }
}

#[test]
fn a_token_is_found_1024_records_a_visit() {
    run("token_found_across_visits");
}

#[test]
fn a_found_token_is_rechecked_against_its_record() {
    run("token_rechecked_against_its_record");
}

#[test]
fn a_miss_is_retried_after_a_second() {
    run("miss_retried_after_a_second");
}

#[test]
fn cold_region_queries_are_two_a_visit() {
    run("cold_region_queries_are_budgeted");
}

#[test]
fn other_threads_keep_their_own_scans() {
    run("other_threads_keep_their_own_scans");
}

#[test]
fn a_refused_read_clears_the_region_cache() {
    run("refused_read_clears_the_cache");
}

#[test]
fn the_dispatching_program_is_scanned_a_slice_a_tick() {
    run("warm_scan_slices_the_program");
}

#[test]
fn the_collector_reads_the_owner_of_the_dispatching_script() {
    run("collector_reads_the_owner");
}

#[test]
fn the_collector_needs_a_live_holder_and_owner() {
    run("collector_needs_a_live_holder_and_owner");
}

#[test]
fn a_task_is_finished_from_status_five() {
    run("task_finished_reads_the_status");
}

#[test]
fn get_program_is_called_only_on_a_checked_context() {
    run("program_getter_checks_the_context");
}
