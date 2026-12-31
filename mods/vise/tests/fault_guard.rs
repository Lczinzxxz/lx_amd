#![cfg(target_os = "linux")]
//! Faults in the host calls that recover from them (port/host_faults.cpp, tests/fault_guard_host.cpp).
#![cfg(unix)]

use std::ffi::{CStr, CString, c_char};
use std::sync::Mutex;

unsafe extern "C" {
    fn vise_fault_guard_test(name: *const c_char) -> *const c_char;
}

// The C++ side has one table, and one record of what it saw.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn run(case: &str) {
    let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let name = CString::new(case).unwrap();
    let failure = unsafe { vise_fault_guard_test(name.as_ptr()) };
    if !failure.is_null() {
        let why = unsafe { CStr::from_ptr(failure) }.to_string_lossy();
        panic!("{case}: {why}");
    }
}

#[test]
fn the_host_recovers_from_its_own_faults() {
    run("the_host_recovers_from_its_own_faults");
}

#[test]
fn vise_catches_the_callbacks_faults_after_it() {
    run("vise_catches_the_callbacks_faults_after_it");
}

#[test]
fn a_hook_the_title_calls_catches_its_own() {
    run("a_hook_the_title_calls_catches_its_own");
}

#[test]
fn guards_inside_each_other_are_put_back() {
    run("guards_inside_each_other_are_put_back");
}

#[test]
fn an_older_hosts_table_stays_short() {
    run("an_older_hosts_table_stays_short");
}

#[test]
fn yielded_fibers_do_not_hijack_host_faults() {
    run("yielded_fibers_do_not_hijack_host_faults");
}

#[test]
fn fiber_fault_is_isolated() {
    run("fiber_fault_is_isolated");
}

#[test]
fn fiber_fault_after_thread_migration() {
    run("fiber_fault_after_thread_migration");
}

#[test]
fn canceled_yielded_fiber_leaves_no_dangling_guard() {
    run("canceled_yielded_fiber_leaves_no_dangling_guard");
}

#[test]
fn host_guard_preserved_across_fiber_tick() {
    run("host_guard_preserved_across_fiber_tick");
}

#[cfg(target_arch = "x86_64")]
#[test]
fn console_insn_sigill_chains_while_ud2_caught() {
    run("console_insn_sigill_chains_while_ud2_caught");
}
