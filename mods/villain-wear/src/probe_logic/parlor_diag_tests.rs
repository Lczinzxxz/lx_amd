#[test]
fn underwear_fills_only_the_parts_no_piece_covers_and_refused_clothes_stay_out() {
    let info = |i: u32| -> Option<(String, String)> {
        let (c, n) = match i {
            1 => ("T-Shirts & Tops", "Crop Top"),
            2 => ("Pants", "Jeans"),
            3 => ("Shoes", "Sneakers"),
            4 => ("Underwear", "Black Bra"),
            5 => ("Underwear", "Briefs Underwear"),
            6 => ("Bodysuits & Swimsuits", "Swimsuit"),
            7 => ("Animal Suits", "Animal suit (Blue fursuit body)"),
            0x5eed_0008 => ("Shirts", "Casual Shirt"),
            _ => return None,
        };
        Some((c.to_string(), n.to_string()))
    };
    let (bra, briefs, boxers) = super::MODEST_FALLBACK;
    let drawn = |_: u32| false;
    let mut l = vec![1, 2, 3];
    super::modest(&mut l, false, &drawn, &info);
    assert_eq!(l, vec![1, 2, 3], "covered by its clothes: nothing added");
    let mut l = vec![7, 3];
    super::modest(&mut l, false, &drawn, &info);
    assert_eq!(l, vec![7, 3], "a fursuit body: no underwear under it");
    let mut l = vec![4, 5, 3];
    super::modest(&mut l, false, &drawn, &info);
    assert_eq!(l, vec![4, 5, 3], "own underwear kept");
    let mut l = vec![3];
    super::modest(&mut l, false, &drawn, &info);
    assert_eq!(l, vec![bra, briefs, 3], "nothing over chest or hips: both");
    let mut l = vec![3];
    super::modest(&mut l, true, &drawn, &info);
    assert_eq!(l, vec![boxers, 3], "male: hips only");
    let mut l = vec![1];
    super::modest(&mut l, false, &drawn, &info);
    assert_eq!(l, vec![briefs, 1], "a top alone: briefs, never a bra under it");
    assert!(super::note_undrawn_cover(&[0x5eed_0008]), "new");
    assert!(!super::note_undrawn_cover(&[0x5eed_0008]), "noted once");
    let refused = |i: u32| i == 0x5eed_0008;
    let mut l = vec![0x5eed_0008, 2];
    super::modest(&mut l, false, &refused, &info);
    assert_eq!(l, vec![bra, 2], "a refused shirt is taken out and its place covered");
}

#[test]
fn only_headwear_shares_the_hair_slot() {
    assert!(super::is_headwear_cat("Hats & Caps") && super::is_headwear_cat("Masks") && super::is_headwear_cat("Helmets"));
    assert!(!super::is_headwear_cat("Hairstyles") && !super::is_headwear_cat("Shirts"));
}

#[test]
fn a_kit_just_taken_off_stays_out_of_the_worn_base_for_five_seconds() {
    let mut l = Vec::new();
    super::taken_off_update(&mut l, &[1, 2], &[3], 1_000);
    let mut w = vec![1, 2, 3];
    super::taken_off_filter(&l, &mut w, 3_000);
    assert_eq!(w, vec![1, 2], "the game still lists it: kept out");
    let mut w = vec![1, 2, 3];
    super::taken_off_filter(&l, &mut w, 6_000);
    assert_eq!(w, vec![1, 2, 3], "after 5 s the read is trusted");
    super::taken_off_update(&mut l, &[1, 2, 3], &[], 2_000);
    let mut w = vec![1, 2, 3];
    super::taken_off_filter(&l, &mut w, 3_000);
    assert_eq!(w, vec![1, 2, 3], "worn again: no longer off");
}

#[test]
fn brows_preview_takes_the_base_brows_off_lashes_the_base_lashes_and_eyeshadow_neither() {
    let cat = |i: u32| match i {
        0x10 => Some("Brows".to_string()),
        0x20 => Some("Eyeshadow".to_string()),
        0x30 => Some("Lashes".to_string()),
        _ => None,
    };
    // Lucia's base brows and lashes
    let face = [0x2E50_B2E8, 0x5305_781B, 0x99];
    let c = super::compose_look(&face, Some(0x10), false, &mut |i| cat(i));
    assert_eq!(c.look, vec![0x10, 0x99, 0x5305_781B]);
    assert_eq!(c.replaced, vec![0x2E50_B2E8]);
    let c = super::compose_look(&face, Some(0x30), false, &mut |i| cat(i));
    assert_eq!(c.replaced, vec![0x5305_781B]);
    assert!(c.look.contains(&0x2E50_B2E8));
    let c = super::compose_look(&face, Some(0x20), false, &mut |i| cat(i));
    assert!(c.replaced.is_empty());
    // taking the brows off puts the base brows back
    let mut base = vec![0x5305_781B, 0x99];
    assert_eq!(super::put_back(&mut base, &[0x2E50_B2E8], &mut |i| cat(i)), vec![0x2E50_B2E8]);
}

#[test]
fn taking_a_kept_piece_off_puts_back_what_it_replaced_where_its_place_is_free() {
    // 1 cap, 2 its replacement (a mask: same head gear place), 3 shoes, 4 other shoes
    let mut cat = |i: u32| match i {
        1 => Some("Hats & Caps".to_string()),
        2 => Some("Masks".to_string()),
        3 | 4 => Some("Shoes".to_string()),
        _ => None,
    };
    let mut b = vec![3];
    assert_eq!(super::put_back(&mut b, &[1], &mut cat), vec![1], "the cap goes back on");
    assert_eq!(b, vec![3, 1]);
    let mut b = vec![4];
    assert_eq!(super::put_back(&mut b, &[3], &mut cat), Vec::<u32>::new(), "other shoes worn since: the old ones stay off");
    let mut b = vec![1];
    assert_eq!(super::put_back(&mut b, &[1, 0], &mut cat), Vec::<u32>::new(), "already worn, or nothing");
}

#[test]
fn new_pieces_dropped_or_moved_last() {
    let prev = [(1, 10), (2, 20), (3, 30)];
    let now = [(9, 90), (1, 11), (2, 20), (8, 80), (3, 30)];
    let (minus, last) = super::parlor_diag_orders(&prev, &now);
    assert_eq!(minus, vec![(1, 11), (2, 20), (3, 30)]);
    assert_eq!(last, vec![(1, 11), (2, 20), (3, 30), (9, 90), (8, 80)]);
}
