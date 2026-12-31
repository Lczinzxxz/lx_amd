//! Upstream's tests of vise-vfs's table merge and its reader of the game's archives, built by build.rs with their
//! main() renamed (tests/table_merge_host.cpp, tests/rpf9_host.cpp). Their failures are printed to stderr.

unsafe extern "C" {
    fn vise_vfs_table_merge_test() -> i32;
    fn vise_vfs_rpf9_test() -> i32;
}

#[test]
fn packages_rows_are_merged_into_the_shared_tables() {
    assert_eq!(unsafe { vise_vfs_table_merge_test() }, 0);
}

#[test]
fn entries_are_read_from_rpf9_archives() {
    assert_eq!(unsafe { vise_vfs_rpf9_test() }, 0);
}
