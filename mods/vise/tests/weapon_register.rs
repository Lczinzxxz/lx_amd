#![cfg(target_os = "linux")]
//! VISE's standalone weapon registration bridge (port/weapon_register_bridge.cpp, upstream's
//! WeaponRegisterBridge) against a fake title image (tests/weapon_register_host.cpp): the
//! allocator prologue check and the call through it, the catalog singletons, the item clone with
//! its template fallback, the labels, the rollback and the restore.

use std::ffi::{CStr, CString, c_char};

unsafe extern "C" {
    fn vise_weapon_register_test(name: *const c_char) -> *const c_char;
}

fn run(case: &str) {
    let name = CString::new(case).unwrap();
    let failure = unsafe { vise_weapon_register_test(name.as_ptr()) };
    if !failure.is_null() {
        let why = unsafe { CStr::from_ptr(failure) }.to_string_lossy();
        panic!("{case}: {why}");
    }
}

#[test]
fn registers_through_the_title_allocator() {
    run("registers_through_the_title_allocator");
}

#[test]
fn tick_serves_the_labels_again_once_a_second() {
    run("tick_serves_the_labels_again_once_a_second");
}

#[test]
fn falls_back_to_the_weapon_template() {
    run("falls_back_to_the_weapon_template");
}

#[test]
fn refused_item_clone_rolls_the_catalogs_back() {
    run("refused_item_clone_rolls_the_catalogs_back");
}

#[test]
fn shutdown_puts_the_catalogs_back() {
    run("shutdown_puts_the_catalogs_back");
}

#[test]
fn a_different_allocator_leaves_it_unavailable() {
    run("a_different_allocator_leaves_it_unavailable");
}

#[test]
fn unusable_catalogs_leave_it_unavailable() {
    run("unusable_catalogs_leave_it_unavailable");
}
