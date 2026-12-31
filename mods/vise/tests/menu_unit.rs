//! Upstream's portable vise-menu unit tests (plugins/vise-menu/tests), built by build.rs with their main()
//! renamed (tests/menu_*_host.cpp). Their failures are printed to stderr.

unsafe extern "C" {
    fn vise_menu_dev_action_queue_tests() -> i32;
    fn vise_menu_portable_unit_tests() -> i32;
    fn vise_menu_settings_and_slots_tests() -> i32;
    fn vise_menu_pad_nav_tests() -> i32;
    fn vise_menu_starter_script_tests() -> i32;
}

#[test]
fn dev_action_queue() {
    assert_eq!(unsafe { vise_menu_dev_action_queue_tests() }, 0);
}

#[test]
fn world_chaos_logic() {
    assert_eq!(unsafe { vise_menu_portable_unit_tests() }, 0);
}

#[test]
fn self_toggles_and_wide_paint_slots() {
    assert_eq!(unsafe { vise_menu_settings_and_slots_tests() }, 0);
}

#[test]
fn pad_nav_external_toggle() {
    assert_eq!(unsafe { vise_menu_pad_nav_tests() }, 0);
}

#[test]
fn starter_script_is_kept() {
    assert_eq!(unsafe { vise_menu_starter_script_tests() }, 0);
}
