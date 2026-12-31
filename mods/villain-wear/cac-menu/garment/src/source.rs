//! Garments from outside the game, read for fitting: OBJ and glTF/GLB (.vrm is a glTF). Output is in glTF's axes
//! (y up, facing +z) and the file's own units. Nothing is written. Port of Modmee 0.41.1 garment_studio/gs_source.hpp
//! (GPL-3.0-or-later), which is inspired by Vice City Studio's garment_source.rs (DVS-code, GPL-3.0): that credit stays.
//! Only the picked file and plainly named files beside it are read. FBX is not read (Modmee reads it through Blender).

use crate::util::*;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const MODEL_LIMIT: u64 = 192 << 20;
pub const SIDE_LIMIT: u64 = 192 << 20;
pub const MAX_VERTICES: usize = 2_000_000;
pub const MAX_TRIANGLES: usize = 2_000_000;
pub const MAX_PARTS: usize = 1024;

#[derive(Clone, Debug, Default)]
pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct Part {
    pub name: String,
    pub material: String,
    pub pos: Vec<V3>,
    pub nrm: Vec<V3>,
    pub uv: Vec<V2>,
    pub idx: Vec<u32>,
    /// Bones of `Source::bones`; empty: hangs on none.
    pub joints: Vec<[u16; 8]>,
    pub weights: Vec<[f32; 8]>,
    /// sRGB; with a picture, what it is seen through.
    pub colour: [u8; 3],
    pub picture: Option<usize>,
}

impl Default for Part {
    fn default() -> Self {
        Part {
            name: String::new(),
            material: String::new(),
            pos: vec![],
            nrm: vec![],
            uv: vec![],
            idx: vec![],
            joints: vec![],
            weights: vec![],
            colour: [160, 160, 160],
            picture: None,
        }
    }
}

impl Part {
    pub fn skinned(&self) -> bool {
        !self.joints.is_empty()
    }
    pub fn triangles(&self) -> usize {
        self.idx.len() / 3
    }
}

#[derive(Clone, Debug, Default)]
pub struct Bone {
    pub name: String,
    pub parent: Option<usize>,
    pub at: V3,
}

#[derive(Clone, Debug, Default)]
pub struct Source {
    pub format: String,
    pub parts: Vec<Part>,
    pub bones: Vec<Bone>,
    pub pictures: Vec<Picture>,
    /// For the player: textures that could not be read.
    pub notes: Vec<String>,
}

// ------------------------------------------------------------------------------------------ helpers

/// A name beside the picked file: no folders above it, no drive, no URL. `%XX` decoded.
pub fn beside(dir: &Path, uri: &str) -> Option<PathBuf> {
    let b = uri.as_bytes();
    let mut name = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() + 0 && i + 2 <= b.len() - 1 {
            let h = std::str::from_utf8(&b[i + 1..i + 3]).ok()?;
            name.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            name.push(b[i]);
            i += 1;
        }
    }
    let name = String::from_utf8(name).ok()?;
    if name.is_empty() || name.contains(['/', '\\', ':']) || name == ".." || name == "." || name.starts_with('.') && name.contains("..") {
        return None;
    }
    if name.contains('\0') {
        return None;
    }
    Some(dir.join(name))
}

fn read_limited(p: &Path, limit: u64, what: &str) -> Res<Vec<u8>> {
    let md = std::fs::metadata(p).map_err(|_| Error(format!("the {what} cannot be read")))?;
    if md.len() > limit {
        return fail(format!("the {what} is too large"));
    }
    std::fs::read(p).map_err(|_| Error(format!("the {what} cannot be read")))
}

fn base64(s: &str) -> Res<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\r' | b'\n' | b' ' => continue,
            _ => return fail("the model has a damaged embedded file"),
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

/// PNG to RGBA8. Other picture kinds are not read here (the material colour is used instead).
pub fn decode_picture(d: &[u8]) -> Res<Picture> {
    if d.len() < 8 || &d[..8] != b"\x89PNG\r\n\x1a\n" {
        return fail("only PNG textures are read");
    }
    match crate::png_read::decode(d) {
        Ok((w, h, rgba)) => Ok(Picture { w, h, rgba }),
        Err(crate::png_read::PngError::Size) => fail("the texture size is not supported"),
        Err(crate::png_read::PngError::Damaged) => fail("the texture is damaged"),
    }
}

// ------------------------------------------------------------------------------------------ glTF

struct Acc<'a> {
    data: &'a [u8],
    stride: usize,
    count: usize,
    /// Components per element.
    n: usize,
    comp: u32,
    norm: bool,
}

impl Acc<'_> {
    fn raw(&self, i: usize, k: usize) -> &[u8] {
        let cs = comp_size(self.comp);
        let at = i * self.stride + k * cs;
        &self.data[at..at + cs]
    }
    fn f(&self, i: usize, k: usize) -> f32 {
        let b = self.raw(i, k);
        match self.comp {
            5126 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            5120 => {
                let v = f32::from(b[0] as i8);
                if self.norm { (v / 127.0).max(-1.0) } else { v }
            }
            5121 => {
                let v = f32::from(b[0]);
                if self.norm { v / 255.0 } else { v }
            }
            5122 => {
                let v = f32::from(i16::from_le_bytes([b[0], b[1]]));
                if self.norm { (v / 32767.0).max(-1.0) } else { v }
            }
            5123 => {
                let v = f32::from(u16::from_le_bytes([b[0], b[1]]));
                if self.norm { v / 65535.0 } else { v }
            }
            _ => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32,
        }
    }
    fn u(&self, i: usize, k: usize) -> u32 {
        let b = self.raw(i, k);
        match self.comp {
            5121 | 5120 => u32::from(b[0]),
            5123 | 5122 => u32::from(u16::from_le_bytes([b[0], b[1]])),
            _ => u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        }
    }
}

fn comp_size(c: u32) -> usize {
    match c {
        5120 | 5121 => 1,
        5122 | 5123 => 2,
        _ => 4,
    }
}

fn idx_of(v: &Value) -> Option<usize> {
    v.as_u64().map(|x| x as usize)
}

fn num(v: &Value, d: f64) -> f64 {
    v.as_f64().unwrap_or(d)
}

#[derive(Default)]
struct Mat {
    name: String,
    base: [f32; 4],
    texture: Option<usize>,
    set: usize,
}

struct Gltf<'a> {
    path: &'a Path,
    dir: PathBuf,
    job: &'a Job,
    doc: Value,
    bufs: Vec<Vec<u8>>,
    out: Source,
    side: u64,
    mats: Vec<Mat>,
    world: Vec<Mat4>,
    parent: Vec<Option<usize>>,
    placed: Vec<bool>,
    bone_of_node: Vec<Option<usize>>,
    texture_picture: Vec<Option<usize>>,
    vrm0: bool,
}

pub fn read_gltf_bytes(file: &[u8], dir: &Path, job: &Job) -> Res<Source> {
    let mut g = Gltf {
        path: dir,
        dir: dir.to_path_buf(),
        job,
        doc: Value::Null,
        bufs: vec![],
        out: Source::default(),
        side: 0,
        mats: vec![],
        world: vec![],
        parent: vec![],
        placed: vec![],
        bone_of_node: vec![],
        texture_picture: vec![],
        vrm0: false,
    };
    let _ = g.path;
    g.decode(file)?;
    Ok(g.out)
}

impl Gltf<'_> {
    fn arr(&self, key: &str) -> &[Value] {
        self.doc.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
    }

    fn decode(&mut self, file: &[u8]) -> Res<()> {
        let mut glb_bin: Option<Vec<u8>> = None;
        let json: &[u8];
        let owned;
        if file.len() >= 12 && &file[..4] == b"glTF" {
            let total = (u32::from_le_bytes([file[8], file[9], file[10], file[11]]) as usize).min(file.len());
            let mut at = 12;
            let mut j: Option<Vec<u8>> = None;
            while at + 8 <= total {
                let n = u32::from_le_bytes([file[at], file[at + 1], file[at + 2], file[at + 3]]) as usize;
                let t = &file[at + 4..at + 8];
                at += 8;
                if n > total - at {
                    return fail("the model file is damaged");
                }
                if t == b"JSON" && j.is_none() {
                    j = Some(file[at..at + n].to_vec());
                } else if t == b"BIN\0" && glb_bin.is_none() {
                    glb_bin = Some(file[at..at + n].to_vec());
                }
                at += (n + 3) & !3;
            }
            owned = j.ok_or_else(|| Error("the model file has no glTF description".into()))?;
            json = &owned;
        } else {
            json = file;
        }
        self.doc = serde_json::from_slice(json).map_err(|_| Error("the model file is not a readable glTF".into()))?;
        if !self.doc.is_object() {
            return fail("the model file is not a readable glTF");
        }
        self.vrm0 = self.doc["extensions"].get("VRM").is_some();
        self.check_extensions()?;
        self.load_buffers(glb_bin)?;
        self.load_pictures()?;
        self.load_materials();
        self.place_nodes()?;
        self.load_bones()?;
        self.load_meshes()?;
        if self.out.parts.is_empty() {
            return fail("there is no triangle mesh in the file");
        }
        self.out.format = if self.doc["extensions"].get("VRM").is_some() || self.doc["extensions"].get("VRMC_vrm").is_some() { "vrm" } else { "gltf" }.into();
        Ok(())
    }

    fn check_extensions(&self) -> Res<()> {
        for e in self.arr("extensionsRequired") {
            let n = e.as_str().unwrap_or("");
            if n == "KHR_draco_mesh_compression" {
                return fail("the model is compressed (Draco): export it again without compression");
            }
            if !matches!(n, "KHR_materials_pbrSpecularGlossiness" | "KHR_texture_transform" | "KHR_materials_unlit" | "KHR_mesh_quantization" | "KHR_materials_emissive_strength") {
                return fail(format!("the model needs an unsupported glTF extension ({})", label_text(n, 40)));
            }
        }
        Ok(())
    }

    fn side_file(&mut self, uri: &str, what: &str) -> Res<Vec<u8>> {
        if let Some(rest) = uri.strip_prefix("data:") {
            let comma = rest.find(',').ok_or_else(|| Error("the model has a damaged embedded file".into()))?;
            if !rest[..comma].ends_with(";base64") {
                return fail("the model has a damaged embedded file");
            }
            let d = base64(&rest[comma + 1..])?;
            self.side += d.len() as u64;
            if self.side > SIDE_LIMIT {
                return fail("the files beside the model are too large together");
            }
            return Ok(d);
        }
        if uri.contains("://") {
            return fail(format!("the {what} is a link, not a file beside the model"));
        }
        let p = beside(&self.dir, uri).ok_or_else(|| Error(format!("the {what} is outside the model's folder")))?;
        let d = read_limited(&p, SIDE_LIMIT, what)?;
        self.side += d.len() as u64;
        if self.side > SIDE_LIMIT {
            return fail("the files beside the model are too large together");
        }
        Ok(d)
    }

    fn load_buffers(&mut self, glb_bin: Option<Vec<u8>>) -> Res<()> {
        let n = self.arr("buffers").len();
        if n > 64 {
            return fail("the model has too many buffers");
        }
        let mut bufs = Vec::new();
        for i in 0..n {
            let b = self.arr("buffers")[i].clone();
            let want = b["byteLength"].as_u64().unwrap_or(0) as usize;
            let mut d = match b["uri"].as_str() {
                Some(u) => self.side_file(u, "buffer file")?,
                None if i == 0 => glb_bin.clone().ok_or_else(|| Error("the model has no binary part".into()))?,
                None => return fail("the model has a buffer without data"),
            };
            if d.len() < want {
                return fail("the model's data are shorter than it says");
            }
            d.truncate(want.max(0));
            bufs.push(d);
        }
        self.bufs = bufs;
        Ok(())
    }

    fn view(&self, index: usize) -> Res<(&[u8], Option<usize>)> {
        let v = self.arr("bufferViews").get(index).ok_or_else(|| Error("the model refers to a missing buffer view".into()))?;
        let b = idx_of(&v["buffer"]).ok_or_else(|| Error("the model's buffer view is damaged".into()))?;
        let off = idx_of(&v["byteOffset"]).unwrap_or(0);
        let n = idx_of(&v["byteLength"]).ok_or_else(|| Error("the model's buffer view is damaged".into()))?;
        let buf = self.bufs.get(b).ok_or_else(|| Error("the model's buffer view is damaged".into()))?;
        if off > buf.len() || n > buf.len() - off {
            return fail("the model's buffer view is damaged");
        }
        Ok((&buf[off..off + n], idx_of(&v["byteStride"])))
    }

    fn accessor(&self, index: usize, what: &str) -> Res<Acc<'_>> {
        let a = self.arr("accessors").get(index).ok_or_else(|| Error(format!("the model's {what} are missing")))?;
        let n = match a["type"].as_str().unwrap_or("") {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            "MAT4" => 16,
            _ => return fail(format!("the model's {what} are of an unknown kind")),
        };
        let comp = a["componentType"].as_u64().unwrap_or(0) as u32;
        if !matches!(comp, 5120 | 5121 | 5122 | 5123 | 5125 | 5126) {
            return fail(format!("the model's {what} are of an unknown kind"));
        }
        if a.get("sparse").is_some() {
            return fail("the model uses sparse data: export it again without");
        }
        let count = idx_of(&a["count"]).unwrap_or(0);
        let size = comp_size(comp) * n;
        let Some(bv) = idx_of(&a["bufferView"]) else {
            return fail(format!("the model's {what} have no data"));
        };
        let (v, stride) = self.view(bv)?;
        let off = idx_of(&a["byteOffset"]).unwrap_or(0);
        let stride = stride.filter(|s| *s > 0).unwrap_or(size);
        if stride < size {
            return fail("the model's data are damaged");
        }
        let need = if count > 0 { off.checked_add(stride.checked_mul(count - 1).unwrap_or(usize::MAX)).and_then(|x| x.checked_add(size)) } else { Some(0) };
        if need.is_none_or(|x| x > v.len()) {
            return fail(format!("the model's {what} run past their data"));
        }
        Ok(Acc { data: &v[off.min(v.len())..], stride, count, n, comp, norm: a["normalized"].as_bool().unwrap_or(false) })
    }

    fn load_pictures(&mut self) -> Res<()> {
        let images = self.arr("images").to_vec();
        if images.len() > 256 {
            return fail("the model has too many images");
        }
        let mut pic_of_image: Vec<Option<usize>> = vec![None; images.len()];
        let mut want = vec![false; images.len()];
        for t in self.arr("textures") {
            if let Some(s) = idx_of(&t["source"]).or_else(|| t["extensions"]["KHR_texture_basisu"]["source"].as_u64().map(|x| x as usize)) {
                if s < want.len() {
                    want[s] = true;
                }
            }
        }
        for (i, im) in images.iter().enumerate() {
            if !want[i] {
                continue;
            }
            self.job.check()?;
            let data: Res<Vec<u8>> = if let Some(u) = im["uri"].as_str() {
                self.side_file(u, "texture file")
            } else if let Some(bv) = idx_of(&im["bufferView"]) {
                self.view(bv).map(|(d, _)| d.to_vec())
            } else {
                fail("the texture has no data")
            };
            match data.and_then(|d| decode_picture(&d)) {
                Ok(p) => {
                    self.out.pictures.push(p);
                    pic_of_image[i] = Some(self.out.pictures.len() - 1);
                }
                Err(e) => {
                    let name = im["name"].as_str().or(im["uri"].as_str()).unwrap_or("");
                    let name = if name.starts_with("data:") { "" } else { name };
                    self.out.notes.push(format!("texture '{}' not used: {}; its material colour is used instead", label_text(name, 30), e));
                }
            }
        }
        self.texture_picture = self
            .arr("textures")
            .iter()
            .map(|t| idx_of(&t["source"]).and_then(|s| pic_of_image.get(s).copied().flatten()))
            .collect();
        Ok(())
    }

    fn load_materials(&mut self) {
        let mut mats = Vec::new();
        for m in self.arr("materials") {
            let mut r = Mat { base: [1.0; 4], name: m["name"].as_str().unwrap_or("").to_string(), ..Mat::default() };
            let pbr = &m["pbrMetallicRoughness"];
            if let Some(f) = pbr["baseColorFactor"].as_array().filter(|f| f.len() == 4) {
                for k in 0..4 {
                    r.base[k] = num(&f[k], 1.0) as f32;
                }
            }
            if let Some(t) = idx_of(&pbr["baseColorTexture"]["index"]) {
                r.texture = Some(t);
                r.set = idx_of(&pbr["baseColorTexture"]["texCoord"]).unwrap_or(0);
            }
            let sg = &m["extensions"]["KHR_materials_pbrSpecularGlossiness"];
            if sg.is_object() && r.texture.is_none() {
                if let Some(d) = sg["diffuseFactor"].as_array().filter(|f| f.len() == 4) {
                    for k in 0..4 {
                        r.base[k] = num(&d[k], 1.0) as f32;
                    }
                }
                if let Some(t) = idx_of(&sg["diffuseTexture"]["index"]) {
                    r.texture = Some(t);
                    r.set = idx_of(&sg["diffuseTexture"]["texCoord"]).unwrap_or(0);
                }
            }
            mats.push(r);
        }
        self.mats = mats;
    }

    fn local(n: &Value) -> Mat4 {
        if let Some(mm) = n["matrix"].as_array().filter(|a| a.len() == 16) {
            let mut m = [0.0f32; 16];
            for i in 0..16 {
                m[i] = num(&mm[i], if i % 5 == 0 { 1.0 } else { 0.0 }) as f32;
            }
            return Mat4(m);
        }
        let mut t = [0.0f32; 3];
        let mut s = [1.0f32; 3];
        let mut q = [0.0f32, 0.0, 0.0, 1.0];
        if let Some(a) = n["translation"].as_array().filter(|a| a.len() == 3) {
            for k in 0..3 {
                t[k] = num(&a[k], 0.0) as f32;
            }
        }
        if let Some(a) = n["rotation"].as_array().filter(|a| a.len() == 4) {
            for k in 0..4 {
                q[k] = num(&a[k], if k == 3 { 1.0 } else { 0.0 }) as f32;
            }
        }
        if let Some(a) = n["scale"].as_array().filter(|a| a.len() == 3) {
            for k in 0..3 {
                s[k] = num(&a[k], 1.0) as f32;
            }
        }
        let ql = q.iter().map(|x| x * x).sum::<f32>().sqrt();
        if ql > 1e-8 {
            q.iter_mut().for_each(|c| *c /= ql);
        }
        Mat4::trs(t, q, s)
    }

    fn place_nodes(&mut self) -> Res<()> {
        let nodes = self.arr("nodes").to_vec();
        if nodes.len() > 100_000 {
            return fail("the model has too many nodes");
        }
        self.world = vec![Mat4::default(); nodes.len()];
        self.parent = vec![None; nodes.len()];
        let mut seen = vec![false; nodes.len()];
        let scenes = self.arr("scenes");
        let sc = idx_of(&self.doc["scene"]).or(if scenes.is_empty() { None } else { Some(0) });
        let mut roots: Vec<usize> = vec![];
        if let Some(s) = sc.filter(|s| *s < scenes.len()) {
            for r in scenes[s]["nodes"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
                if let Some(r) = idx_of(r).filter(|r| *r < nodes.len()) {
                    roots.push(r);
                }
            }
        } else {
            let mut child = vec![false; nodes.len()];
            for n in &nodes {
                for c in n["children"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
                    if let Some(c) = idx_of(c).filter(|c| *c < nodes.len()) {
                        child[c] = true;
                    }
                }
            }
            roots = (0..nodes.len()).filter(|i| !child[*i]).collect();
        }
        let mut top = Mat4::default();
        if self.vrm0 {
            // half a turn about y
            top.0[0] = -1.0;
            top.0[10] = -1.0;
        }
        let mut todo: Vec<(usize, Mat4)> = roots.into_iter().map(|r| (r, top)).collect();
        while let Some((i, m)) = todo.pop() {
            if seen[i] {
                continue; // a cycle or a second scene root: the first place wins
            }
            seen[i] = true;
            self.world[i] = m.mul(&Self::local(&nodes[i]));
            for c in nodes[i]["children"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
                if let Some(ci) = idx_of(c).filter(|c| *c < nodes.len() && !seen[*c]) {
                    self.parent[ci] = Some(i);
                    todo.push((ci, self.world[i]));
                }
            }
        }
        self.placed = seen;
        Ok(())
    }

    fn load_bones(&mut self) -> Res<()> {
        let nodes = self.arr("nodes").to_vec();
        let mut bone_of_node: Vec<Option<usize>> = vec![None; nodes.len()];
        let mut bones: Vec<Bone> = vec![];
        for skin in self.arr("skins") {
            for j in skin["joints"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
                let Some(n) = idx_of(j).filter(|n| *n < nodes.len()) else { continue };
                if bone_of_node[n].is_some() {
                    continue;
                }
                bone_of_node[n] = Some(bones.len());
                bones.push(Bone { name: nodes[n]["name"].as_str().unwrap_or("").to_string(), parent: None, at: self.world[n].point([0.0; 3]) });
                if bones.len() > 4096 {
                    return fail("the model has too many bones");
                }
            }
        }
        for n in 0..nodes.len() {
            let Some(b) = bone_of_node[n] else { continue };
            let mut up = self.parent[n];
            let mut guard = 0;
            while let Some(u) = up {
                if guard > 100_000 {
                    break;
                }
                if let Some(ub) = bone_of_node[u] {
                    bones[b].parent = Some(ub);
                    break;
                }
                up = self.parent[u];
                guard += 1;
            }
        }
        self.bone_of_node = bone_of_node;
        self.out.bones = bones;
        Ok(())
    }

    fn load_meshes(&mut self) -> Res<()> {
        let nodes = self.arr("nodes").to_vec();
        let meshes = self.arr("meshes").to_vec();
        let (mut verts, mut tris) = (0usize, 0usize);
        for (ni, node) in nodes.iter().enumerate() {
            let Some(mi) = idx_of(&node["mesh"]).filter(|m| *m < meshes.len()) else { continue };
            if !self.placed[ni] {
                continue;
            }
            self.job.check()?;
            let mesh = &meshes[mi];
            let m = self.world[ni];
            // joints of this node's skin: (bone, joint world * inverse bind)
            let mut joints: Vec<(Option<usize>, Mat4)> = vec![];
            if let Some(si) = idx_of(&node["skin"]).filter(|s| *s < self.arr("skins").len()) {
                let skin = self.arr("skins")[si].clone();
                let mut inverse: Vec<Mat4> = vec![];
                if let Some(ib) = idx_of(&skin["inverseBindMatrices"]) {
                    let a = self.accessor(ib, "bind matrices")?;
                    if a.n != 16 || a.comp != 5126 {
                        return fail("the model's bind matrices are damaged");
                    }
                    for i in 0..a.count {
                        let mut mm = [0.0f32; 16];
                        for (k, v) in mm.iter_mut().enumerate() {
                            *v = a.f(i, k);
                        }
                        inverse.push(Mat4(mm));
                    }
                }
                for (j, jn) in skin["joints"].as_array().map(Vec::as_slice).unwrap_or(&[]).iter().enumerate() {
                    let n = idx_of(jn).filter(|n| *n < nodes.len());
                    let w = n.map(|n| self.world[n]).unwrap_or_default();
                    joints.push((n.and_then(|n| self.bone_of_node[n]), if j < inverse.len() { w.mul(&inverse[j]) } else { w }));
                }
            }
            let prims = mesh["primitives"].as_array().cloned().unwrap_or_default();
            for (pi, p) in prims.iter().enumerate() {
                let mode = idx_of(&p["mode"]).unwrap_or(4);
                if !matches!(mode, 4..=6) {
                    continue; // points and lines
                }
                if p["extensions"].get("KHR_draco_mesh_compression").is_some() {
                    return fail("the model is compressed (Draco): export it again without compression");
                }
                let at = &p["attributes"];
                let Some(pos_i) = idx_of(&at["POSITION"]) else { continue };
                let (pos, count) = {
                    let pa = self.accessor(pos_i, "positions")?;
                    if pa.n != 3 || pa.comp != 5126 || pa.count == 0 {
                        continue;
                    }
                    ((0..pa.count).map(|i| [pa.f(i, 0), pa.f(i, 1), pa.f(i, 2)]).collect::<Vec<V3>>(), pa.count)
                };
                let mut part = Part::default();
                let nm = node["name"].as_str().filter(|s| !s.is_empty()).or(mesh["name"].as_str()).unwrap_or("").to_string();
                part.name = nm;
                if prims.len() > 1 {
                    part.name += &if part.name.is_empty() { format!("part {pi}") } else { format!(" {pi}") };
                }
                if part.name.is_empty() {
                    part.name = format!("mesh {}", self.out.parts.len());
                }
                let mat = idx_of(&p["material"]).and_then(|m| self.mats.get(m));
                let mut set = 0;
                if let Some(mt) = mat {
                    part.material = mt.name.clone();
                    part.colour = [to_srgb(mt.base[0]), to_srgb(mt.base[1]), to_srgb(mt.base[2])];
                    if let Some(t) = mt.texture {
                        part.picture = self.texture_picture.get(t).copied().flatten();
                    }
                    set = mt.set;
                }
                // indices (strips and fans as triangles)
                let raw: Vec<u32> = if let Some(ii) = idx_of(&p["indices"]) {
                    let ia = self.accessor(ii, "indices")?;
                    if ia.n != 1 {
                        return fail("the model's indices are damaged");
                    }
                    (0..ia.count).map(|i| ia.u(i, 0)).collect()
                } else {
                    (0..count as u32).collect()
                };
                if mode == 4 {
                    part.idx = raw[..raw.len() / 3 * 3].to_vec();
                } else {
                    for i in 2..raw.len() {
                        let (mut a, mut b, c) = (if mode == 6 { raw[0] } else { raw[i - 2] }, raw[i - 1], raw[i]);
                        if mode == 5 && i & 1 == 1 {
                            std::mem::swap(&mut a, &mut b);
                        }
                        part.idx.extend_from_slice(&[a, b, c]);
                    }
                }
                if part.idx.iter().any(|v| *v as usize >= count) {
                    return fail("a triangle of the model points past its vertices");
                }
                let nrm: Vec<V3> = match idx_of(&at["NORMAL"]) {
                    Some(ni2) => {
                        let na = self.accessor(ni2, "normals")?;
                        if na.n == 3 && na.count == count { (0..count).map(|i| [na.f(i, 0), na.f(i, 1), na.f(i, 2)]).collect() } else { vec![] }
                    }
                    None => vec![],
                };
                let uvname = format!("TEXCOORD_{set}");
                let uvkey = if at.get(&uvname).is_some() { Some(uvname) } else if at.get("TEXCOORD_0").is_some() { Some("TEXCOORD_0".to_string()) } else { None };
                if let Some(k) = uvkey {
                    let ua = self.accessor(idx_of(&at[k.as_str()]).unwrap_or(usize::MAX), "texture coordinates")?;
                    if ua.n == 2 && ua.count == count {
                        part.uv = (0..count).map(|i| [ua.f(i, 0), ua.f(i, 1)]).collect();
                    }
                }
                if part.uv.is_empty() {
                    part.picture = None;
                }
                // skin
                let mut jw: Vec<[u16; 8]> = vec![];
                let mut ww: Vec<[f32; 8]> = vec![];
                if !joints.is_empty() && at.get("JOINTS_0").is_some() && at.get("WEIGHTS_0").is_some() {
                    jw = vec![[0; 8]; count];
                    ww = vec![[0.0; 8]; count];
                    for set in 0..2 {
                        let (jn, wn) = (format!("JOINTS_{set}"), format!("WEIGHTS_{set}"));
                        let (Some(ji), Some(wi)) = (idx_of(&at[jn.as_str()]), idx_of(&at[wn.as_str()])) else { continue };
                        let (ja, wa) = (self.accessor(ji, "joints")?, self.accessor(wi, "weights")?);
                        if ja.n != 4 || wa.n != 4 || ja.count != count || wa.count != count {
                            return fail("the model's skin data are damaged");
                        }
                        for i in 0..count {
                            for k in 0..4 {
                                let j = ja.u(i, k);
                                let w = wa.f(i, k);
                                jw[i][set * 4 + k] = j.min(65535) as u16;
                                ww[i][set * 4 + k] = if (j as usize) < joints.len() && w.is_finite() && w > 0.0 { w } else { 0.0 };
                            }
                        }
                    }
                }
                // where it is: by its bones, else by its node
                part.pos = vec![[0.0; 3]; count];
                if !nrm.is_empty() {
                    part.nrm = vec![[0.0; 3]; count];
                }
                let mut any_skin = false;
                for i in 0..count {
                    let sum: f32 = if ww.is_empty() { 0.0 } else { ww[i].iter().sum() };
                    if sum > 1e-6 {
                        any_skin = true;
                        let (mut q, mut d) = ([0.0f32; 3], [0.0f32; 3]);
                        for k in 0..8 {
                            let w = ww[i][k];
                            if w <= 0.0 {
                                continue;
                            }
                            let jm = &joints[jw[i][k] as usize].1;
                            q = add(q, mul(jm.point(pos[i]), w / sum));
                            if !nrm.is_empty() {
                                d = add(d, mul(jm.normal(nrm[i]), w / sum));
                            }
                        }
                        part.pos[i] = q;
                        if !nrm.is_empty() {
                            part.nrm[i] = unit(d);
                        }
                    } else {
                        part.pos[i] = m.point(pos[i]);
                        if !nrm.is_empty() {
                            part.nrm[i] = m.normal(nrm[i]);
                        }
                    }
                    let p = part.pos[i];
                    if !finite(p) || p.iter().any(|x| x.abs() > 1e5) {
                        return fail("the model has a vertex that is not a number or lies too far out");
                    }
                }
                if any_skin {
                    part.joints = vec![[0; 8]; count];
                    part.weights = vec![[0.0; 8]; count];
                    for i in 0..count {
                        for k in 0..8 {
                            let w = ww[i][k];
                            let b = if w > 0.0 { joints[jw[i][k] as usize].0 } else { None };
                            part.joints[i][k] = b.unwrap_or(0) as u16;
                            part.weights[i][k] = if b.is_some() { w } else { 0.0 };
                        }
                    }
                }
                if part.idx.is_empty() {
                    continue;
                }
                verts += part.pos.len();
                tris += part.triangles();
                if verts > MAX_VERTICES || tris > MAX_TRIANGLES || self.out.parts.len() >= MAX_PARTS {
                    return fail("the model is too large (at most 2 million vertices and triangles, 1024 meshes)");
                }
                self.out.parts.push(part);
            }
        }
        Ok(())
    }
}

// ------------------------------------------------------------------------------------------ OBJ

fn split_words(l: &str) -> Vec<&str> {
    l.split_whitespace().collect()
}

fn parse_f(s: &str) -> Option<f32> {
    s.parse::<f32>().ok().filter(|f| f.is_finite())
}

/// OBJ text with its material library text (when there is one) and a picture loader for map_Kd names.
pub fn read_obj_text(text: &str, side_text: &mut dyn FnMut(&str) -> Option<String>, picture: &mut dyn FnMut(&str) -> Option<Picture>) -> Res<Source> {
    #[derive(Clone)]
    struct Mtl {
        kd: [f32; 3],
        map: String,
    }
    struct Building {
        part: Part,
        at: HashMap<(i64, i64, i64), u32>,
        any_uv: bool,
        any_n: bool,
    }
    let mut out = Source { format: "obj".into(), ..Source::default() };
    let mut mtls: HashMap<String, Mtl> = HashMap::new();
    let (mut v, mut vn): (Vec<V3>, Vec<V3>) = (vec![], vec![]);
    let mut vt: Vec<V2> = vec![];
    let mut parts: Vec<Building> = vec![];
    let mut which: HashMap<(String, String), usize> = HashMap::new();
    let (mut object, mut group, mut material) = ("mesh".to_string(), String::new(), String::new());
    let mut current: Option<usize> = None;
    let (mut verts, mut tris) = (0usize, 0usize);
    for (ln, line) in text.lines().enumerate() {
        let line_no = ln + 1;
        let w = split_words(line);
        if w.is_empty() || w[0].starts_with('#') {
            continue;
        }
        let rest_after = |k: &str| line.trim_start()[k.len()..].trim().to_string();
        match w[0] {
            "v" if w.len() >= 4 => {
                let mut a = [0.0f32; 3];
                for i in 0..3 {
                    a[i] = parse_f(w[i + 1]).filter(|f| f.abs() <= 1e5).ok_or_else(|| Error(format!("the OBJ has a bad vertex on line {line_no}")))?;
                }
                v.push(a);
                if v.len() > MAX_VERTICES {
                    return fail("the model is too large");
                }
            }
            "vt" if w.len() >= 3 => {
                let (Some(a), Some(b)) = (parse_f(w[1]), parse_f(w[2])) else {
                    return fail(format!("the OBJ has a bad texture coordinate on line {line_no}"));
                };
                vt.push([a, 1.0 - b]); // OBJ's v goes up, glTF's down
            }
            "vn" if w.len() >= 4 => {
                let mut a = [0.0f32; 3];
                for i in 0..3 {
                    a[i] = parse_f(w[i + 1]).ok_or_else(|| Error(format!("the OBJ has a bad normal on line {line_no}")))?;
                }
                vn.push(unit(a));
            }
            "o" | "g" => {
                let n = rest_after(w[0]);
                if w[0] == "o" {
                    object = if n.is_empty() { "mesh".into() } else { n };
                    group.clear();
                } else {
                    group = n;
                }
                current = None;
            }
            "usemtl" => {
                material = w.get(1).map(|s| s.to_string()).unwrap_or_default();
                current = None;
            }
            "mtllib" => {
                let name = rest_after("mtllib");
                if let Some(text) = side_text(&name) {
                    let mut cur = String::new();
                    for ml in text.lines() {
                        let mw = split_words(ml);
                        if mw.is_empty() {
                            continue;
                        }
                        if mw[0] == "newmtl" && mw.len() > 1 {
                            cur = mw[1].to_string();
                            mtls.insert(cur.clone(), Mtl { kd: [0.63; 3], map: String::new() });
                        } else if mw[0] == "Kd" && mw.len() >= 4 && mtls.contains_key(&cur) {
                            for i in 0..3 {
                                if let Some(f) = parse_f(mw[i + 1]) {
                                    mtls.get_mut(&cur).unwrap().kd[i] = f.clamp(0.0, 1.0);
                                }
                            }
                        } else if mw[0] == "map_Kd" && mw.len() >= 2 && mtls.contains_key(&cur) {
                            mtls.get_mut(&cur).unwrap().map = mw[mw.len() - 1].to_string(); // options come before the file name
                        }
                    }
                }
            }
            "f" if w.len() >= 4 => {
                if current.is_none() {
                    let name = if group.is_empty() { object.clone() } else { group.clone() };
                    let k = (name.clone(), material.clone());
                    let i = match which.get(&k) {
                        Some(i) => *i,
                        None => {
                            if parts.len() >= MAX_PARTS {
                                return fail("the model has too many meshes");
                            }
                            let part = Part { name, material: material.clone(), ..Part::default() };
                            parts.push(Building { part, at: HashMap::new(), any_uv: false, any_n: false });
                            which.insert(k, parts.len() - 1);
                            parts.len() - 1
                        }
                    };
                    current = Some(i);
                }
                let b = &mut parts[current.unwrap()];
                let mut poly: Vec<u32> = vec![];
                for tok in &w[1..] {
                    let f: Vec<&str> = tok.split('/').collect();
                    let ix = |j: usize, n: usize| -> Res<i64> {
                        if j >= f.len() || f[j].is_empty() {
                            return Ok(-1);
                        }
                        let x: i64 = f[j].parse().map_err(|_| Error(format!("the OBJ has a bad face on line {line_no}")))?;
                        let r = if x < 0 { n as i64 + x } else { x - 1 };
                        if r < 0 || r >= n as i64 {
                            return fail(format!("a face of the OBJ points past its vertices (line {line_no})"));
                        }
                        Ok(r)
                    };
                    let key = (ix(0, v.len())?, ix(1, vt.len())?, ix(2, vn.len())?);
                    if key.0 < 0 {
                        return fail(format!("the OBJ has a face without a vertex (line {line_no})"));
                    }
                    let id = match b.at.get(&key) {
                        Some(i) => *i,
                        None => {
                            let i = b.part.pos.len() as u32;
                            b.at.insert(key, i);
                            b.part.pos.push(v[key.0 as usize]);
                            b.part.uv.push(if key.1 >= 0 { vt[key.1 as usize] } else { [0.0; 2] });
                            b.part.nrm.push(if key.2 >= 0 { vn[key.2 as usize] } else { [0.0; 3] });
                            b.any_uv |= key.1 >= 0;
                            b.any_n |= key.2 >= 0;
                            verts += 1;
                            if verts > MAX_VERTICES {
                                return fail("the model is too large");
                            }
                            i
                        }
                    };
                    poly.push(id);
                }
                for i in 2..poly.len() {
                    b.part.idx.extend_from_slice(&[poly[0], poly[i - 1], poly[i]]);
                }
                tris += poly.len() - 2;
                if tris > MAX_TRIANGLES {
                    return fail("the model is too large");
                }
            }
            _ => {}
        }
    }
    let mut pics: HashMap<String, Option<usize>> = HashMap::new();
    for mut b in parts {
        if b.part.idx.is_empty() {
            continue;
        }
        if !b.any_uv {
            b.part.uv.clear();
        }
        if !b.any_n {
            b.part.nrm.clear();
        }
        if let Some(m) = mtls.get(&b.part.material) {
            b.part.colour = [to_srgb(m.kd[0]), to_srgb(m.kd[1]), to_srgb(m.kd[2])];
            if !b.part.uv.is_empty() && !m.map.is_empty() {
                let id = match pics.get(&m.map) {
                    Some(i) => *i,
                    None => {
                        let r = match picture(&m.map) {
                            Some(p) => {
                                out.pictures.push(p);
                                Some(out.pictures.len() - 1)
                            }
                            None => {
                                out.notes.push(format!("texture '{}' not used; its material colour is used instead", label_text(&m.map, 30)));
                                None
                            }
                        };
                        pics.insert(m.map.clone(), r);
                        r
                    }
                };
                b.part.picture = id;
            }
            if b.part.picture.is_some() {
                b.part.colour = [255, 255, 255];
            }
        }
        out.parts.push(b.part);
    }
    if out.parts.is_empty() {
        return fail("there is no mesh in the OBJ");
    }
    Ok(out)
}

pub fn read_obj(path: &Path, job: &Job) -> Res<Source> {
    let data = read_limited(path, MODEL_LIMIT, "model file")?;
    job.check()?;
    let text = String::from_utf8_lossy(&data).into_owned();
    let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
    let side = std::cell::Cell::new(0u64);
    let basename = |n: &str| n.rsplit(['/', '\\']).next().unwrap_or("").to_string();
    let find = |n: &str| -> Option<PathBuf> {
        let p = beside(&dir, n).filter(|p| p.is_file());
        p.or_else(|| beside(&dir, &basename(n)).filter(|p| p.is_file()))
    };
    let mut side_text = |n: &str| -> Option<String> {
        let d = read_limited(&find(n)?, SIDE_LIMIT, "material file").ok()?;
        side.set(side.get() + d.len() as u64);
        Some(String::from_utf8_lossy(&d).into_owned())
    };
    let mut picture = |n: &str| -> Option<Picture> {
        let d = read_limited(&find(n)?, SIDE_LIMIT, "texture file").ok()?;
        side.set(side.get() + d.len() as u64);
        if side.get() > SIDE_LIMIT {
            return None;
        }
        decode_picture(&d).ok()
    };
    read_obj_text(&text, &mut side_text, &mut picture)
}

// ------------------------------------------------------------------------------------------ any

/// Drop empty parts, make normals where there are none, turn round triangles facing against their normals.
pub fn finish(s: &mut Source) {
    s.parts.retain(|p| !p.idx.is_empty());
    for p in &mut s.parts {
        let none = p.nrm.len() != p.pos.len() || p.nrm.iter().all(|n| *n == [0.0; 3]);
        if none {
            p.nrm = vec![[0.0; 3]; p.pos.len()];
            for t in p.idx.chunks_exact(3) {
                let f = cross(sub(p.pos[t[1] as usize], p.pos[t[0] as usize]), sub(p.pos[t[2] as usize], p.pos[t[0] as usize]));
                for &i in t {
                    p.nrm[i as usize] = add(p.nrm[i as usize], f);
                }
            }
            p.nrm.iter_mut().for_each(|n| *n = unit(*n));
        } else {
            for t in p.idx.chunks_exact_mut(3) {
                let (a, b, c) = (t[0] as usize, t[1] as usize, t[2] as usize);
                let f = cross(sub(p.pos[b], p.pos[a]), sub(p.pos[c], p.pos[a]));
                let n = add(add(p.nrm[a], p.nrm[b]), p.nrm[c]);
                if dot(f, n) < 0.0 {
                    t.swap(1, 2);
                }
            }
        }
    }
}

pub fn read(path: &Path, job: &Job) -> Res<Source> {
    let ext = lower(path.extension().and_then(|e| e.to_str()).unwrap_or(""));
    let mut s = match ext.as_str() {
        "glb" | "gltf" | "vrm" => {
            let d = read_limited(path, MODEL_LIMIT, "model file")?;
            read_gltf_bytes(&d, path.parent().unwrap_or(Path::new(".")), job)?
        }
        "obj" => read_obj(path, job)?,
        "fbx" => return fail("an .fbx is not read: export it as .glb or .obj"),
        _ => return fail("the file is not a model that is read (.glb, .gltf, .vrm or .obj)"),
    };
    finish(&mut s);
    if s.parts.is_empty() {
        return fail("there is no mesh in the file");
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUAD: &str = "mtllib m.mtl\no sheet\nusemtl red\nv 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\nf 1/1 2/2 3/3 4/4\n";

    #[test]
    fn obj_quad_is_two_triangles_with_material_colour() {
        let mut st = |_: &str| Some("newmtl red\nKd 1 0 0\n".to_string());
        let mut pic = |_: &str| None;
        let mut s = read_obj_text(QUAD, &mut st, &mut pic).unwrap();
        finish(&mut s);
        assert_eq!(s.parts.len(), 1);
        let p = &s.parts[0];
        assert_eq!((p.pos.len(), p.triangles()), (4, 2));
        assert_eq!(p.colour, [255, 0, 0]);
        assert_eq!(p.nrm[0], [0.0, 0.0, 1.0]);
        assert_eq!(p.uv[2], [1.0, 0.0]); // v flipped
    }

    #[test]
    fn obj_negative_and_bad_indices() {
        let mut st = |_: &str| None;
        let mut pic = |_: &str| None;
        let ok = "v 0 0 0\nv 1 0 0\nv 0 1 0\nf -3 -2 -1\n";
        assert_eq!(read_obj_text(ok, &mut st, &mut pic).unwrap().parts[0].idx, vec![0, 1, 2]);
        assert!(read_obj_text("v 0 0 0\nf 1 2 3\n", &mut st, &mut pic).is_err());
        assert!(read_obj_text("v 0 0 nan\n", &mut st, &mut pic).is_err());
        assert!(read_obj_text("v 0 0 0\n", &mut st, &mut pic).is_err());
    }

    fn tri_gltf() -> (String, Vec<u8>) {
        let mut bin = vec![];
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for c in p {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        for i in [0u16, 1, 2] {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        bin.extend_from_slice(&[0, 0]);
        let j = format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],
"nodes":[{{"name":"tri","mesh":0,"translation":[0,2,0],"scale":[2,2,2]}}],
"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1,"material":0}}]}}],
"materials":[{{"name":"blue","pbrMetallicRoughness":{{"baseColorFactor":[0,0,1,1]}}}}],
"buffers":[{{"byteLength":{}}}],
"bufferViews":[{{"buffer":0,"byteLength":36}},{{"buffer":0,"byteOffset":36,"byteLength":6}}],
"accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}},{{"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}}]}}"#,
            bin.len()
        );
        (j, bin)
    }

    fn glb(j: &str, bin: &[u8]) -> Vec<u8> {
        let mut jb = j.as_bytes().to_vec();
        while jb.len() % 4 != 0 {
            jb.push(b' ');
        }
        let mut b = bin.to_vec();
        while b.len() % 4 != 0 {
            b.push(0);
        }
        let total = 12 + 8 + jb.len() + 8 + b.len();
        let mut f = b"glTF".to_vec();
        f.extend_from_slice(&2u32.to_le_bytes());
        f.extend_from_slice(&(total as u32).to_le_bytes());
        f.extend_from_slice(&(jb.len() as u32).to_le_bytes());
        f.extend_from_slice(b"JSON");
        f.extend_from_slice(&jb);
        f.extend_from_slice(&(b.len() as u32).to_le_bytes());
        f.extend_from_slice(b"BIN\0");
        f.extend_from_slice(&b);
        f
    }

    #[test]
    fn glb_triangle_node_transform_and_colour() {
        let (j, bin) = tri_gltf();
        let s = read_gltf_bytes(&glb(&j, &bin), Path::new("."), &Job::default()).unwrap();
        assert_eq!(s.parts.len(), 1);
        let p = &s.parts[0];
        assert_eq!(p.name, "tri");
        assert_eq!(p.pos[1], [2.0, 2.0, 0.0]);
        assert_eq!(p.pos[2], [0.0, 4.0, 0.0]);
        assert_eq!(p.colour, [0, 0, 255]);
        assert_eq!(p.idx, vec![0, 1, 2]);
    }

    #[test]
    fn gltf_embedded_base64_and_damage() {
        let (j, bin) = tri_gltf();
        let b64: String = {
            const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut s = String::new();
            for c in bin.chunks(3) {
                let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
                for k in 0..4 {
                    if k <= c.len() {
                        s.push(T[((n >> (18 - 6 * k)) & 63) as usize] as char);
                    } else {
                        s.push('=');
                    }
                }
            }
            s
        };
        let j2 = j.replace(r#""buffers":[{"byteLength""#, &format!(r#""buffers":[{{"uri":"data:application/octet-stream;base64,{b64}","byteLength""#));
        let s = read_gltf_bytes(j2.as_bytes(), Path::new("."), &Job::default()).unwrap();
        assert_eq!(s.parts[0].pos[2], [0.0, 4.0, 0.0]);
        // an index past the vertices is refused
        let mut bad = bin.clone();
        bad[36] = 9;
        assert!(read_gltf_bytes(&glb(&j, &bad), Path::new("."), &Job::default()).is_err());
        assert!(read_gltf_bytes(b"{nope", Path::new("."), &Job::default()).is_err());
    }

    #[test]
    fn beside_refuses_folders() {
        let d = Path::new("/x");
        assert!(beside(d, "../a.png").is_none());
        assert!(beside(d, "a/b.png").is_none());
        assert!(beside(d, "C:a.png").is_none());
        assert_eq!(beside(d, "my%20tex.png").unwrap(), Path::new("/x/my tex.png"));
    }

    #[test]
    fn finish_turns_triangles_against_normals() {
        let mut s = Source::default();
        s.parts.push(Part {
            pos: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            nrm: vec![[0.0, 0.0, -1.0]; 3],
            idx: vec![0, 1, 2],
            ..Part::default()
        });
        finish(&mut s);
        assert_eq!(s.parts[0].idx, vec![0, 2, 1]);
    }
}
