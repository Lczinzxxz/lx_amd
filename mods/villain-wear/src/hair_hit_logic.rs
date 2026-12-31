//! Hair collision that follows the played character's body size: the pure part (port of Modmee 0.41.1
//! `hairbound.inc`, GPL-3.0-or-later, plus the target publishing of `hairhit.inc`).
//!
//! The game tests every strand against ONE shared body bound per model (capsules and round pieces, the `char_bipedbounds`
//! files), so a body made bigger or smaller by the size slider keeps the stock bound and hair sinks into it or floats off
//! it. The two hooked routines get the bound as `rdx`; for the played character (or the editor's copy) we hand them a
//! private copy scaled by the size instead. Offsets are Modmee's, read from the title's live memory; the routines' own
//! reads (`rdx+0x70/+0x74/+0x78` for capsules, `rcx+0x14/+0x2C` for round pieces) are checked against the title exe in
//! `hair_hit.rs`'s site list.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

/// Size of the private copy of a bound object.
pub const BYTES: usize = 0x90;
/// joaat("hats"), joaat("helmets"): the places whose pieces lengthen the head capsule.
pub const HATS: u32 = 0x9925_c067;
pub const HELMETS: u32 = 0x119f_1244;

/// Capsule test (`rdx` = capsule, called from the hair loop at +0x4EE3A00), first 14 bytes: 4 pushes, `sub rsp,68h`,
/// `vmovaps [rsp+50h],xmm7`.
pub const RVA_CAPSULE: usize = 0x04EE_4640;
pub const PROLOGUE_CAPSULE: [u8; 14] = [0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x68, 0xc5, 0xf8, 0x29, 0x7c, 0x24, 0x50];
/// Round-piece test, first 17 bytes: 4 pushes, `sub rsp,88h`, `vmovaps [rsp+70h],xmm7`.
pub const RVA_SPHERE: usize = 0x04EE_49C0;
pub const PROLOGUE_SPHERE: [u8; 17] = [0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0x88, 0x00, 0x00, 0x00, 0xc5, 0xf8, 0x29, 0x7c, 0x24, 0x70];
/// Return addresses of the two calls in the hair loop; only there is `rbx` the per-person object (person at +0x48).
pub const RET_CAPSULE: usize = 0x04EE_3A05;
pub const RET_SPHERE: usize = 0x04EE_3A96;

/// `hair_hit = on|off` (default on; also 0/no/false). Only acts once the size slider has a non-stock size.
pub fn parse_config(text: &str) -> bool {
    let mut on = true;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("");
        if let Some((k, v)) = line.split_once('=') {
            if k.trim().eq_ignore_ascii_case("hair_hit") {
                on = !matches!(v.trim().to_ascii_lowercase().as_str(), "off" | "0" | "no" | "false");
            }
        }
    }
    on
}

/// Which routine called (the object's kind byte at +0x10 must agree).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Sphere = 1,
    Capsule = 2,
}

/// The kind for a return address of the hair loop, `base` being the title's load address.
pub fn kind_of_return(ret: usize, base: usize) -> Option<Kind> {
    if ret == base.wrapping_add(RET_CAPSULE) {
        Some(Kind::Capsule)
    } else if ret == base.wrapping_add(RET_SPHERE) {
        Some(Kind::Sphere)
    } else {
        None
    }
}

/// A size worth substituting: inside the body-size slider's range (including experimental small/tall) and not stock.
pub fn usable_size(s: f32) -> bool {
    (0.3..=2.0).contains(&s) && s != 1.0
}

fn f32_at(p: &[u8], off: usize) -> f32 {
    f32::from_le_bytes([p[off], p[off + 1], p[off + 2], p[off + 3]])
}

/// SKEL_Head in defaultmale_mr1_000_bounds and defaultfemale_fr1_000_bounds (all three dimensions; the female small
/// radius is 77.5 mm).
pub fn is_head(rp: f32, rn: f32, length: f32) -> bool {
    (rp == 0.100 && rn == 0.080 && length == 0.090) || (rp == 0.095 && rn == 0.0775 && length == 0.080)
}

/// Scales the copy `out` (already a byte copy of the game's object) by `size`. `headwear` is asked only for a head
/// capsule and says which place (`HATS`/`HELMETS`) is worn, 0 for none; a worn hat or helmet also scales the axial
/// length (the routine adds `rp + rn + length` and subtracts the scaled radii, so radii alone leave the ends at stock
/// separation under the hat). Returns the worn place, or `None` when the object is not one we may change.
pub fn make(out: &mut [u8; BYTES], kind: Kind, size: f32, headwear: impl FnOnce() -> u32) -> Option<u32> {
    if !usable_size(size) || out[0x10] != kind as u8 {
        return None;
    }
    let capsule = kind == Kind::Capsule;
    let rp = f32_at(out, if capsule { 0x70 } else { 0x2C });
    let rn = f32_at(out, if capsule { 0x74 } else { 0x2C });
    if !(rp > 0.005 && rp < 0.5 && rn > 0.005 && rn < 0.5) {
        return None;
    }
    fn mul(out: &mut [u8; BYTES], size: f32, off: usize) {
        let v = f32_at(out, off) * size;
        out[off..off + 4].copy_from_slice(&v.to_le_bytes());
    }
    mul(out, size, 0x14);
    for k in 0..3 {
        mul(out, size, 0x20 + 4 * k);
        mul(out, size, 0x30 + 4 * k);
    }
    let mut worn = 0;
    if capsule {
        let length = f32_at(out, 0x78);
        mul(out, size, 0x70);
        mul(out, size, 0x74);
        // `length` and the radii were read before scaling; the head test must use the stock values
        if is_head(rp, rn, length) {
            worn = headwear();
            if worn != 0 {
                mul(out, size, 0x78);
            }
        }
    } else {
        mul(out, size, 0x2C);
    }
    Some(worn)
}

/// The worn hat or helmet place of a person from the draw handler's appearance (`handler+0x150`: count at +0x1C, pieces
/// at +0x20, 0x110 each, item at +0x10, place at +0x1C). `read` reads guest memory, false when unreadable. The slot
/// shared with masks (0xb8f8d0ae) is not looked at: Modmee needs its own list of known hats for it, and we have none, so
/// a hat in that slot keeps the stock length. The array is read twice and must not change in between (the game
/// rewrites it while dressing).
pub fn headwear(read: &impl Fn(usize, &mut [u8]) -> bool, handler: usize) -> u32 {
    let rd32 = |a: usize| {
        let mut b = [0u8; 4];
        read(a, &mut b).then(|| u32::from_le_bytes(b))
    };
    let rd64 = |a: usize| {
        let mut b = [0u8; 8];
        read(a, &mut b).then(|| u64::from_le_bytes(b) as usize)
    };
    if handler < 0x10000 {
        return 0;
    }
    let Some(app) = rd64(handler + 0x150) else { return 0 };
    if app < 0x10000 {
        return 0;
    }
    let (Some(n), Some(pieces)) = (rd32(app + 0x1C), rd64(app + 0x20)) else { return 0 };
    if n == 0 || n > 224 || pieces < 0x10000 {
        return 0;
    }
    for i in 0..n as usize {
        let piece = pieces + i * 0x110;
        let Some(slot) = rd32(piece + 0x1C) else { return 0 };
        if slot != HATS && slot != HELMETS {
            continue;
        }
        let Some(item) = rd32(piece + 0x10) else { return 0 };
        if item == 0 || item == 0xffff_ffff {
            continue;
        }
        let stable = rd64(handler + 0x150) == Some(app)
            && rd64(app + 0x20) == Some(pieces)
            && rd32(app + 0x1C) == Some(n)
            && rd32(piece + 0x1C) == Some(slot)
            && rd32(piece + 0x10) == Some(item);
        return if stable { slot } else { 0 };
    }
    0
}

/// One person's published size: written by the script thread on a change only, read by the game's worker threads. A
/// reader never pairs a previous person's size with a new pointer (sequence number, odd while writing).
pub struct Target {
    seq: AtomicU32,
    ped: AtomicUsize,
    draw: AtomicUsize,
    scale: AtomicU32,
}

impl Target {
    pub const fn new() -> Self {
        Self { seq: AtomicU32::new(0), ped: AtomicUsize::new(0), draw: AtomicUsize::new(0), scale: AtomicU32::new(0) }
    }

    /// `ped` and its draw handler (`ped+0x28`); anything unusable clears the target.
    pub fn set(&self, ped: usize, draw: usize, size: f32) {
        let (p, h, s) = if ped >= 0x10000 && draw >= 0x10000 && usable_size(size) { (ped, draw, size) } else { (0, 0, 0.0) };
        if self.ped.load(Ordering::Acquire) == p && self.draw.load(Ordering::Acquire) == h && self.scale.load(Ordering::Acquire) == s.to_bits() {
            return;
        }
        self.seq.fetch_add(1, Ordering::AcqRel);
        self.ped.store(p, Ordering::Release);
        self.draw.store(h, Ordering::Release);
        self.scale.store(s.to_bits(), Ordering::Release);
        self.seq.fetch_add(1, Ordering::AcqRel);
    }

    pub fn ped(&self) -> usize {
        self.ped.load(Ordering::Acquire)
    }

    /// The size for `ped`/`draw`, 0 when it is not the target or a rebuild is in flight (that call stays stock).
    pub fn get(&self, ped: usize, draw: usize) -> f32 {
        let before = self.seq.load(Ordering::Acquire);
        if before & 1 != 0 {
            return 0.0;
        }
        let ok = ped != 0 && self.ped.load(Ordering::Acquire) == ped && self.draw.load(Ordering::Acquire) == draw;
        let s = f32::from_bits(self.scale.load(Ordering::Acquire));
        if ok && self.seq.load(Ordering::Acquire) == before { s } else { 0.0 }
    }
}

impl Default for Target {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(kind: u8, rp: f32, rn: f32, len: f32) -> [u8; BYTES] {
        let mut o = [0u8; BYTES];
        o[0x10] = kind;
        let put = |o: &mut [u8; BYTES], off: usize, v: f32| o[off..off + 4].copy_from_slice(&v.to_le_bytes());
        put(&mut o, 0x14, 1.0);
        for k in 0..3 {
            put(&mut o, 0x20 + 4 * k, 2.0);
            put(&mut o, 0x30 + 4 * k, 3.0);
        }
        if kind == 2 {
            put(&mut o, 0x70, rp);
            put(&mut o, 0x74, rn);
            put(&mut o, 0x78, len);
        } else {
            put(&mut o, 0x2C, rp);
        }
        o
    }

    #[test]
    fn returns_map_to_kinds() {
        assert_eq!(kind_of_return(0x1000_0000 + RET_CAPSULE, 0x1000_0000), Some(Kind::Capsule));
        assert_eq!(kind_of_return(0x1000_0000 + RET_SPHERE, 0x1000_0000), Some(Kind::Sphere));
        assert_eq!(kind_of_return(0x1000_0000 + RET_SPHERE + 1, 0x1000_0000), None);
    }

    #[test]
    fn config_default_on() {
        assert!(parse_config(""));
        assert!(parse_config("hair_hit = on # x"));
        assert!(!parse_config("hair_hit = off"));
        assert!(!parse_config("a=1\nHAIR_HIT = No\n"));
        assert!(parse_config("hair_hit_x = off"));
    }

    #[test]
    fn sizes() {
        assert!(usable_size(0.3) && usable_size(0.5) && usable_size(0.8) && usable_size(1.25) && usable_size(1.1) && usable_size(2.0));
        assert!(!usable_size(1.0) && !usable_size(0.29) && !usable_size(2.01) && !usable_size(f32::NAN));
    }

    #[test]
    fn capsule_scales_radii_and_vectors_not_length_bare() {
        let mut o = obj(2, 0.1, 0.08, 0.09);
        assert_eq!(make(&mut o, Kind::Capsule, 1.1, || 0), Some(0));
        assert!((f32_at(&o, 0x70) - 0.11).abs() < 1e-6);
        assert!((f32_at(&o, 0x74) - 0.088).abs() < 1e-6);
        assert_eq!(f32_at(&o, 0x78), 0.09);
        assert!((f32_at(&o, 0x14) - 1.1).abs() < 1e-6);
        assert!((f32_at(&o, 0x28 - 8) - 2.2).abs() < 1e-6);
        assert!((f32_at(&o, 0x38) - 3.3).abs() < 1e-5);
    }

    #[test]
    fn worn_hat_scales_length_of_a_head_only() {
        let mut head = obj(2, 0.1, 0.08, 0.09);
        assert_eq!(make(&mut head, Kind::Capsule, 0.9, || HATS), Some(HATS));
        assert!((f32_at(&head, 0x78) - 0.081).abs() < 1e-6);
        let mut other = obj(2, 0.12, 0.08, 0.09);
        assert_eq!(make(&mut other, Kind::Capsule, 0.9, || panic!("not a head")), Some(0));
        assert_eq!(f32_at(&other, 0x78), 0.09);
        let mut female = obj(2, 0.095, 0.0775, 0.08);
        assert_eq!(make(&mut female, Kind::Capsule, 1.2, || HELMETS), Some(HELMETS));
    }

    #[test]
    fn sphere_scales_its_radius() {
        let mut o = obj(1, 0.05, 0.0, 0.0);
        assert_eq!(make(&mut o, Kind::Sphere, 1.2, || panic!("no headwear for spheres")), Some(0));
        assert!((f32_at(&o, 0x2C) - 0.06).abs() < 1e-6);
    }

    #[test]
    fn refuses_what_it_does_not_know() {
        let mut wrong_kind = obj(1, 0.05, 0.0, 0.0);
        assert_eq!(make(&mut wrong_kind, Kind::Capsule, 1.1, || 0), None);
        let mut zero_radius = obj(2, 0.0, 0.08, 0.09);
        assert_eq!(make(&mut zero_radius, Kind::Capsule, 1.1, || 0), None);
        let mut huge = obj(2, 0.7, 0.08, 0.09);
        assert_eq!(make(&mut huge, Kind::Capsule, 1.1, || 0), None);
        let mut stock = obj(2, 0.1, 0.08, 0.09);
        assert_eq!(make(&mut stock, Kind::Capsule, 1.0, || 0), None);
    }

    /// A tiny guest: handler at 0x20000, appearance 0x30000, pieces 0x40000.
    fn guest(places: &[(u32, u32)]) -> impl Fn(usize, &mut [u8]) -> bool {
        let mut mem = std::collections::HashMap::<usize, u8>::new();
        let mut put = |a: usize, b: &[u8]| {
            for (i, v) in b.iter().enumerate() {
                mem.insert(a + i, *v);
            }
        };
        put(0x20000 + 0x150, &0x30000u64.to_le_bytes());
        put(0x30000 + 0x1C, &(places.len() as u32).to_le_bytes());
        put(0x30000 + 0x20, &0x40000u64.to_le_bytes());
        for (i, (slot, item)) in places.iter().enumerate() {
            put(0x40000 + i * 0x110 + 0x1C, &slot.to_le_bytes());
            put(0x40000 + i * 0x110 + 0x10, &item.to_le_bytes());
        }
        move |a, out| {
            for (i, o) in out.iter_mut().enumerate() {
                match mem.get(&(a + i)) {
                    Some(v) => *o = *v,
                    None => return false,
                }
            }
            true
        }
    }

    #[test]
    fn headwear_finds_a_hat_or_helmet() {
        assert_eq!(headwear(&guest(&[(0x1234, 5), (HATS, 7)]), 0x20000), HATS);
        assert_eq!(headwear(&guest(&[(HELMETS, 9)]), 0x20000), HELMETS);
        assert_eq!(headwear(&guest(&[(HATS, 0)]), 0x20000), 0);
        assert_eq!(headwear(&guest(&[(HATS, 0xffff_ffff)]), 0x20000), 0);
        assert_eq!(headwear(&guest(&[(0xb8f8_d0ae, 7)]), 0x20000), 0);
        assert_eq!(headwear(&guest(&[]), 0x20000), 0);
        assert_eq!(headwear(&guest(&[(HATS, 7)]), 0x999), 0);
        assert_eq!(headwear(&|_: usize, _: &mut [u8]| false, 0x20000), 0);
    }

    #[test]
    fn target_pairs_pointer_and_size() {
        let t = Target::new();
        assert_eq!(t.get(0x20000, 0x30000), 0.0);
        t.set(0x20000, 0x30000, 1.1);
        assert_eq!(t.get(0x20000, 0x30000), 1.1);
        assert_eq!(t.get(0x20000, 0x30008), 0.0, "another draw handler: the ped was rebuilt");
        assert_eq!(t.get(0x20008, 0x30000), 0.0);
        assert_eq!(t.get(0, 0), 0.0);
        t.set(0x20000, 0x30000, 1.0);
        assert_eq!(t.ped(), 0, "stock size clears");
        assert_eq!(t.get(0x20000, 0x30000), 0.0);
        t.set(0x20000, 0x30000, 1.1);
        t.set(0, 0, 0.0);
        assert_eq!(t.get(0x20000, 0x30000), 0.0);
    }
}
