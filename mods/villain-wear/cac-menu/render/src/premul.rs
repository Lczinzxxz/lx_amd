//! Premultiplied alpha. The overlay blends with ONE / INV_SRC_ALPHA, so the texture must hold colour already
//! multiplied by alpha. The UI canvas is straight alpha; conversion is exact (rounded) and per pixel.

/// `dst = premultiply(src)`, both RGBA, equal length (a multiple of 4).
pub fn premultiply_copy(src: &[u8], dst: &mut [u8]) {
    assert_eq!(src.len(), dst.len());
    // branch-free, so it vectorizes: floor((c * a + 127) / 255) == ((c * a + 128) * 257) >> 16 for every c, a in 0..=255
    // (an opaque pixel stays itself, a transparent one becomes zero)
    for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        let a = u32::from(s[3]);
        let m = |c: u8| (((u32::from(c) * a + 128) * 257) >> 16) as u8;
        d[0] = m(s[0]);
        d[1] = m(s[1]);
        d[2] = m(s[2]);
        d[3] = s[3];
    }
}

/// Premultiplies only the rows/columns inside `r` of a `w x h` RGBA canvas.
pub fn premultiply_copy_rect(src: &[u8], dst: &mut [u8], w: u32, h: u32, r: crate::dirty::Rect) {
    let r = r.clamp_to(w, h);
    if r.is_empty() {
        return;
    }
    let stride = w as usize * 4;
    let x0 = r.x as usize * 4;
    let row_bytes = r.w as usize * 4;
    for y in r.y..r.bottom() {
        let off = y as usize * stride + x0;
        premultiply_copy(&src[off..off + row_bytes], &mut dst[off..off + row_bytes]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_is_identity_transparent_is_zero_and_half_is_rounded() {
        let src = [10, 20, 30, 255, 200, 100, 50, 0, 255, 255, 255, 128, 1, 1, 1, 1];
        let mut dst = [9u8; 16];
        premultiply_copy(&src, &mut dst);
        assert_eq!(&dst[0..4], &[10, 20, 30, 255]);
        assert_eq!(&dst[4..8], &[0, 0, 0, 0]);
        assert_eq!(&dst[8..12], &[128, 128, 128, 128]);
        assert_eq!(&dst[12..16], &[0, 0, 0, 1]);
    }

    #[test]
    fn rounds_every_colour_and_alpha_exactly() {
        for a in 0..=255u32 {
            for c in 0..=255u32 {
                let mut d = [0u8; 4];
                premultiply_copy(&[c as u8, 0, 0, a as u8], &mut d);
                assert_eq!(u32::from(d[0]), (c * a + 127) / 255, "c={c} a={a}");
            }
        }
    }

    #[test]
    fn never_exceeds_alpha_for_every_value() {
        for a in 0..=255u32 {
            for c in [0u32, 1, 127, 128, 254, 255] {
                let mut d = [0u8; 4];
                premultiply_copy(&[c as u8, c as u8, c as u8, a as u8], &mut d);
                assert!(d[0] as u32 <= a, "c={c} a={a} -> {}", d[0]);
            }
        }
    }
}
