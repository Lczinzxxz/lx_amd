use super::*;

#[test]
fn an_uncatalogued_piece_takes_the_category_of_its_worn_slot() {
    let _g = TEST_COPY_SLOT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    set_copy_slots(vec![(0xAAAA_0001, 0x864b_03ae)]);
    assert_eq!(worn_piece_category(0xAAAA_0001).as_deref(), Some("Hairstyles"));
    assert_eq!(worn_piece_category(0xAAAA_0002), None);
    set_copy_slots(Vec::new());
}
