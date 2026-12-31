//! One pure pass over a read source, before fitting: what would make the job fail or give a poor garment, each as a
//! sentence for the player. Fatal stops the job; a Warn is passed on with the result. Nothing is read from disk here.

use crate::body::Body;
use crate::fit::to_clothing;
use crate::fitfile::{MGF_MAX_TRIANGLES, MGF_MAX_VERTICES};
use crate::pipeline::TRIANGLE_BUDGET;
use crate::source::Source;
use crate::util::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Fatal,
    Warn,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub level: Level,
    pub text: String,
}

/// A side longer than this is read but costs memory for nothing: the fit samples colours only.
pub const BIG_TEXTURE: usize = 8192;
/// Model size beyond this many times the body (either way) is taken as other units.
const UNITS_RATIO: f32 = 4.0;
/// Model size beyond this many times the body (either way) cannot be a garment at all.
const NO_GARMENT_RATIO: f32 = 1.0e5;
/// Distance of the model from the body, in the larger of the two sizes.
const FAR_OFFSET: f32 = 1.5;

fn fatal(out: &mut Vec<Finding>, t: impl Into<String>) {
    out.push(Finding { level: Level::Fatal, text: t.into() });
}
fn warn(out: &mut Vec<Finding>, t: impl Into<String>) {
    out.push(Finding { level: Level::Warn, text: t.into() });
}

/// The first fatal sentence, if any.
pub fn first_fatal(f: &[Finding]) -> Option<&str> {
    f.iter().find(|x| x.level == Level::Fatal).map(|x| x.text.as_str())
}

/// The warning sentences, in order.
pub fn warnings(f: &[Finding]) -> Vec<String> {
    f.iter().filter(|x| x.level == Level::Warn).map(|x| x.text.clone()).collect()
}

/// All findings of `s` against body `b`. Never panics, whatever the source holds.
pub fn check(s: &Source, b: &Body) -> Vec<Finding> {
    let mut out = vec![];
    if s.parts.is_empty() {
        fatal(&mut out, "there is no mesh in the file");
        return out;
    }
    let (mut verts, mut tris) = (0usize, 0usize);
    let (mut bad_pos, mut bad_nrm, mut bad_uv, mut bad_idx, mut flat, mut skinned) = (false, false, false, false, 0usize, false);
    let mut pts: Vec<V3> = vec![];
    for p in &s.parts {
        verts += p.pos.len();
        tris += p.idx.len() / 3;
        bad_pos |= p.pos.iter().any(|v| !finite(*v));
        bad_nrm |= p.nrm.iter().any(|v| !finite(*v));
        bad_uv |= p.uv.iter().any(|v| !v[0].is_finite() || !v[1].is_finite());
        bad_idx |= p.idx.len() % 3 != 0 || p.idx.iter().any(|i| *i as usize >= p.pos.len());
        skinned |= p.skinned();
        if !bad_pos && !bad_idx {
            for t in p.idx.chunks_exact(3) {
                let (a, c, d) = (p.pos[t[0] as usize], p.pos[t[1] as usize], p.pos[t[2] as usize]);
                if t[0] == t[1] || t[1] == t[2] || t[0] == t[2] || len(cross(sub(c, a), sub(d, a))) <= 1e-12 {
                    flat += 1;
                }
            }
        }
        pts.extend(p.pos.iter().copied().filter(|v| finite(*v)));
    }
    if bad_pos {
        fatal(&mut out, "the model has points that are not numbers: export it again");
    }
    if bad_nrm {
        fatal(&mut out, "the model has surface directions that are not numbers: export it again");
    }
    if bad_uv {
        fatal(&mut out, "the model has texture coordinates that are not numbers: export it again");
    }
    if bad_idx {
        fatal(&mut out, "a triangle of the model points past its vertices");
    }
    if tris == 0 {
        fatal(&mut out, "the model has no triangles");
    } else if !bad_pos && !bad_idx && flat == tris {
        fatal(&mut out, "every triangle of the model is flat: nothing can be fitted");
    } else if flat > 0 {
        warn(&mut out, format!("{flat} flat triangles are left out of the fit"));
    }
    if tris > TRIANGLE_BUDGET {
        warn(&mut out, format!("the model has {tris} triangles: it is made lighter, down to {TRIANGLE_BUDGET}"));
    }
    if verts > MGF_MAX_VERTICES || tris > MGF_MAX_TRIANGLES {
        warn(&mut out, "the model is larger than one piece can be: choose fewer meshes if it is refused");
    }
    for (i, pic) in s.pictures.iter().enumerate() {
        if pic.w == 0 || pic.h == 0 || pic.rgba.len() < pic.w.saturating_mul(pic.h).saturating_mul(4) {
            warn(&mut out, format!("texture {} is empty: the material colour is used instead", i + 1));
        } else if pic.w > BIG_TEXTURE || pic.h > BIG_TEXTURE {
            warn(&mut out, format!("texture {} is {}x{}: it is only used for colour", i + 1, pic.w, pic.h));
        }
    }
    for n in &s.notes {
        warn(&mut out, n.clone());
    }
    if skinned || !s.bones.is_empty() {
        warn(&mut out, "the model has its own skeleton: the weights are made again from the body");
    }
    if bad_pos || pts.is_empty() {
        return out;
    }
    // size and place against the body, in the body's axes
    let m = Boxf::of(pts.iter().map(|v| to_clothing(*v)).collect::<Vec<_>>().iter());
    let body = Boxf::of(b.pos.iter());
    let (ms, mb) = (m.most(), body.most());
    if !(mb > 0.0) {
        return out;
    }
    if !(ms > 0.0) || !ms.is_finite() {
        fatal(&mut out, "the model has no size");
        return out;
    }
    let ratio = ms / mb;
    if ratio > NO_GARMENT_RATIO || ratio < 1.0 / NO_GARMENT_RATIO {
        fatal(&mut out, "the model is far too large or too small to be a garment: check its units");
    } else if ratio > UNITS_RATIO || ratio < 1.0 / UNITS_RATIO {
        warn(&mut out, format!("the model is {ratio:.2} times the body: it is resized, but check its units"));
    }
    let off = len(sub(m.centre(), body.centre())) / ms.max(mb);
    if off > FAR_OFFSET {
        warn(&mut out, "the model is far from the body: the fit may not land where expected");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::body::mannequin;
    use crate::source::{Part, Picture};

    /// A box-ish part of two triangles, `s` metres wide at `at` (glTF axes).
    fn part(s: f32, at: V3) -> Part {
        let pos = vec![[at[0], at[1], at[2]], [at[0] + s, at[1], at[2]], [at[0], at[1] + s, at[2]], [at[0] + s, at[1] + s, at[2]]];
        Part { pos, nrm: vec![[0.0, 0.0, 1.0]; 4], uv: vec![[0.0; 2]; 4], idx: vec![0, 1, 2, 1, 3, 2], ..Part::default() }
    }
    fn src(p: Part) -> Source {
        Source { parts: vec![p], ..Source::default() }
    }
    fn run(s: &Source) -> Vec<Finding> {
        check(s, &mannequin(1))
    }
    fn has(f: &[Finding], l: Level, w: &str) -> bool {
        f.iter().any(|x| x.level == l && x.text.contains(w))
    }

    #[test]
    fn clean_source_has_no_findings() {
        assert!(run(&src(part(0.5, [-0.25, 0.8, 0.0]))).is_empty());
    }
    #[test]
    fn empty_source_is_fatal() {
        let f = run(&Source::default());
        assert_eq!(first_fatal(&f), Some("there is no mesh in the file"));
    }
    #[test]
    fn non_finite_data_is_fatal_and_does_not_panic() {
        let mut p = part(0.5, [0.0; 3]);
        p.pos[1][0] = f32::NAN;
        assert!(has(&run(&src(p)), Level::Fatal, "points that are not"));
        let mut p = part(0.5, [0.0; 3]);
        p.nrm[0][2] = f32::INFINITY;
        assert!(has(&run(&src(p)), Level::Fatal, "surface directions"));
        let mut p = part(0.5, [0.0; 3]);
        p.uv[3][1] = f32::NAN;
        assert!(has(&run(&src(p)), Level::Fatal, "texture coordinates"));
    }
    #[test]
    fn bad_indices_are_fatal() {
        let mut p = part(0.5, [0.0; 3]);
        p.idx[4] = 99;
        assert!(has(&run(&src(p)), Level::Fatal, "points past"));
        let mut p = part(0.5, [0.0; 3]);
        p.idx.pop();
        assert!(has(&run(&src(p)), Level::Fatal, "points past"));
        let mut p = part(0.5, [0.0; 3]);
        p.idx.clear();
        assert!(has(&run(&src(p)), Level::Fatal, "no triangles"));
    }
    #[test]
    fn flat_triangles_warn_or_stop() {
        let mut p = part(0.5, [-0.25, 0.8, 0.0]);
        p.idx.extend_from_slice(&[0, 0, 1]);
        let f = run(&src(p));
        assert!(has(&f, Level::Warn, "1 flat"), "{f:?}");
        let mut p = part(0.5, [0.0; 3]);
        p.idx = vec![0, 0, 1, 2, 2, 3];
        assert!(has(&run(&src(p)), Level::Fatal, "every triangle"));
        let mut p = part(0.5, [0.0; 3]);
        p.pos = vec![[0.0; 3]; 4];
        assert!(has(&run(&src(p)), Level::Fatal, "every triangle"));
    }
    #[test]
    fn heavy_models_warn() {
        let mut p = part(0.5, [-0.25, 0.8, 0.0]);
        p.idx = p.idx.iter().cycle().take(3 * (MGF_MAX_TRIANGLES + 1)).copied().collect();
        let f = run(&src(p));
        assert!(has(&f, Level::Warn, "made lighter"));
        assert!(has(&f, Level::Warn, "larger than one piece"));
        assert!(first_fatal(&f).is_none());
    }
    #[test]
    fn textures_missing_empty_or_huge_warn() {
        let mut s = src(part(0.5, [-0.25, 0.8, 0.0]));
        s.notes.push("texture 'a.png' not used: the texture is damaged; its material colour is used instead".into());
        s.pictures.push(Picture { w: 0, h: 0, rgba: vec![] });
        s.pictures.push(Picture { w: BIG_TEXTURE + 1, h: 1, rgba: vec![0; (BIG_TEXTURE + 1) * 4] });
        s.pictures.push(Picture { w: 2, h: 2, rgba: vec![0; 4] });
        let f = run(&s);
        assert!(has(&f, Level::Warn, "a.png"));
        assert!(has(&f, Level::Warn, "texture 1 is empty"));
        assert!(has(&f, Level::Warn, "texture 2 is 8193x1"));
        assert!(has(&f, Level::Warn, "texture 3 is empty"));
        assert_eq!(warnings(&f).len(), 4);
        assert!(first_fatal(&f).is_none());
    }
    #[test]
    fn units_far_off_the_body() {
        // a model in centimetres: 50 wide
        let f = run(&src(part(50.0, [-25.0, 80.0, 0.0])));
        assert!(has(&f, Level::Warn, "check its units") && first_fatal(&f).is_none(), "{f:?}");
        assert!(has(&run(&src(part(0.1, [-0.05, 0.9, 0.0]))), Level::Warn, "check its units"));
        assert!(has(&run(&src(part(1.0e7, [0.0; 3]))), Level::Fatal, "far too large"));
        assert!(has(&run(&src(part(1.0e-7, [0.0, 0.8, 0.0]))), Level::Fatal, "far too"));
    }
    #[test]
    fn model_without_size_is_fatal() {
        let mut p = part(0.5, [0.0; 3]);
        p.pos = vec![[1.0, 1.0, 1.0]; 4];
        // all triangles flat is reported first; the size is still not a panic
        let f = run(&src(p));
        assert!(first_fatal(&f).is_some());
    }
    #[test]
    fn far_from_the_body_warns() {
        let f = run(&src(part(0.5, [30.0, 0.8, 0.0])));
        assert!(has(&f, Level::Warn, "far from the body"), "{f:?}");
        assert!(run(&src(part(0.5, [-0.25, 0.8, 0.0]))).iter().all(|x| !x.text.contains("far from")));
    }
    #[test]
    fn own_skeleton_is_reported_only() {
        let mut p = part(0.5, [-0.25, 0.8, 0.0]);
        p.joints = vec![[0; 8]; 4];
        p.weights = vec![[1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]; 4];
        let f = run(&src(p));
        assert!(has(&f, Level::Warn, "own skeleton") && first_fatal(&f).is_none());
    }
}
