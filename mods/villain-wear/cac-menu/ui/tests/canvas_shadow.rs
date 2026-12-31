//! Shadows under a clip: the cached coverage mask must give the same pixels as drawing without a clip and keeping
//! only the clip, including clips that only touch (or miss) the shadow's box at a fractional edge.

use cac_ui::canvas::{Canvas, Color, Rect};

fn draw(w: u32, h: u32, clip: Option<Rect>, r: Rect, rad: f32, blur: f32, dy: f32, c: Color) -> Canvas {
    let mut cv = Canvas::new(w, h);
    if let Some(cl) = clip {
        cv.set_clip(cl);
    }
    cv.shadow_rrect(r, rad, blur, dy, c);
    cv
}

fn check(w: u32, h: u32, clip: Rect, r: Rect, rad: f32, blur: f32, dy: f32) {
    let c = Color { r: 10, g: 20, b: 30, a: 255 };
    let full = draw(w, h, None, r, rad, blur, dy, c);
    let clipped = draw(w, h, Some(clip), r, rad, blur, dy, c);
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let inside = x as f32 + 0.5 >= clip.x && x as f32 + 0.5 < clip.right() && y as f32 + 0.5 >= clip.y && y as f32 + 0.5 < clip.bottom();
            let want: &[u8] = if inside { &full.px[i..i + 4] } else { &[0, 0, 0, 0] };
            let got = &clipped.px[i..i + 4];
            let off = want.iter().zip(got).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap();
            assert!(off <= 2, "clip {clip:?} rect {r:?}: pixel ({x},{y}) {got:?}, want {want:?}");
        }
    }
}

#[test]
fn a_clip_beside_the_shadow_box_paints_nothing_outside_the_shadow() {
    // found by the redraw review: the clip starts 0.23 px right of the shadow's box
    check(60, 48, Rect::new(46.07, 0.0, 14.0, 48.0), Rect::new(3.67, 35.56, 9.83, 68.46), 8.2, 31.35, 3.24);
}

#[test]
fn clipped_shadows_match_the_unclipped_shadow_inside_the_clip() {
    let r = Rect::new(20.3, 18.7, 30.2, 22.6);
    for k in 0..40 {
        let f = k as f32 * 0.37;
        // clips sliding across each edge of the shadow's box, with fractional edges
        for clip in [
            Rect::new(f, 0.0, 9.5, 80.0),
            Rect::new(50.0 + f, 0.0, 12.25, 80.0),
            Rect::new(0.0, f, 90.0, 7.75),
            Rect::new(0.0, 45.0 + f, 90.0, 11.5),
            Rect::new(10.0 + f, 10.0 + f * 0.5, 20.0, 15.0),
        ] {
            check(90, 80, clip, r, 6.0, 12.5, 2.5);
        }
    }
}
