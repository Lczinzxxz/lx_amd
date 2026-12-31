use super::*;

// ------------------------------------------------------------------------------------------------ scene watcher (BW, BV-E0)

/// The ped pool global (Modmee RVA_PED_POOL, AC2; hundreds of rip-relative reads in .text). The pool header layout is
/// Menyoo's (MIT, `is_entity_live_in_pool`): storage +0x00, element size +0x08, slot count +0x0C, flags array +0x28,
/// valid mask +0x30. UNVERIFIED for this build: the watcher logs the raw header once and refuses implausible values.
pub const PED_POOL_PTR: usize = 0x0abb_6918;
/// The final camera block (Modmee CV_FINAL, AC2). Layout unknown: logged raw.
pub const CAM_FINAL: usize = 0x0a02_cf40;
pub const CAM_BYTES: usize = 0x80;
/// Studio-shot globals (findings/BV s3.2): record count, page pointer, the `StudioShotOutput_%d` counter.
pub const STUDIO_COUNT: usize = 0x0766_6a28;
pub const STUDIO_PAGES: usize = 0x0766_6a30;
pub const STUDIO_OUTPUT_COUNTER: usize = 0x076b_9250;
pub const STUDIO_RECORD: usize = 0x90;
pub const STUDIO_PER_PAGE: usize = 16;
/// Entity position, sector packed (Menyoo `unpack_sector_pos`, entity + 0x70).
pub const ENT_POS: usize = 0x70;
/// At most this many pool slots are walked.
pub const POOL_MAX_SLOTS: u32 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolHeader {
    pub storage: usize,
    pub elem: u32,
    pub count: u32,
    pub flags: usize,
    pub mask: u32,
}

/// Decodes the 0x38-byte pool header; `None` when any value is implausible.
pub fn pool_header(raw: &[u8; 0x38]) -> Option<PoolHeader> {
    let q = |o: usize| u64::from_le_bytes(raw[o..o + 8].try_into().unwrap());
    let d = |o: usize| u32::from_le_bytes(raw[o..o + 4].try_into().unwrap());
    let h = PoolHeader { storage: plausible(q(0))?, elem: d(8), count: d(0xc), flags: plausible(q(0x28))?, mask: d(0x30) };
    ((64..=32_768).contains(&h.elem) && h.count != 0 && h.count <= POOL_MAX_SLOTS).then_some(h)
}

/// Whether a slot's flag word marks a live entry (Menyoo's rule: all mask bits set, or nonzero without a mask).
pub fn slot_live(flag: u32, mask: u32) -> bool {
    if mask != 0 { flag & mask == mask } else { flag != 0 }
}

/// Sector-packed position: local x, local y, world z, i16 sector x, i16 sector y (32 m sectors).
pub fn unpack_sector_pos(raw: &[u8; 16]) -> [f32; 3] {
    let f = |o: usize| f32::from_le_bytes(raw[o..o + 4].try_into().unwrap());
    let sx = i16::from_le_bytes([raw[12], raw[13]]);
    let sy = i16::from_le_bytes([raw[14], raw[15]]);
    [f(0) + f32::from(sx) * 32.0, f(4) + f32::from(sy) * 32.0, f(8)]
}

pub fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// The fields BV names in one studio record: +0x70 (name hash), +0x80 (state), +0x88 (store id), +0x8C.
pub fn studio_fields(rec: &[u8]) -> [u32; 4] {
    let d = |o: usize| rec.get(o..o + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()));
    [d(0x70), d(0x80), d(0x88), d(0x8c)]
}

/// Lower-case hex of a byte run, for raw dumps in the log.
pub fn hex_bytes(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The camera block as little-endian f32 values (finite ones printed short, others as `nan`), for the log.
pub fn floats_text(b: &[u8]) -> String {
    b.chunks_exact(4)
        .map(|c| {
            let v = f32::from_le_bytes(c.try_into().unwrap());
            if v.is_finite() && v.abs() < 1.0e7 { format!("{v:.3}") } else { "x".into() }
        })
        .collect::<Vec<_>>()
        .join(",")
}
