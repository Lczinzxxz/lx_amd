use super::*;

const HAT: u32 = 0x9925_c067;
const SHADES: u32 = 0xd49a_5421;
const HAIRCOL: u32 = 0x83bc_550a;

fn slots(i: u32) -> Option<u32> {
    match i {
        1 | 2 => Some(SHADES),
        3 => Some(HAT),
        7 => Some(HAIRCOL),
        _ => None,
    }
}

#[test]
fn glasses_swap_equips_one_piece_and_leaves_same_slot_to_the_game() {
    let prev = [(10, DEFAULT_PACK), (7, 0x11), (1, DEFAULT_PACK)];
    let next = [(10, DEFAULT_PACK), (7, 0x11), (2, DEFAULT_PACK)];
    let p = single_plan(&prev, &next, &[], &mut slots).unwrap();
    assert_eq!(p.add, vec![(2, DEFAULT_PACK)]);
    assert!(p.remove.is_empty(), "the hair colour pair 7 is untouched");
    assert_eq!(p.swap, vec![1]);
}

#[test]
fn stripped_or_unslotted_pieces_are_removed_and_variant_changes_reequip() {
    let prev = [(10, DEFAULT_PACK), (3, DEFAULT_PACK), (20, DEFAULT_PACK)];
    let next = [(10, 0x55), (3, DEFAULT_PACK)];
    let p = single_plan(&prev, &next, &[], &mut slots).unwrap();
    assert_eq!(p.add, vec![(10, 0x55)]);
    assert_eq!(p.remove, vec![20]);
    // a dropped preview: forced back on though the look did not change
    let p = single_plan(&next, &next, &[3], &mut slots).unwrap();
    assert_eq!((p.add, p.remove.len()), (vec![(3, DEFAULT_PACK)], 0));
}

#[test]
fn large_changes_go_whole_outfit() {
    let next: Vec<(u32, u32)> = (100..100 + SINGLE_MAX_ADD as u32 + 1).map(|i| (i, DEFAULT_PACK)).collect();
    assert_eq!(single_plan(&[], &next, &[], &mut slots), Err("large_change_add"));
    let prev: Vec<(u32, u32)> = (100..100 + SINGLE_MAX_REMOVE as u32 + 1).map(|i| (i, DEFAULT_PACK)).collect();
    assert_eq!(single_plan(&prev, &[], &[], &mut slots), Err("large_change_remove"));
    assert_eq!(pair_piece((5, DEFAULT_PACK)), Piece { item: 5, pack: 0 });
}
