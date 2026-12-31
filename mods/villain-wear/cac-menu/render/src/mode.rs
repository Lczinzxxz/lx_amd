//! What the overlay draws this frame, shared by the Direct3D 12 and the PengVIn (Vulkan) backends, plus the
//! fixed-size word encoding the Windows hook keeps in an atomic cell so the mode can change at run time.

/// Number of u32 words in the packed form of a [`Mode`].
pub const MODE_WORDS: usize = 9;

/// What the overlay draws this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Off,
    /// step 2: a solid colour rectangle (premultiplied RGBA f32, written as is by ClearRenderTargetView, no
    /// blending) at a pixel rect, drawn without any shader. The PengVIn backend has no such path and draws nothing.
    SolidRect { x: u32, y: u32, w: u32, h: u32, rgba: [f32; 4] },
    /// step 3: the published canvas as a textured quad.
    Canvas,
}

impl Mode {
    pub fn to_words(&self) -> [u32; MODE_WORDS] {
        match self {
            Mode::Off => [0; MODE_WORDS],
            Mode::SolidRect { x, y, w, h, rgba } => {
                [1, *x, *y, *w, *h, rgba[0].to_bits(), rgba[1].to_bits(), rgba[2].to_bits(), rgba[3].to_bits()]
            }
            Mode::Canvas => [2, 0, 0, 0, 0, 0, 0, 0, 0],
        }
    }

    /// Unknown tags decode to `Off`.
    pub fn from_words(w: [u32; MODE_WORDS]) -> Mode {
        match w[0] {
            1 => Mode::SolidRect {
                x: w[1],
                y: w[2],
                w: w[3],
                h: w[4],
                rgba: [f32::from_bits(w[5]), f32::from_bits(w[6]), f32::from_bits(w[7]), f32::from_bits(w[8])],
            },
            2 => Mode::Canvas,
            _ => Mode::Off,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let r = Mode::SolidRect { x: 1, y: 2, w: 3, h: 4, rgba: [0.5, 0.25, 0.125, 1.0] };
        for m in [Mode::Off, Mode::Canvas, r] {
            assert_eq!(Mode::from_words(m.to_words()), m);
        }
    }

    #[test]
    fn unknown_tag_is_off() {
        let mut w = [0u32; MODE_WORDS];
        w[0] = 77;
        assert_eq!(Mode::from_words(w), Mode::Off);
        assert_eq!(Mode::from_words([0; MODE_WORDS]), Mode::Off);
    }

    #[test]
    fn canvas_words_are_stable() {
        assert_eq!(Mode::Canvas.to_words(), [2, 0, 0, 0, 0, 0, 0, 0, 0]);
    }
}
