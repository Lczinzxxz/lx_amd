#[test]
fn random_dyes_are_never_near_black() {
    for h in (0..360).step_by(15) {
        let rgb = super::dye_hsv(h as f32, 0.8, 0.45);
        assert!(rgb.iter().copied().max().unwrap() >= 114, "{h}: {rgb:?}");
    }
    assert_eq!(super::dye_hsv(0.0, 1.0, 1.0), [255, 0, 0]);
    assert_eq!(super::dye_hsv(120.0, 1.0, 1.0), [0, 255, 0]);
}
