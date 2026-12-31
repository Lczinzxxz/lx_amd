use super::*;

// ------------------------------------------------------------------------------------------------ memory reader

/// A reader that fails instead of faulting (the DLL's is ReadProcessMemory on its own process).
pub trait Mem {
    fn bytes(&self, address: usize, out: &mut [u8]) -> bool;
    fn u8(&self, a: usize) -> Option<u8> {
        let mut b = [0; 1];
        self.bytes(a, &mut b).then(|| b[0])
    }
    fn u16(&self, a: usize) -> Option<u16> {
        let mut b = [0; 2];
        self.bytes(a, &mut b).then(|| u16::from_le_bytes(b))
    }
    fn u32(&self, a: usize) -> Option<u32> {
        let mut b = [0; 4];
        self.bytes(a, &mut b).then(|| u32::from_le_bytes(b))
    }
    fn u64(&self, a: usize) -> Option<u64> {
        let mut b = [0; 8];
        self.bytes(a, &mut b).then(|| u64::from_le_bytes(b))
    }
}

/// A plausible user-mode pointer (the 0x10000 floor is Menyoo's and mem.rs's).
pub fn plausible(v: u64) -> Option<usize> {
    (0x1_0000..0x7FFF_FFFF_0000).contains(&v).then_some(v as usize)
}

/// The component of entity `ent` in column `col`, read the way 0xFE83B0 / 0x4DD490 compute it. `Ok(None)` = the game
/// would return null (not a ped-class handle, or no component); `Err` = a read failed or a pointer is implausible.
pub fn component(m: &dyn Mem, base: usize, ent: u32, col: u32) -> Result<Option<usize>, &'static str> {
    if ent & 0x3e_0000 != 0x6_0000 {
        return Ok(None);
    }
    let stride = m.u32(base + POOL_STRIDE).ok_or("pool_stride_unreadable")?;
    let map = plausible(m.u64(base + POOL_MAP).ok_or("pool_map_unreadable")?).ok_or("pool_map_implausible")?;
    // 32-bit arithmetic, as the game's imul/add on ecx
    let index = (ent & 0x1_ffff).wrapping_mul(stride).wrapping_add(col) as usize;
    let w = m.u16(map + index * 2).ok_or("pool_index_unreadable")?;
    if w == 0xffff {
        return Ok(None);
    }
    let slabs = plausible(m.u64(base + POOL_SLABS).ok_or("pool_slabs_unreadable")?).ok_or("pool_slabs_implausible")?;
    let start = m.u64(slabs + col as usize * 16).ok_or("slab_start_unreadable")?;
    let size = m.u64(slabs + col as usize * 16 + 8).ok_or("slab_size_unreadable")?;
    let elem = u64::from(w).wrapping_mul(size).wrapping_add(start);
    plausible(elem).map(Some).ok_or("component_implausible")
}

/// The result of the per-type item table lookup (0x65FB0 = 0x3E24460 on `[0xAB566C0] + type*0x30`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lookup {
    /// `tbl+0x28 != 1`: the game returns null without probing.
    NotBuilt,
    Absent,
    /// The item's 0x58-byte record.
    Found(usize),
}

impl Lookup {
    pub fn fits(&self) -> bool {
        matches!(self, Lookup::Found(_))
    }
}

/// Memory-only replica of 0x3E24460 (swiss table, 16 control bytes + 16 slots of 12 bytes per 0xD0 group, linear probing,
/// stop at a group holding an EMPTY 0x80 control byte). Bounded to the group count and 4096 probes.
pub fn metaped_lookup(m: &dyn Mem, base: usize, mtype: u8, item: u32) -> Result<Lookup, &'static str> {
    let tables = plausible(m.u64(base + METAPED_TABLES).ok_or("tables_unreadable")?).ok_or("tables_implausible")?;
    let tbl = tables + usize::from(mtype) * 0x30;
    if m.u8(tbl + 0x28).ok_or("table_unreadable")? != 1 {
        return Ok(Lookup::NotBuilt);
    }
    let count = m.u32(tbl + 0x18).ok_or("table_unreadable")?;
    if count == 0 {
        return Ok(Lookup::Absent);
    }
    if !count.is_power_of_two() || count > (1 << 20) {
        return Err("group_count_implausible");
    }
    let groups = plausible(m.u64(tbl + 0x20).ok_or("table_unreadable")?).ok_or("groups_implausible")?;
    let records = m.u64(tbl + 0x10).ok_or("table_unreadable")?;
    let h2 = (item & 0x7f) as u8;
    let mut g = (item >> 7) & (count - 1);
    for _ in 0..count.min(4096) {
        let at = groups + g as usize * 0xd0;
        let mut ctrl = [0u8; 16];
        if !m.bytes(at, &mut ctrl) {
            return Err("group_unreadable");
        }
        for (s, c) in ctrl.iter().enumerate() {
            if *c == h2 {
                let slot = at + 0x10 + s * 12;
                if m.u32(slot).ok_or("slot_unreadable")? == item {
                    let idx = m.u32(slot + 4).ok_or("slot_unreadable")?;
                    let rec = u64::from(idx).wrapping_mul(0x58).wrapping_add(records);
                    return plausible(rec).map(Lookup::Found).ok_or("record_implausible");
                }
            }
        }
        if ctrl.contains(&0x80) {
            return Ok(Lookup::Absent);
        }
        g = (g + 1) & (count - 1);
    }
    Err("probe_limit")
}

/// One entry of the worn list (the MetaPed component list).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WornSlot {
    pub index: u32,
    pub item: u32,
    pub cat: u32,
    /// The slot's u32 words at +0x08..+0x24. Which one holds the variation ("pack") is not located; Menyoo probes these
    /// eight for a validated variation. A pack read-back here is "the expected pack is one of these words".
    pub words: [u32; 8],
}

/// Reads the component list of `meta`. Slots with an unreadable or implausible pointer are skipped (counted).
pub fn read_worn(m: &dyn Mem, meta: usize) -> Result<(Vec<WornSlot>, u32), &'static str> {
    let count = m.u32(meta + META_COUNT).ok_or("worn_count_unreadable")?;
    if count > MAX_WORN {
        return Err("worn_count_implausible");
    }
    let mut out = Vec::with_capacity(count as usize);
    let mut skipped = 0;
    for i in 0..count {
        let Some(chunk) = m.u64(meta + META_CHUNKS + (i as usize / 3) * 8).and_then(plausible) else {
            skipped += 1;
            continue;
        };
        let slot = chunk + (i as usize % 3) * SLOT_SIZE;
        let Some(def) = m.u64(slot).and_then(plausible) else {
            skipped += 1;
            continue;
        };
        let (Some(item), Some(cat)) = (m.u32(def + DEF_ITEM), m.u32(def + DEF_CAT)) else {
            skipped += 1;
            continue;
        };
        let mut raw = [0u8; 32];
        let words = if m.bytes(slot + 8, &mut raw) {
            let mut w = [0u32; 8];
            for (k, c) in raw.chunks_exact(4).enumerate() {
                w[k] = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            }
            w
        } else {
            [0; 8]
        };
        out.push(WornSlot { index: i, item, cat, words });
    }
    Ok((out, skipped))
}

/// The items of a worn list, sorted (a multiset).
pub fn items_of(worn: &[WornSlot]) -> Vec<u32> {
    let mut v: Vec<u32> = worn.iter().map(|w| w.item).collect();
    v.sort_unstable();
    v
}

#[cfg(feature = "testkit")]
/// `(added, removed)` between two item multisets (both sorted).
pub fn diff_items(before: &[u32], after: &[u32]) -> (Vec<u32>, Vec<u32>) {
    let (mut added, mut removed) = (Vec::new(), Vec::new());
    let (mut i, mut j) = (0, 0);
    while i < before.len() || j < after.len() {
        match (before.get(i), after.get(j)) {
            (Some(a), Some(b)) if a == b => {
                i += 1;
                j += 1;
            }
            (Some(a), Some(b)) if a < b => {
                removed.push(*a);
                i += 1;
            }
            (Some(_), Some(b)) => {
                added.push(*b);
                j += 1;
            }
            (Some(a), None) => {
                removed.push(*a);
                i += 1;
            }
            (None, Some(b)) => {
                added.push(*b);
                j += 1;
            }
            (None, None) => break,
        }
    }
    (added, removed)
}

/// What the player reads give. Every field is read-only memory; `None` = unreadable or implausible.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlayerRead {
    pub ped: usize,
    pub ent: Option<u32>,
    pub draw: Option<u64>,
    pub record: Option<usize>,
    pub model_key: Option<u64>,
    pub marker: Option<u32>,
    /// What 0x2799490 returns for this model: 0 when the marker is the male marker, else 1.
    pub mtype: Option<u8>,
    pub meta: Option<usize>,
    pub inv: Option<usize>,
    /// The first read that failed, for the log.
    pub error: Option<&'static str>,
}

pub fn metaped_type(marker: u32) -> u8 {
    u8::from(marker != MALE_MARKER)
}

/// Reads the player. `ped == 0` = no player ped (or unreadable global, then `error` says so).
pub fn read_player(m: &dyn Mem, base: usize) -> PlayerRead {
    let mut p = PlayerRead::default();
    let Some(raw) = m.u64(base + PLAYER_PED_PTR) else {
        p.error = Some("player_ptr_unreadable");
        return p;
    };
    let Some(ped) = plausible(raw) else {
        return p;
    };
    read_ped(m, base, ped)
}

/// The same reads for any ped pointer (the player's, or a pool entry's for the scene watcher). Read-only.
pub fn read_ped(m: &dyn Mem, base: usize, ped: usize) -> PlayerRead {
    let mut p = PlayerRead::default();
    p.ped = ped;
    p.ent = m.u32(ped + PED_ENT);
    p.draw = m.u64(ped + PED_DRAW);
    p.record = m.u64(ped + PED_RECORD).and_then(plausible);
    if let Some(r) = p.record {
        p.model_key = m.u64(r + REC_MODEL_KEY);
        p.marker = m.u32(r + REC_MARKER);
        p.mtype = p.marker.map(metaped_type);
    } else {
        p.error.get_or_insert("record_unreadable");
    }
    if let Some(ent) = p.ent {
        match component(m, base, ent, COL_METAPED) {
            Ok(meta) => p.meta = meta,
            Err(e) => {
                p.error.get_or_insert(e);
            }
        }
        match component(m, base, ent, COL_INVENTORY) {
            Ok(Some(c)) => p.inv = m.u64(c + INV_FROM_COMPONENT).and_then(plausible),
            Ok(None) => {}
            Err(e) => {
                p.error.get_or_insert(e);
            }
        }
    } else {
        p.error.get_or_insert("ent_unreadable");
    }
    p
}
