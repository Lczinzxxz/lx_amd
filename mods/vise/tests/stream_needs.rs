//! Upstream's test of `.needs` lists: the textures a loose stream file needs (tests/stream_needs_host.cpp).

unsafe extern "C" {
    fn vise_vfs_stream_needs_test() -> i32;
}

#[test]
fn needs_lists_are_read_and_their_textures_held() {
    assert_eq!(unsafe { vise_vfs_stream_needs_test() }, 0);
}
