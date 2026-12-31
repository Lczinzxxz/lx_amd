//! Model heights, as INFORMATION ONLY (owner 12-11: "I want to be able to modify character height so making 90% of
//! Lucia height the limit doesn't sit right with me"): nothing here gates anything; the adults gate is the known child
//! signifiers (`crate::people::child_signifier`). Kept for display, logs and other agents' tools (the parlour).
//!
//! Source: the model's size factor (model data + 0x1CC, the factor the game multiplies the posed skeleton with; Modmee
//! plugin.cpp `frame_of` / `src_stature`, KLVS and Z-ROX, GPL-3.0-or-later: player_lucia 0.942, cs_mandy 1.000; body
//! length = factor x 1.435 m), read live from the peds in the world (dll preview_copy `pool_frames`), cached per model in
//! `villain-wear-heights.tsv` beside the DLL.

use std::collections::HashMap;


/// Lucia's size factor (measured, Modmee 12-08).
pub const LUCIA_FRAME: f32 = 0.942;
/// Body length per unit of size factor (Modmee `src_stature`).
pub const LENGTH_PER_FRAME: f32 = 1.435;
/// A share of Lucia's height (information: `tall_enough`; NOT a gate).
pub const ADULT_RATIO: f32 = 0.9;
/// The file beside the DLL that keeps measured factors.
pub const FILE: &str = "villain-wear-heights.tsv";
/// Most models the file keeps.
pub const MAX_ROWS: usize = 20_000;

/// A size factor the game can hold (Modmee `frame_of` takes 0.8 .. 1.25; anything else is a bad read).
pub fn valid(frame: f32) -> bool {
    frame.is_finite() && (0.8..=1.25).contains(&frame)
}

/// Standing body length in metres of a size factor (None: not a valid factor).
pub fn stature(frame: f32) -> Option<f32> {
    valid(frame).then(|| frame * LENGTH_PER_FRAME)
}

/// At least 90 percent of Lucia's height (information only). An invalid factor is never tall enough.
pub fn tall_enough(frame: f32) -> bool {
    valid(frame) && frame >= ADULT_RATIO * LUCIA_FRAME
}

/// Measured size factors per model key, as kept in `FILE` (`key_hex factor`, `#` comments). Reading never fails: a
/// bad line or a factor out of range is skipped and counted.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HeightBook {
    frames: HashMap<u64, f32>,
    pub skipped: usize,
}

impl HeightBook {
    pub fn new() -> HeightBook {
        HeightBook::default()
    }

    pub fn parse(text: &str) -> HeightBook {
        let mut b = HeightBook::new();
        for line in text.lines().take(MAX_ROWS * 2) {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let mut w = line.split_whitespace();
            let key = w.next().map(|k| k.trim_start_matches("0x")).and_then(|k| u64::from_str_radix(k, 16).ok());
            let f = w.next().and_then(|f| f.parse::<f32>().ok());
            match (key, f) {
                (Some(k), Some(f)) if k != 0 && valid(f) && b.frames.len() < MAX_ROWS => {
                    b.frames.insert(k, f);
                }
                _ => b.skipped += 1,
            }
        }
        b
    }

    pub fn serialize(&self) -> String {
        let mut rows: Vec<(&u64, &f32)> = self.frames.iter().collect();
        rows.sort_by_key(|r| *r.0);
        let mut t = String::from("# villain-wear heights: model key, size factor (model data +0x1CC; Lucia 0.942). Written by the DLL.\n");
        for (k, f) in rows {
            t.push_str(&format!("{k:016x} {f:.4}\n"));
        }
        t
    }

    /// Keeps a measure; false when it is not valid or nothing changed.
    pub fn set(&mut self, model: u64, frame: f32) -> bool {
        if model == 0 || !valid(frame) || (self.frames.len() >= MAX_ROWS && !self.frames.contains_key(&model)) {
            return false;
        }
        self.frames.insert(model, frame) != Some(frame)
    }

    pub fn get(&self, model: u64) -> Option<f32> {
        self.frames.get(&model).copied()
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ninety_percent_of_lucia() {
        assert!(tall_enough(LUCIA_FRAME) && tall_enough(1.0) && tall_enough(0.848));
        assert!(!tall_enough(0.84) && !tall_enough(0.8));
        assert!(!tall_enough(f32::NAN) && !tall_enough(2.0) && !tall_enough(0.5));
        assert!((stature(LUCIA_FRAME).unwrap() - 1.3518).abs() < 0.001);
        assert_eq!(stature(0.5), None);
    }

    #[test]
    fn heights_are_information_only() {
        // owner 12-11: the adults gate never reads a height; a short body of a person with no child signifier passes
        assert!(!tall_enough(0.81));
        assert_eq!(crate::people::adult_by_look(0x1234, "ie_short_m_00", &[5]), Ok(()));
    }

    #[test]
    fn the_book_round_trips_and_never_trusts_its_file() {
        let mut b = HeightBook::new();
        assert!(b.set(0x1234, 0.95));
        assert!(!b.set(0x1234, 0.95), "no change");
        assert!(!b.set(0x99, 3.0) && !b.set(0, 1.0));
        let t = b.serialize();
        let r = HeightBook::parse(&t);
        assert_eq!(r.get(0x1234), Some(0.95));
        let bad = HeightBook::parse("zz 1.0\n0000000000000005 9.0\n0000000000000006\n0x7 0.9 # ok\n\n# c\n");
        assert_eq!((bad.len(), bad.skipped), (1, 3));
        assert_eq!((bad.get(7), bad.get(5)), (Some(0.9), None));
    }
}
