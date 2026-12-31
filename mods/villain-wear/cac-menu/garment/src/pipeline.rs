//! The whole fit, from a plan and a source to a fitted garment: the work the background thread does. Port of Modmee
//! 0.41.1 garment_studio/gs_pipeline.hpp `fit` (GPL-3.0-or-later). The body is passed in (the mannequin here; the
//! game's own body pieces are phase 2), so nothing in this module reads the game.

use crate::body::*;
use crate::colour;
use crate::fit;
use crate::fitfile::*;
use crate::garment::*;
use crate::plan::Plan;
use crate::sha256::{sha256, to_hex};
use crate::source::{self, Source};
use crate::util::*;
use std::path::Path;

pub const FIT_TITLE: &str = "Villain Wear garment fit 1";
pub const TRIANGLE_BUDGET: usize = 40000;

pub struct FitOut {
    pub f: Fitted,
    /// Text for the player and the logs; the fit.mgf hash line and "end" are added when it is written.
    pub summary: String,
    pub notes: Vec<String>,
}

pub fn file_sha256(p: &Path) -> Res<(String, u64)> {
    let d = std::fs::read(p).map_err(|_| Error("the garment file cannot be read".into()))?;
    Ok((to_hex(&sha256(&d)), d.len() as u64))
}

pub fn mannequin_name(n: &str) -> bool {
    const WORDS: [&str; 22] = [
        "mannequin", "manikin", "body", "skin", "avatar", "figure", "human", "dummy", "nude", "naked", "head", "eye", "teeth", "tongue", "lash", "brow", "hair",
        "nail", "base_mesh", "basemesh", "genesis", "model_body",
    ];
    let s = lower(n);
    WORDS.iter().any(|w| s.contains(w))
}

/// A closed shape as tall as the whole file, beside other meshes: a body under the clothes (glTF: y up).
pub fn mannequin_part(p: &source::Part, all: &Boxf) -> bool {
    if mannequin_name(&p.name) || mannequin_name(&p.material) {
        return true;
    }
    let b = Boxf::of(p.pos.iter());
    if b.size()[1] < 0.85 * all.size()[1] {
        return false;
    }
    let mut edges: std::collections::HashMap<(u32, u32), u32> = std::collections::HashMap::new();
    for t in p.idx.chunks_exact(3) {
        for k in 0..3 {
            let (a, c) = (t[k], t[(k + 1) % 3]);
            *edges.entry((a.min(c), a.max(c))).or_insert(0) += 1;
        }
    }
    let open = edges.values().filter(|n| **n == 1).count();
    open * 50 < edges.len()
}

/// The average colour of one source part (its picture sampled over up to 500 triangles).
pub fn part_colour(s: &Source, pi: usize) -> [u8; 3] {
    let p = &s.parts[pi];
    let w = Work { pos: p.pos.clone(), idx: p.idx.clone(), uv: p.uv.clone(), any_uv: !p.uv.is_empty(), part: vec![0; p.pos.len()], ..Work::default() };
    let inp = colour::Input { pictures: &s.pictures, picture_of_part: vec![p.picture], colour_of_part: vec![p.colour] };
    let step = (w.triangles() / 500).max(1);
    let (mut sum, mut n) = ([0.0f64; 3], 0usize);
    let mut t = 0;
    while t < w.triangles() {
        let c = colour::colour_of(&w, &inp, t);
        for k in 0..3 {
            sum[k] += f64::from(c[k]);
        }
        n += 1;
        t += step;
    }
    if n == 0 {
        return p.colour;
    }
    [(sum[0] / n as f64 + 0.5) as u8, (sum[1] / n as f64 + 0.5) as u8, (sum[2] / n as f64 + 0.5) as u8]
}

/// The fit of the chosen parts of an already read source onto `b`.
pub fn fit_source(plan: &Plan, s: &Source, b: &Body, job: &Job) -> Res<FitOut> {
    let mut notes: Vec<String> = vec![];
    for &p in &plan.parts {
        if p >= s.parts.len() {
            return fail("a chosen mesh is not in the file any more: choose the file again");
        }
    }
    let grid = Grid::build(b, 0.03)?;
    // the working mesh in the clothing space, still in the file's units
    let mut w = Work { any_uv: plan.parts.iter().all(|p| !s.parts[*p].uv.is_empty()), ..Work::default() };
    let mut inp = colour::Input { pictures: &s.pictures, picture_of_part: vec![], colour_of_part: vec![] };
    for &pi in &plan.parts {
        let p = &s.parts[pi];
        let first = w.pos.len() as u32;
        let part = inp.picture_of_part.len() as u16;
        inp.picture_of_part.push(if w.any_uv { p.picture } else { None });
        inp.colour_of_part.push(p.colour);
        for v in 0..p.pos.len() {
            w.pos.push(fit::to_clothing(p.pos[v]));
            w.nrm.push(fit::to_clothing(p.nrm[v]));
            w.uv.push(if p.uv.is_empty() { [0.0; 2] } else { p.uv[v] });
            w.part.push(part);
            if p.skinned() {
                w.sj.push(p.joints[v]);
                w.sw.push(p.weights[v]);
            } else {
                w.sj.push([0; 8]);
                w.sw.push([0.0; 8]);
            }
            w.skinned |= p.skinned();
        }
        w.idx.extend(p.idx.iter().map(|i| first + i));
    }
    if w.idx.is_empty() {
        return fail("no mesh is chosen");
    }
    if !w.skinned {
        w.sj.clear();
        w.sw.clear();
    }
    job.check()?;
    colour::refine(&mut w, &inp, job, 36000)?;
    colour::sample(&mut w, &inp);
    let mut pl = fit::pose(&mut w, s, b);
    if !pl.posed {
        let bn = fit::by_box(&mut w, plan.kind, b)?;
        pl.notes.extend(bn.notes);
        fit::limbs_by_place(&mut w, plan.kind, b);
    } else if plan.kind.rigid() {
        fit::limbs_by_place(&mut w, plan.kind, b);
    }
    notes.extend(pl.notes.iter().cloned());
    let centre = Boxf::of(w.pos.iter()).centre();
    {
        let Work { pos, nrm, .. } = &mut w;
        fit::adjust(pos, nrm, &plan.adjust);
    }
    let paint = colour::paint(&mut w, plan.colours, job)?;
    weld(&mut w);
    let clear = fit::push_out(&mut w, &grid, plan.kind, job, 0.0035, 0.0055)?;
    normals(&mut w);
    let mut skin = fit::weigh(&w, b, &grid, plan.kind, job)?;
    if w.triangles() > TRIANGLE_BUDGET {
        let before = w.triangles();
        fit::lighten(&mut w, &mut skin, TRIANGLE_BUDGET, job)?;
        normals(&mut w);
        notes.push(format!("made lighter: {before} -> {} triangles", w.triangles()));
    }
    if w.pos.len() > MGF_MAX_VERTICES || w.triangles() > MGF_MAX_TRIANGLES {
        return fail("the garment is too large for one piece: choose fewer meshes");
    }
    let mut colours = paint.colours.clone();
    for (r, c) in colours.iter_mut().enumerate() {
        let v = plan.region_rgb[r];
        if v >= 0 {
            *c = [(v >> 16) as u8, (v >> 8) as u8, v as u8];
        }
    }
    // a light body for the preview
    let (body_pos, body_idx) = {
        let mut bw = Work { pos: b.pos.clone(), nrm: b.nrm.clone(), idx: b.tris.iter().flatten().copied().collect(), part: vec![0; b.pos.len()], region: vec![0; b.pos.len()], ..Work::default() };
        weld(&mut bw);
        let mut none = fit::Skin { joint: vec![[0; 4]; bw.pos.len()], weight: vec![[0.0; 4]; bw.pos.len()] };
        if bw.triangles() > 8000 {
            fit::lighten(&mut bw, &mut none, 8000, job)?;
        }
        (bw.pos, bw.idx)
    };
    let f = Fitted {
        sex: plan.sex,
        kind: plan.kind,
        posed: pl.posed,
        real_body: b.real,
        adjust: plan.adjust,
        centre,
        pos: w.pos,
        nrm: w.nrm,
        uv: w.uv,
        region: w.region,
        weld: w.weld,
        idx: w.idx,
        joint: skin.joint,
        weight: skin.weight,
        auto_colours: paint.colours,
        region_area: paint.area,
        colours,
        body_pos,
        body_idx,
    };
    // the summary
    let hex = |c: [u8; 3]| rgb_hex(u32::from(c[0]) << 16 | u32::from(c[1]) << 8 | u32::from(c[2]));
    let mut t = format!("{FIT_TITLE}\n");
    t += &format!("plan_sha256 {}\nshape_key {}\nsource_sha256 {}\n", to_hex(&sha256(plan.text().as_bytes())), plan.shape_key(), plan.source_sha256);
    t += &format!("body {}\nsex {}\nkind {}\nposed {}\n", if b.real { "reference" } else { "mannequin" }, plan.sex, plan.kind.key(), u8::from(pl.posed));
    t += &format!("vertices {}\ntriangles {}\nregions {}\n", f.pos.len(), f.triangles(), f.colours.len());
    for r in 0..f.colours.len() {
        t += &format!("region {r} {} {} {:.4}\n", hex(f.auto_colours[r]), hex(f.colours[r]), f.region_area[r]);
    }
    t += &format!("clearance {} {} {:.1} {:.1}\n", clear.pushed, clear.inside_after, clear.min_gap * 1000.0, clear.max_push * 1000.0);
    if clear.inside_after > 0 {
        notes.push(format!("{} points stay inside the body: adjust the fit", clear.inside_after));
    }
    if clear.max_push > 0.06 {
        notes.push(format!("pushed out up to {:.0} mm: try Size or Position", clear.max_push * 1000.0));
    }
    for n in notes.iter().chain(s.notes.iter()) {
        t += &format!("note {}\n", label_text(n, 160));
    }
    Ok(FitOut { f, summary: t, notes })
}

/// The fit from the plan's file on disk, on the built-in mannequin (the file must be the one that was chosen).
pub fn fit_plan(plan: &Plan, job: &Job) -> Res<FitOut> {
    let path = Path::new(&plan.source);
    let (sha, size) = file_sha256(path)?;
    if sha != plan.source_sha256 || size != plan.source_size {
        return fail("the garment file changed since it was chosen: choose it again");
    }
    let s = source::read(path, job)?;
    fit_source(plan, &s, &mannequin(plan.sex), job)
}

/// A kit name from the fit: short, stable for the same fit.
pub fn kit_name(fit_sha: &str) -> String {
    format!("gs{}", &fit_sha[..8.min(fit_sha.len())])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box-shaped "shirt" in glTF axes (y up, facing +z), in centimetres, as an OBJ.
    fn shirt_obj() -> String {
        let mut s = String::from("o shirt\n");
        let (w, h, d) = (25.0f32, 30.0f32, 15.0f32);
        for y in [0.0, h] {
            for (x, z) in [(-w, -d), (w, -d), (w, d), (-w, d)] {
                s += &format!("v {x} {y} {z}\n");
            }
        }
        // sides (outward), bottom and top left open like a tube
        for k in 0..4 {
            let (a, b) = (k + 1, (k + 1) % 4 + 1);
            s += &format!("f {a} {b} {}\nf {a} {} {}\n", b + 4, b + 4, a + 4);
        }
        s
    }

    #[test]
    fn obj_shirt_fits_mannequin_end_to_end() {
        let dir = std::env::temp_dir().join(format!("cac-garment-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shirt.obj");
        std::fs::write(&path, shirt_obj()).unwrap();
        let (sha, size) = file_sha256(&path).unwrap();
        let mut plan = Plan { source: path.to_string_lossy().into(), source_sha256: sha, source_size: size, sex: 1, kind: Kind::Top, parts: vec![0], colours: 2, ..Plan::default() };
        let out = fit_plan(&plan, &Job::default()).unwrap();
        let f = &out.f;
        assert!(f.triangles() > 0 && f.pos.len() == f.weld.len());
        assert!(f.weight.iter().all(|w| (w.iter().sum::<f32>() - 1.0).abs() < 1e-3));
        assert!(!f.body_pos.is_empty());
        // it sits on the torso: its box is inside the neck-to-hip range of the body
        let b = mannequin(1);
        let bb = Boxf::of(f.pos.iter());
        assert!(bb.lo[2] > b.joint_at(THIGH, 1)[2] - 0.15 && bb.hi[2] < b.neck + 0.15, "{:?}", bb);
        assert!(out.summary.starts_with(FIT_TITLE) && out.summary.contains("posed 0"));
        // round-trips through the fit file
        let g = mgf_read(&mgf_write(f).unwrap()).unwrap();
        assert_eq!(g.idx, f.idx);
        // same plan, same geometry; a colour override changes only the colours
        let again = fit_plan(&plan, &Job::default()).unwrap();
        assert_eq!(again.f.pos, f.pos);
        plan.region_rgb[0] = 0x102030;
        let c = fit_plan(&plan, &Job::default()).unwrap();
        assert_eq!(c.f.pos, f.pos);
        assert_eq!(c.f.colours[0], [0x10, 0x20, 0x30]);
        // a changed file is refused
        std::fs::write(&path, format!("{}# x\n", shirt_obj())).unwrap();
        assert!(fit_plan(&plan, &Job::default()).is_err());
        // a cancelled job stops
        let job = Job { cancel: Some(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true))) };
        assert!(fit_source(&plan, &source::read(&path, &Job::default()).unwrap(), &b, &job).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mannequin_names_are_found() {
        assert!(mannequin_name("Body_Mesh"));
        assert!(mannequin_name("EyeLeft"));
        assert!(!mannequin_name("jacket"));
    }
}
