use super::*;

#[test]
fn uncatalogued_worn_pieces_get_general_names() {
    assert_eq!(worn_piece_label(0x3f50_f104, Some("Mandy")), "Mandy's top");
    assert_eq!(worn_piece_label(0x777e_c6ef, None), "Shoes");
    assert_eq!(worn_piece_label(0xc694_e875, Some("Mandy")), "Mandy's shoes"); // altshoes
    assert_eq!(worn_piece_label(0xf861_e7ca, Some("Mandy")), "Mandy's shoes"); // proxyshoes
    assert_eq!(worn_piece_label(0xe42f_a6f7, Some("Mandy")), "Mandy's bracelet");
    assert_eq!(worn_piece_label(0x284f_1925, None), "Necklace");
    assert_eq!(worn_piece_label(0xa997_270c, Some("Mandy")), "Mandy's bikini top");
    assert_eq!(worn_piece_label(0xa478_703e, None), "Light");
    assert_eq!(worn_piece_label(0x2B7F_9BC8, None), "");
    assert_eq!(worn_piece_label(0x1234_5678, Some("Mandy")), "");
    let worn = [(1, 0x3f50_f104), (2, 0x3f50_f104), (3, 0xc694_e875), (4, 0x777e_c6ef), (0, 0x3f50_f104), (5, 0x1234_5678), (6, 0xe42f_a6f7)];
    let l = worn_piece_labels(&worn, Some("Mandy"), &|i| i == 4);
    let t = |i: u32, n: &str, c: &str| (i, n.to_string(), c.to_string());
    assert_eq!(
        l,
        vec![
            t(1, "Mandy's top", "T-Shirts & Tops"),
            t(2, "Mandy's top 2", "T-Shirts & Tops"),
            t(3, "Mandy's shoes", "Shoes"),
            t(6, "Mandy's bracelet", "Bracelets"),
        ]
    );
}
