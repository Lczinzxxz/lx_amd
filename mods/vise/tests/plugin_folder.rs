//! Which plugins load from the folders of mods and the player (port/plugin_folder.hpp).

use std::ffi::{CStr, CString, c_char};

unsafe extern "C" {
    fn vise_plugin_folder_test(name: *const c_char) -> *const c_char;
}

fn run(case: &str) {
    let name = CString::new(case).unwrap();
    let failure = unsafe { vise_plugin_folder_test(name.as_ptr()) };
    if !failure.is_null() {
        let why = unsafe { CStr::from_ptr(failure) }.to_string_lossy();
        panic!("{case}: {why}");
    }
}

#[test]
fn only_plugins_by_name() {
    run("only_plugins_by_name");
}

#[test]
fn missing_folder_is_empty() {
    run("missing_folder_is_empty");
}

#[test]
fn own_folder_is_last() {
    run("own_folder_is_last");
}

#[test]
fn mods_plugin_is_not_loaded_twice() {
    run("mods_plugin_is_not_loaded_twice");
}
