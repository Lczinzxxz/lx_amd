#![cfg(target_os = "linux")]
//! vise-vfs's hook on the title's texture dependency read (port/vfs_platform.cpp CallHook), on a real call
//! instruction against a fake host (tests/vfs_call_hook_host.cpp).

use std::ffi::{CStr, CString, c_char};

unsafe extern "C" {
    fn vise_vfs_call_hook_test(name: *const c_char) -> *const c_char;
}

fn run(case: &str) {
    let name = CString::new(case).unwrap();
    let failure = unsafe { vise_vfs_call_hook_test(name.as_ptr()) };
    if !failure.is_null() {
        let why = unsafe { CStr::from_ptr(failure) }.to_string_lossy();
        panic!("{case}: {why}");
    }
}

#[test]
fn the_call_goes_through_the_detour_and_back() {
    run("the_call_goes_through_the_detour_and_back");
}

#[test]
fn a_refused_install_leaves_the_call_alone() {
    run("a_refused_install_leaves_the_call_alone");
}

/// Of vise-vfs's file index (upstream vfs_index.hpp, which PengVIn's staging of other mods' textures relies on).
#[test]
fn texture_files_are_no_loose_overrides() {
    run("texture_files_are_no_loose_overrides");
}

#[test]
fn xml_patch_maps_title_paths_and_reads_host_loose_base() {
    run("xml_patch_maps_title_paths_and_reads_host_loose_base");
}

#[test]
fn extra_layer1_root_indexes_audio_and_respects_precedence() {
    run("extra_layer1_root_indexes_audio_and_respects_precedence");
}
