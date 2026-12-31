//! Shaping of continuous controller input for the studio camera: dead zone, scaling to -1..1, and the sign
//! of each axis as the camera expects it. Pure and allocation free; the DLL feeds it the raw XInput values and
//! hands the result to the UI, which applies it per fixed time step (so the rate never depends on the frame rate).

/// Radial dead zone of the right stick, as a fraction of full deflection. XInput's own suggestion is about
/// 0.265 (8689 / 32767); a camera stick wants less so a slow orbit stays possible.
pub const STICK_DEAD_ZONE: f32 = 0.2;
/// Dead zone of a trigger, as a fraction of its travel.
pub const TRIGGER_DEAD_ZONE: f32 = 0.1;

fn unit(v: i16) -> f32 {
    // i16::MIN would give a hair under -1.0 with 32767, so clamp
    (v as f32 / 32767.0).clamp(-1.0, 1.0)
}

/// Right stick (raw XInput, y up positive) to (x right, y up) in -1..1 with a radial dead zone: inside it the
/// result is exactly (0, 0); outside it the magnitude is rescaled so it rises from 0 at the edge of the dead
/// zone to 1 at full deflection (no jump). `dead` is clamped to 0..0.95.
pub fn stick(rx: i16, ry: i16, dead: f32) -> (f32, f32) {
    let dead = if dead.is_finite() { dead.clamp(0.0, 0.95) } else { STICK_DEAD_ZONE };
    let (x, y) = (unit(rx), unit(ry));
    let mag = (x * x + y * y).sqrt();
    if mag <= dead || mag <= f32::EPSILON {
        return (0.0, 0.0);
    }
    let scaled = ((mag.min(1.0) - dead) / (1.0 - dead)).clamp(0.0, 1.0);
    ((x / mag * scaled).clamp(-1.0, 1.0), (y / mag * scaled).clamp(-1.0, 1.0))
}

/// Triggers to one zoom value in -1..1, positive zooms in: the right trigger zooms in, the left zooms out, both
/// together cancel. Each trigger has its own dead zone (`dead` is a fraction of its 0..255 travel).
pub fn zoom(lt: u8, rt: u8, dead: f32) -> f32 {
    let dead = if dead.is_finite() { dead.clamp(0.0, 0.95) } else { TRIGGER_DEAD_ZONE };
    let one = |t: u8| {
        let v = t as f32 / 255.0;
        if v <= dead { 0.0 } else { ((v - dead) / (1.0 - dead)).clamp(0.0, 1.0) }
    };
    (one(rt) - one(lt)).clamp(-1.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inside_the_dead_zone_is_exactly_zero() {
        assert_eq!(stick(0, 0, STICK_DEAD_ZONE), (0.0, 0.0));
        // 0.19 of full travel on x, small on y: magnitude below 0.2
        assert_eq!(stick(6000, 1000, STICK_DEAD_ZONE), (0.0, 0.0));
        assert_eq!(stick(-6000, -1000, STICK_DEAD_ZONE), (0.0, 0.0));
        // the dead zone is radial: a diagonal inside the circle is dead even though each axis alone is below
        assert_eq!(stick(4500, 4500, STICK_DEAD_ZONE), (0.0, 0.0));
        assert_eq!(zoom(20, 20, TRIGGER_DEAD_ZONE), 0.0);
        assert_eq!(zoom(0, 25, TRIGGER_DEAD_ZONE), 0.0, "10 percent of travel is still dead");
    }

    #[test]
    fn outside_the_dead_zone_rises_smoothly_to_one() {
        let just = stick(6600, 0, STICK_DEAD_ZONE);
        assert!(just.0 > 0.0 && just.0 < 0.02, "no jump at the edge: {just:?}");
        let full = stick(32767, 0, STICK_DEAD_ZONE);
        assert!((full.0 - 1.0).abs() < 1e-6 && full.1 == 0.0);
        let min = stick(i16::MIN, 0, STICK_DEAD_ZONE);
        assert_eq!(min, (-1.0, 0.0), "i16::MIN reaches exactly -1");
        // monotonic along the axis
        let mut last = 0.0;
        for r in (0..=32767).step_by(500) {
            let v = stick(r as i16, 0, STICK_DEAD_ZONE).0;
            assert!(v >= last - 1e-6, "{r}: {v} < {last}");
            last = v;
        }
        // a diagonal at full deflection stays within the unit circle
        let d = stick(32767, 32767, STICK_DEAD_ZONE);
        assert!((d.0 * d.0 + d.1 * d.1).sqrt() <= 1.0 + 1e-6);
        // signs follow the raw values (y up positive)
        assert!(stick(0, 20000, 0.2).1 > 0.0 && stick(0, -20000, 0.2).1 < 0.0);
    }

    #[test]
    fn bad_dead_zones_are_contained() {
        assert_eq!(stick(32767, 0, f32::NAN).0, 1.0);
        assert_eq!(stick(1, 0, -5.0), (1.0 / 32767.0, 0.0));
        let huge = stick(32767, 0, 7.0);
        assert!(huge.0 > 0.0 && huge.0 <= 1.0);
        assert_eq!(zoom(0, 255, f32::NAN), 1.0);
    }

    #[test]
    fn triggers_zoom_in_with_rt_out_with_lt_and_cancel() {
        assert_eq!(zoom(0, 255, TRIGGER_DEAD_ZONE), 1.0);
        assert_eq!(zoom(255, 0, TRIGGER_DEAD_ZONE), -1.0);
        assert_eq!(zoom(255, 255, TRIGGER_DEAD_ZONE), 0.0);
        let half = zoom(0, 140, TRIGGER_DEAD_ZONE);
        assert!(half > 0.3 && half < 0.6, "{half}");
    }
}
