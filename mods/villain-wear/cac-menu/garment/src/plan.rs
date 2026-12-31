//! What the player chose, as a small text file the background fitter reads. Every field is checked; anything unknown
//! or out of range refuses the whole plan. Port of Modmee 0.41.1 garment_studio/gs_plan.hpp (GPL-3.0-or-later).

use crate::fit::Adjust;
use crate::garment::Kind;
use crate::sha256::{sha256, to_hex};
use crate::source::MAX_PARTS;
use crate::util::*;

pub const PLAN_TITLE: &str = "Villain Wear garment plan 1";

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    /// The picked file (read in place, never copied).
    pub source: String,
    /// Retained on edit and refit.
    pub credit: String,
    /// As inspected: a changed file is refused.
    pub source_sha256: String,
    pub source_size: u64,
    /// 1 Jason's body (mr1), 2 Lucia's (fr1).
    pub sex: i32,
    pub kind: Kind,
    /// Chosen meshes (indices of the inspected list); empty: refused.
    pub parts: Vec<usize>,
    /// At most this many fabric regions (1..8).
    pub colours: usize,
    pub adjust: Adjust,
    /// The player's colour per region, -1: as read from the file.
    pub region_rgb: [i32; 8],
    pub label: String,
    /// An extra folder of decoded reference files (optional).
    pub reference: String,
}

impl Default for Plan {
    fn default() -> Self {
        Plan {
            source: String::new(),
            credit: String::new(),
            source_sha256: String::new(),
            source_size: 0,
            sex: 2,
            kind: Kind::Top,
            parts: vec![],
            colours: 8,
            adjust: Adjust::default(),
            region_rgb: [-1; 8],
            label: String::new(),
            reference: String::new(),
        }
    }
}

impl Plan {
    pub fn text(&self) -> String {
        let mut s = format!("{PLAN_TITLE}\n");
        s += &format!("source {}\n", self.source);
        s += &format!("source_sha256 {}\n", self.source_sha256);
        s += &format!("source_size {}\n", self.source_size);
        s += &format!("sex {}\n", self.sex);
        s += &format!("kind {}\n", self.kind.key());
        // canonical: sorted, each once (as parse_plan keeps them), so a plan and its read-back share one shape key
        let mut ps = self.parts.clone();
        ps.sort_unstable();
        ps.dedup();
        s += "parts ";
        s += &ps.iter().map(usize::to_string).collect::<Vec<_>>().join(",");
        s += "\n";
        s += &format!("colours {}\n", self.colours);
        let a = &self.adjust;
        s += &format!(
            "size {:.4}\nwidth {:.4}\ndepth {:.4}\nlength {:.4}\noffset {:.4} {:.4} {:.4}\nturn {:.2} {:.2} {:.2}\n",
            a.size, a.width, a.depth, a.length, a.offset[0], a.offset[1], a.offset[2], a.yaw, a.pitch, a.roll
        );
        for (i, c) in self.region_rgb.iter().enumerate() {
            if *c >= 0 {
                s += &format!("region {i} {}\n", rgb_hex(*c as u32));
            }
        }
        s += &format!("label {}\n", label_text(&self.label, 60));
        if !self.credit.is_empty() {
            s += &format!("credit {}\n", self.credit);
        }
        if !self.reference.is_empty() {
            s += &format!("reference {}\n", self.reference);
        }
        s += "end\n";
        s
    }

    /// The fields that decide the fitted geometry (colour overrides and the label do not).
    pub fn shape_key(&self) -> String {
        let mut p = self.clone();
        p.region_rgb = [-1; 8];
        p.label.clear();
        to_hex(&sha256(p.text().as_bytes()))
    }
}

fn parse_float(s: &str, lo: f32, hi: f32) -> Option<f32> {
    s.parse::<f32>().ok().filter(|v| v.is_finite() && *v >= lo && *v <= hi)
}

pub fn parse_plan(text: &str) -> Res<Plan> {
    let mut lines = text.split('\n');
    if lines.next().map(str::trim) != Some(PLAN_TITLE) {
        return fail("the plan is not a garment plan");
    }
    let mut p = Plan { credit: String::new(), ..Plan::default() };
    let (mut end, mut have_source, mut have_parts) = (false, false, false);
    for raw in lines {
        let l = raw.strip_suffix('\r').unwrap_or(raw);
        if l.is_empty() {
            continue;
        }
        if end {
            return fail("the plan has text after its end");
        }
        let (key, rest) = l.split_once(' ').unwrap_or((l, ""));
        let w: Vec<&str> = rest.split_whitespace().collect();
        let bad = || -> Res<Plan> { fail(format!("the plan has a bad line: {key}")) };
        match key {
            "end" => end = true,
            "source" => {
                if rest.is_empty() || rest.len() > 1024 {
                    return bad();
                }
                p.source = rest.to_string();
                have_source = true;
            }
            "source_sha256" => {
                if rest.len() != 64 || !rest.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) {
                    return bad();
                }
                p.source_sha256 = rest.to_string();
            }
            "source_size" => match rest.parse() {
                Ok(v) => p.source_size = v,
                Err(_) => return bad(),
            },
            "sex" => match rest {
                "1" => p.sex = 1,
                "2" => p.sex = 2,
                _ => return bad(),
            },
            "kind" => match Kind::from_key(rest) {
                Some(k) => p.kind = k,
                None => return bad(),
            },
            "parts" => {
                p.parts.clear();
                for x in rest.split(',') {
                    match x.parse::<usize>() {
                        Ok(v) if v < MAX_PARTS => p.parts.push(v),
                        _ => return bad(),
                    }
                }
                p.parts.sort_unstable();
                p.parts.dedup();
                have_parts = !p.parts.is_empty();
            }
            "colours" => match rest.parse::<usize>() {
                Ok(v) if rest.len() == 1 && (1..=8).contains(&v) => p.colours = v,
                _ => return bad(),
            },
            "size" | "width" | "depth" | "length" => {
                let Some(v) = parse_float(rest, 0.5, 2.0) else { return bad() };
                match key {
                    "size" => p.adjust.size = v,
                    "width" => p.adjust.width = v,
                    "depth" => p.adjust.depth = v,
                    _ => p.adjust.length = v,
                }
            }
            "offset" => {
                if w.len() != 3 {
                    return bad();
                }
                for k in 0..3 {
                    match parse_float(w[k], -0.5, 0.5) {
                        Some(v) => p.adjust.offset[k] = v,
                        None => return bad(),
                    }
                }
            }
            "turn" => {
                if w.len() != 3 {
                    return bad();
                }
                match (parse_float(w[0], -180.0, 180.0), parse_float(w[1], -90.0, 90.0), parse_float(w[2], -90.0, 90.0)) {
                    (Some(a), Some(b), Some(c)) => (p.adjust.yaw, p.adjust.pitch, p.adjust.roll) = (a, b, c),
                    _ => return bad(),
                }
            }
            "region" => {
                if w.len() != 2 || w[0].len() != 1 || w[1].len() != 6 {
                    return bad();
                }
                match (w[0].parse::<usize>(), u32::from_str_radix(w[1], 16)) {
                    (Ok(i), Ok(rgb)) if i < 8 => p.region_rgb[i] = rgb as i32,
                    _ => return bad(),
                }
            }
            "label" => p.label = label_text(rest, 60),
            "credit" => {
                if !p.credit.is_empty() || rest.len() > 2400 || rest.contains(['\r', '\n', '\t', '|']) {
                    return bad();
                }
                p.credit = rest.to_string();
            }
            "reference" => {
                if rest.is_empty() || rest.len() > 1024 {
                    return bad();
                }
                p.reference = rest.to_string();
            }
            _ => return fail(format!("the plan has an unknown line: {}", label_text(key, 20))),
        }
    }
    if !end || !have_source || !have_parts {
        return fail("the plan is incomplete");
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Plan {
        Plan {
            source: "/home/x/shirt.glb".into(),
            source_sha256: "ab".repeat(32),
            source_size: 1234,
            sex: 1,
            kind: Kind::Vest,
            parts: vec![3, 1, 3],
            colours: 5,
            adjust: Adjust { size: 1.1, yaw: 15.0, offset: [0.0, 0.01, -0.02], ..Adjust::default() },
            region_rgb: [-1, 0x112233, -1, -1, -1, -1, -1, 0xffffff],
            label: "My vest".into(),
            credit: "by someone".into(),
            ..Plan::default()
        }
    }

    #[test]
    fn round_trips_and_canonicalises_parts() {
        let p = sample();
        let q = parse_plan(&p.text()).unwrap();
        assert_eq!(q.parts, vec![1, 3]);
        assert_eq!(q.text(), p.text());
        assert_eq!((q.kind, q.sex, q.colours, q.region_rgb[1]), (Kind::Vest, 1, 5, 0x112233));
        assert_eq!(q.credit, "by someone");
    }

    #[test]
    fn shape_key_ignores_colours_and_label_only() {
        let p = sample();
        let mut q = p.clone();
        q.region_rgb = [-1; 8];
        q.label = "other".into();
        assert_eq!(p.shape_key(), q.shape_key());
        q.adjust.size = 1.2;
        assert_ne!(p.shape_key(), q.shape_key());
    }

    #[test]
    fn bad_plans_are_refused() {
        let good = sample().text();
        for (from, to) in [
            ("size 1.1000", "size 9"),
            ("sex 1", "sex 3"),
            ("kind vest", "kind cape"),
            ("parts 1,3", "parts 1,x"),
            ("colours 5", "colours 9"),
            ("turn 15.00", "turn 999"),
            ("end\n", "end\nmore\n"),
        ] {
            assert!(parse_plan(&good.replace(from, to)).is_err(), "{from}");
        }
        assert!(parse_plan(&good.replace("end\n", "")).is_err());
        assert!(parse_plan("nonsense").is_err());
        assert!(parse_plan(&format!("{good}")).is_ok());
        assert!(parse_plan(&good.replace("label My vest", "bogus 1")).is_err());
    }
}
