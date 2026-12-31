//! When the scripts folder is looked through again (port/tree_watch.hpp).

use std::ffi::{CStr, CString, c_char};

unsafe extern "C" {
    fn vise_tree_watch_test(name: *const c_char) -> *const c_char;
}

fn run(case: &str) {
    let name = CString::new(case).unwrap();
    let failure = unsafe { vise_tree_watch_test(name.as_ptr()) };
    if !failure.is_null() {
        let why = unsafe { CStr::from_ptr(failure) }.to_string_lossy();
        panic!("{case}: {why}");
    }
}

#[test]
fn quiet_folder_is_left_alone() {
    run("quiet_folder_is_left_alone");
}

#[test]
fn change_below_is_seen() {
    run("change_below_is_seen");
}

#[test]
fn saved_data_does_not_count() {
    run("saved_data_does_not_count");
}

#[test]
fn no_folder_means_always() {
    run("no_folder_means_always");
}
