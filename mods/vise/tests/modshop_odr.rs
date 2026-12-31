//! Regression test verifying `vise::core::ModShopRegistry` has identical object layout across
//! `modshop_tables.cpp` and external translation units (guards against PENGVIN_NATIVE ODR
//! heap buffer overflows).

use std::ffi::{CStr, c_char};

unsafe extern "C" {
    fn vise_modshop_odr_test() -> *const c_char;
}

#[test]
fn modshop_registry_matches_core_layout_without_overflow() {
    let failure = unsafe { vise_modshop_odr_test() };
    if !failure.is_null() {
        let why = unsafe { CStr::from_ptr(failure) }.to_string_lossy();
        panic!("modshop ODR check failed: {why}");
    }
}
