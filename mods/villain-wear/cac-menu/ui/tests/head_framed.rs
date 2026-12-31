//! 12-14: the close hair-card captures fill the card, so the browser's head window zoom is only for older head cards.
use cac_ui::capture_cache::{head_framed, HEAD_FRAMING_SINCE};

#[test]
fn only_head_cards_of_the_close_camera_skip_the_head_window() {
    // promoted 12-14 hair card (captured 1797226215) and an older one kept (0532d9d4, captured 1797197705)
    assert!(head_framed("head", 1_797_226_215));
    assert!(!head_framed("head", 1_797_197_705));
    assert!(head_framed("head", HEAD_FRAMING_SINCE));
    // other views never
    assert!(!head_framed("upper", 1_797_226_215));
    assert!(!head_framed("face", 1_797_226_215));
}
