//! The nail salon camera (owner 12-11, run 36 measured in a salon, findings/DF-salon-session-20261211.txt): fov 14,
//! looking almost straight down (forward row -0.079,-0.027,-0.996: 85 degrees below the horizon), both hands resting
//! palm-down, only hands and wrists in frame. Pure numbers for `cam_frame.rs` (View::Nails); host-tested by
//! `dll/probe-pure`.

/// The salon's lens (degrees, vertical).
pub const FOV_DEG: f32 = 14.0;
/// Degrees below the horizon the camera looks (lower front-down angle so fingernails fill the frame).
pub const PITCH_DEG: f32 = 48.0;
/// Room around the two hands (m): tighter framing so fingernails are clearly visible.
pub const MARGIN_M: f32 = 0.12;
/// Shares of the screen width the hands may fill: the menu's stage (left of the panel), and a capture card (a 4:5
/// crop of ~84 % of the frame height out of a 16:9 frame).
pub const SHARE_MENU: f32 = 0.55;
pub const SHARE_CARD: f32 = 0.84 * 0.8 / (16.0 / 9.0);
/// Distance bounds (m): never closer than the salon's framing of one hand, never further than a waist shot.
pub const MIN_DIST: f32 = 0.65;
pub const MAX_DIST: f32 = 3.5;

/// The camera distance that fits `span_m` (the wrists' distance, plus `MARGIN_M`) across `share` of a screen of
/// `aspect` (w/h) at `FOV_DEG`, clamped to `MIN_DIST..MAX_DIST`.
pub fn dist_for(span_m: f32, aspect: f32, share: f32) -> f32 {
    let span = if span_m.is_finite() && span_m > 0.0 { span_m } else { 0.35 } + MARGIN_M;
    let half = (FOV_DEG.to_radians() / 2.0).tan();
    let visible_per_m = 2.0 * half * aspect.max(0.5) * share.clamp(0.1, 1.0);
    (span / visible_per_m).clamp(MIN_DIST, MAX_DIST)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_salon_framing_fits_both_hands() {
        // hands 0.35 m apart at the wrists: the menu's stage and a card each hold both, a card from further away
        let menu = dist_for(0.35, 16.0 / 9.0, SHARE_MENU);
        let card = dist_for(0.35, 16.0 / 9.0, SHARE_CARD);
        assert!((1.0..2.5).contains(&menu), "{menu}");
        assert!(card > menu && card <= MAX_DIST, "{card}");
        // what fits: the visible width at that distance holds the span with its margin
        let w = 2.0 * menu * (FOV_DEG.to_radians() / 2.0).tan() * 16.0 / 9.0 * SHARE_MENU;
        assert!(w >= 0.35 + MARGIN_M - 1e-3);
        // a bad span falls back; bounds hold
        assert!(dist_for(f32::NAN, 16.0 / 9.0, SHARE_MENU).is_finite());
        assert_eq!(dist_for(0.0001, 100.0, 1.0), MIN_DIST);
        assert_eq!(dist_for(10.0, 1.0, 0.1), MAX_DIST);
    }
}
