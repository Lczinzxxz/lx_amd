//! The live preview as an interface: the editor asks for a camera around the player while it is open.
//! Nothing implements it yet. What is known (findings/C-preview-camera.md, static only): the game's
//! camera is a 64-byte block at RVA 0xa02cf40 (right/forward/up vectors at +0x00/0x10/0x20, packed
//! position at +0x30, FOV at 0xa02cf90) written after the call at 0xa81960; the player ped is at
//! 0xab56e38 with position at +0x70; slowing the world is `SET_TIME_SCALE` plus the clock-pause byte
//! at 0x8004560. Whether the ped's level of detail follows that camera is untested.

use crate::game::GameError;

/// A camera orbiting the player. Angles in degrees, distance in metres from the ped's centre.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Orbit {
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
}

impl Orbit {
    /// Keeps the camera usable: any yaw wraps to [0, 360), pitch stays within +-80 degrees so the
    /// view never flips over the poles, distance stays within [0.5, 6] metres. NaN values fall back
    /// to a front view at 2.5 m.
    pub fn clamped(self) -> Orbit {
        let finite = |v: f32, fallback: f32| if v.is_finite() { v } else { fallback };
        Orbit {
            yaw: finite(self.yaw, 0.0).rem_euclid(360.0),
            pitch: finite(self.pitch, 0.0).clamp(-80.0, 80.0),
            distance: finite(self.distance, 2.5).clamp(0.5, 6.0),
        }
    }
}

/// Game-side preview. Methods are called on the game thread, like `Game`.
pub trait Preview {
    /// Takes the camera and slows the world.
    fn enter(&mut self) -> Result<(), GameError> {
        Err(GameError::Unsupported)
    }
    /// Moves the camera (already clamped by the caller).
    fn orbit(&mut self, _to: Orbit) -> Result<(), GameError> {
        Err(GameError::Unsupported)
    }
    /// Gives the camera and the world's speed back. Must be safe to call when `enter` failed.
    fn leave(&mut self) -> Result<(), GameError> {
        Err(GameError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orbit_is_kept_in_range() {
        let o = Orbit { yaw: -90.0, pitch: 120.0, distance: 0.0 }.clamped();
        assert_eq!(o, Orbit { yaw: 270.0, pitch: 80.0, distance: 0.5 });
        let o = Orbit { yaw: 725.0, pitch: -200.0, distance: 99.0 }.clamped();
        assert_eq!(o, Orbit { yaw: 5.0, pitch: -80.0, distance: 6.0 });
        let o = Orbit { yaw: f32::NAN, pitch: f32::INFINITY, distance: f32::NAN }.clamped();
        assert_eq!(o, Orbit { yaw: 0.0, pitch: 0.0, distance: 2.5 });
    }

    #[test]
    fn a_preview_that_implements_nothing_says_so() {
        struct None_;
        impl Preview for None_ {}
        let mut p = None_;
        assert_eq!(p.enter(), Err(GameError::Unsupported));
        assert_eq!(p.orbit(Orbit { yaw: 0.0, pitch: 0.0, distance: 2.0 }), Err(GameError::Unsupported));
        assert_eq!(p.leave(), Err(GameError::Unsupported));
    }
}
