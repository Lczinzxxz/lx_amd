//! Direct native Windows `avrt.dll` Multimedia Class Scheduler forwarding.

#![allow(non_snake_case)]

use std::ffi::c_void;

#[link(name = "avrt")]
unsafe extern "system" {
    #[link_name = "AvSetMmThreadCharacteristicsW"]
    fn native_set_w(task_name: *const u16, task_index: *mut u32) -> *mut c_void;
    #[link_name = "AvSetMmThreadCharacteristicsA"]
    fn native_set_a(task_name: *const u8, task_index: *mut u32) -> *mut c_void;
    #[link_name = "AvRevertMmThreadCharacteristics"]
    fn native_revert(handle: *mut c_void) -> i32;
    #[link_name = "AvSetMmThreadPriority"]
    fn native_set_prio(handle: *mut c_void, priority: i32) -> i32;
}

pub unsafe extern "win64" fn AvSetMmThreadCharacteristicsW(
    task_name: *const u16,
    task_index: *mut u32,
) -> *mut c_void {
    // SAFETY: direct forward to native Windows avrt.dll.
    unsafe { native_set_w(task_name, task_index) }
}

pub unsafe extern "win64" fn AvSetMmThreadCharacteristicsA(
    task_name: *const u8,
    task_index: *mut u32,
) -> *mut c_void {
    // SAFETY: direct forward to native Windows avrt.dll.
    unsafe { native_set_a(task_name, task_index) }
}

pub unsafe extern "win64" fn AvRevertMmThreadCharacteristics(handle: *mut c_void) -> i32 {
    // SAFETY: direct forward to native Windows avrt.dll.
    unsafe { native_revert(handle) }
}

pub unsafe extern "win64" fn AvSetMmThreadPriority(handle: *mut c_void, priority: i32) -> i32 {
    // SAFETY: direct forward to native Windows avrt.dll.
    unsafe { native_set_prio(handle, priority) }
}

pub fn resolve(_dll: &str, name: &str) -> Option<usize> {
    Some(match name {
        "AvSetMmThreadCharacteristicsW" => AvSetMmThreadCharacteristicsW as *const () as usize,
        "AvSetMmThreadCharacteristicsA" => AvSetMmThreadCharacteristicsA as *const () as usize,
        "AvRevertMmThreadCharacteristics" => AvRevertMmThreadCharacteristics as *const () as usize,
        "AvSetMmThreadPriority" => AvSetMmThreadPriority as *const () as usize,
        _ => return None,
    })
}
