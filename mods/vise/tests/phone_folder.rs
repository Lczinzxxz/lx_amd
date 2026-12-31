//! The Apps folder's hold on the phone's display (scripts/vise_phone_folder.luau, run in the bundled Luau VM):
//! the phone has its own surface back before an app is signalled, and the folder's own is freed on every way
//! out. Also its hold on the home screen's Select, and that it stays closed under an app that has the screen.
//! The cases are in tests/phone_folder.luau.

use std::ffi::{CStr, CString, c_char};

const FOLDER: &str = include_str!("../scripts/vise_phone_folder.luau");
const CASES: &str = include_str!("phone_folder.luau");

unsafe extern "C" {
    fn vise_phone_folder_test(
        name: *const c_char,
        cases: *const c_char,
        cases_len: usize,
        folder: *const c_char,
        folder_len: usize,
    ) -> *const c_char;
}

fn run(case: &str) {
    let name = CString::new(case).unwrap();
    let failure = unsafe {
        vise_phone_folder_test(
            name.as_ptr(),
            CASES.as_ptr().cast(),
            CASES.len(),
            FOLDER.as_ptr().cast(),
            FOLDER.len(),
        )
    };
    if !failure.is_null() {
        let why = unsafe { CStr::from_ptr(failure) }.to_string_lossy();
        panic!("{case}: {why}");
    }
}

macro_rules! cases {
    ($($case:ident)*) => {
        $(#[test]
        fn $case() {
            run(stringify!($case));
        })*
    };
}

cases! {
    app_gets_the_phones_own_surface
    app_that_closes_at_once
    controls_stay_blocked_until_the_launch
    launch_goes_ahead_when_the_swap_never_reads_back
    phone_put_away_during_the_launch
    phone_entity_gone_during_the_launch
    folder_reopened_during_the_launch
    launch_before_the_folder_is_on_the_phone
    native_app
    back_and_phone_put_away
    phone_entity_gone_while_open
    unload
    unload_during_the_launch
    tile_pick_behind_an_open_app_is_dropped
    opens_when_the_screen_state_is_unknown
    select_held_while_the_folder_is_up
    select_held_until_the_closing_button_is_up
    select_let_go_when_the_phone_is_put_away
    select_let_go_on_unload
    select_calls_are_tried_again
    works_without_select_watch
    opening_and_closing_are_logged_once
}
