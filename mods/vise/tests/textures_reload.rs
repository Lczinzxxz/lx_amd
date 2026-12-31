#![cfg(target_os = "linux")]
//! vise-textures reading `mods/textures` again after other mods' files were staged there
//! (vise_textures_plugin_reload), against a fake title folder and hosts
//! (tests/textures_reload_host.cpp).

use std::ffi::{CStr, CString, c_char};

unsafe extern "C" {
    fn vise_textures_reload_test(step: *const c_char, folder: *const c_char) -> *const c_char;
}

/// One test: a process has one title, and once that opened a pool the plans are kept to its end.
#[test]
fn textures_that_come_late_are_used_until_the_title_opens_the_pool() {
    let folder = std::env::temp_dir().join(format!("vise-textures-reload-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let c_folder = CString::new(folder.to_str().unwrap()).unwrap();
    let mut failure = None;
    for step in [
        "nothing_happens_without_the_plugin",
        "an_empty_folder_is_standby",
        "late_files_are_planned_and_watched",
        "a_second_mod_replaces_the_plan_and_its_watcher",
        "a_shutdown_and_a_new_start_take_the_same_files",
        "an_open_and_reloads_race",
        "a_claimed_pool_keeps_its_plan",
        "after_shutdown_nothing_is_watched_or_reloaded",
    ] {
        let name = CString::new(step).unwrap();
        let why = unsafe { vise_textures_reload_test(name.as_ptr(), c_folder.as_ptr()) };
        if !why.is_null() {
            failure = Some(format!("{step}: {}", unsafe { CStr::from_ptr(why) }.to_string_lossy()));
            break;
        }
    }
    let _ = std::fs::remove_dir_all(&folder);
    assert_eq!(failure, None);
}
