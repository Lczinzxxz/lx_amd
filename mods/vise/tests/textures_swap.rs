#![cfg(target_os = "linux")]
//! vise-textures finding the title's pool records (`RecordSearch` in the plugin's runtime.cpp) in fake title and
//! host memory (tests/textures_reload_host.cpp).

use std::ffi::{CStr, CString, c_char};

unsafe extern "C" {
    fn vise_textures_swap_test(step: *const c_char, folder: *const c_char) -> *const c_char;
}

/// One test: a process has one title, and each step starts with the regions the ones before it found.
#[test]
fn pool_records_are_found_wherever_the_title_keeps_them() {
    // Not the temporary folder: one step needs a file that can leave the page cache, which tmpfs has none of.
    let folder = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("vise-textures-swap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let c_folder = CString::new(folder.to_str().unwrap()).unwrap();
    let mut failure = None;
    for step in [
        "a_reload_forgets_the_known_regions",
        "pools_swap_beside_sparse_memory",
        "memory_given_back_is_not_trusted",
        "a_record_in_another_region_across_two_windows_is_found",
        "a_record_the_kernel_calls_absent_is_found",
        "a_record_on_the_hosts_heap_is_found",
        "a_swapped_out_record_is_found",
        "without_a_page_map_the_log_does_not_say_everywhere",
        "a_search_that_misses_reads_nothing_twice",
        "a_shutdown_forgets_the_known_regions",
        "windows_tells_the_titles_memory_from_the_hosts",
    ] {
        let name = CString::new(step).unwrap();
        let why = unsafe { vise_textures_swap_test(name.as_ptr(), c_folder.as_ptr()) };
        if !why.is_null() {
            failure = Some(format!(
                "{step}: {}",
                unsafe { CStr::from_ptr(why) }.to_string_lossy()
            ));
            break;
        }
    }
    let _ = std::fs::remove_dir_all(&folder);
    assert_eq!(failure, None);
}
