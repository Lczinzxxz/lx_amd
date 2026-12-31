use super::*;

#[test]
fn a_stale_readback_does_not_undo_a_newer_pick() {
    // the pick the readback is about, still on the copy, nothing in flight: revert
    assert!(not_drawn_revert(Some(7), 7, 3, 3, false));
    // the user picked another item during the 1 s window
    assert!(!not_drawn_revert(Some(8), 7, 3, 3, false));
    assert!(!not_drawn_revert(None, 7, 3, 3, false));
    // same item in another style: a newer preview number, or its look still in flight
    assert!(!not_drawn_revert(Some(7), 7, 3, 4, false));
    assert!(!not_drawn_revert(Some(7), 7, 3, 3, true));
}

#[test]
fn a_rebase_start_is_kept_for_the_same_character_only() {
    let kept = (0xAB_u64, vec![1u32, 2, 3]);
    assert_eq!(kept_start(Some(&kept), 0xAB, false), Some(vec![1, 2, 3]));
    assert_eq!(kept_start(Some(&kept), 0xCD, false), None, "another character");
    assert_eq!(kept_start(Some(&kept), 0xAB, true), None, "its look page has its own start");
    assert_eq!(kept_start(None, 0xAB, false), None);
}
