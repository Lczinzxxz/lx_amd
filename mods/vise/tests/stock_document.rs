//! Upstream's test of how vise-vfs reads a game file it is about to patch (tests/stock_document_host.cpp).

unsafe extern "C" {
    fn vise_vfs_stock_document_test() -> i32;
}

#[test]
fn stock_files_are_read_whole_or_not_at_all() {
    assert_eq!(unsafe { vise_vfs_stock_document_test() }, 0);
}
