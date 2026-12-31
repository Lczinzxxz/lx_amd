//! Fur discovery probe (findings/DD-fur-materials.md section 6): the pure part. Config, the file values of the fur
//! items' metaped records (tools/furmat/fur_materials.py --rust), the in-memory record check, the zone tint write
//! value, the appearance-entry snapshot diff and the state machine that runs the candidate writes one after the
//! other on the preview copy's item. No I/O here: `dll/src/fur_probe.rs` is the game side. Host-tested by
//! dll/probe-pure.
//!
//! What it tests (DD s2, s5): a zone-mapped fur item (tails, suits, gloves, shoes) takes its colours from the 3 tint
//! bytes of its metaped record (+0x20: zone 0 ground, zone 1 R area, zone 2 B area of the zone map), indices into a
//! palette that is not decoded. In memory the record starts at item def +0x50 (probe_logic DEF_ITEM), so the tint
//! bytes are at def +0x70. One candidate = one zone: write one other palette index there (one aligned u32 store,
//! the other three bytes unchanged), hold, put the original back. The def is the item's (every wearer), the probe
//! runs only while the player does not wear the item.

use crate::probe_logic::{config_value, parse_hex_u32, DEF_ITEM};
use crate::recolor_logic::{hex, u32_at};

/// The metaped record in memory: def + 0x50 = record +0x00.
pub const REC_IN_DEF: usize = DEF_ITEM;
/// Bytes of the record compared with the file (key .. material key).
pub const REC_CHECK_LEN: usize = 0x28;
/// The tint bytes: record +0x20.
pub const TINT_OFF: usize = 0x20;
pub const DEFAULT_HOLD_MS: u64 = 12_000;
pub const GAP_MS: u64 = 2_000;
/// Appearance entries snapshotted (0x110 each from appearance +0x20, findings/CO s1).
pub const APP_ENTRIES: usize = 64;
pub const APP_ENTRY: usize = 0x110;
/// Entry fields (0x27BF3C0): +0x08 shader instance, +0xA4 u32 param count, +0xA8 param list (16-byte items:
/// 12-byte value, u16 param id at +0x0C).
pub const E_SHADER: usize = 0x08;
pub const E_COUNT: usize = 0xA4;
pub const E_PARAMS: usize = 0xA8;
pub const PARAM: usize = 0x10;
pub const MAX_PARAMS: u32 = 256;
/// Palette indices seen on other colourways of the same costume sets (DD s2): the default replacement.
pub const ALT_A: u8 = 0x64;
pub const ALT_B: u8 = 0x39;
/// Most palette indices one run samples per zone.
pub const MAX_INDICES: usize = 16;

/// The run's steps: (zone, fixed index or None = `alt_index`), zones outer, indices inner.
pub fn steps(zones: &[u8], indices: &[u8]) -> Vec<(u8, Option<u8>)> {
    let mut out = Vec::new();
    for z in zones {
        if indices.is_empty() {
            out.push((*z, None));
        }
        for i in indices {
            out.push((*z, Some(*i)));
        }
    }
    out
}

/// The file values of one item's metaped record (tools/furmat/fur_materials.py --rust).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileRow {
    pub item: u32,
    pub parent: u32,
    pub cat: u32,
    pub kind: u32,
    pub tint: [u8; 4],
    pub mat: u32,
    /// Material override colours (component 0) per sub-material: the colour needles for the dump.
    pub parts: &'static [(u8, [u8; 4])],
}

/// Generated 12-11 by `python3 -I tools/furmat/fur_materials.py --rust` (villain-wear-furry.tsv, 32 ids).
pub const FILE_ROWS: &[FileRow] = &[
    FileRow { item: 0x7fe398da, parent: 0x5e478c3c, cat: 0xcb9390d3, kind: 0x1a5e6fbf, tint: [0x39, 0x06, 0x00, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0x5424b945, parent: 0xd8fa81a4, cat: 0xcb9390d3, kind: 0x385e3f0d, tint: [0xe9, 0x00, 0x00, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0xae55c064, parent: 0x1f1302ba, cat: 0x596dbab8, kind: 0xa7c8d8e0, tint: [0x00, 0x00, 0x00, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0x83350801, parent: 0x1f1302ba, cat: 0x596dbab8, kind: 0xfcef23e3, tint: [0xff, 0xff, 0xff, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0x6515cecd, parent: 0xfb1ebace, cat: 0x596dbab8, kind: 0x1a5e6fbf, tint: [0x64, 0x00, 0x6d, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0x408405aa, parent: 0xfb1ebace, cat: 0x596dbab8, kind: 0x1a5e6fbf, tint: [0x39, 0x06, 0x00, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0x1a63cd8e, parent: 0x291a16d4, cat: 0x596dbab8, kind: 0x1a5e6fbf, tint: [0xe9, 0xe8, 0xe8, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0xd33c31b3, parent: 0xb9936c3b, cat: 0xeabe0032, kind: 0x1a5e6fbf, tint: [0x90, 0x00, 0x06, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0x23a0040f, parent: 0xb9936c3b, cat: 0xeabe0032, kind: 0x1a5e6fbf, tint: [0x00, 0x06, 0x06, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0x31e1a092, parent: 0xb9936c3b, cat: 0xeabe0032, kind: 0x1a5e6fbf, tint: [0x00, 0x00, 0x06, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0x5275975e, parent: 0x7e1e30d9, cat: 0x9925c067, kind: 0xfcef23e3, tint: [0xff, 0xff, 0xff, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0x04912531, parent: 0x54a60902, cat: 0x7505ef42, kind: 0xfcef23e3, tint: [0xff, 0xff, 0xff, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0xf253ef95, parent: 0xe97fe5f6, cat: 0x7505ef42, kind: 0xfcef23e3, tint: [0xff, 0xff, 0xff, 0x00], mat: 0xb12fbfd1, parts: &[(0, [0x5b, 0x43, 0x26, 0xff]), (1, [0x56, 0x42, 0x24, 0xff]), (2, [0x9f, 0x78, 0x5c, 0xff]), (3, [0x6d, 0x39, 0x23, 0xff]), (4, [0x68, 0x30, 0x1b, 0xff]), (5, [0x28, 0x28, 0x28, 0xff]), (6, [0x80, 0x65, 0x3c, 0xff])] },
    FileRow { item: 0xc69879c5, parent: 0xef7eb545, cat: 0x7505ef42, kind: 0xfcef23e3, tint: [0xff, 0xff, 0xff, 0x00], mat: 0x893dc5f7, parts: &[(0, [0xbc, 0x4a, 0x00, 0xff]), (3, [0x22, 0x1a, 0x15, 0xff]), (4, [0xac, 0xa8, 0x7c, 0xff]), (5, [0x23, 0x23, 0x23, 0xff]), (6, [0x7b, 0x0c, 0x0c, 0xff])] },
    FileRow { item: 0xed18ae9d, parent: 0x5e569f2f, cat: 0x7505ef42, kind: 0xfcef23e3, tint: [0xff, 0xff, 0xff, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0x07e75ff4, parent: 0x7c92e429, cat: 0xd7c6badd, kind: 0x1a5e6fbf, tint: [0x90, 0x00, 0x06, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0x8c896b7a, parent: 0x7c92e429, cat: 0xd7c6badd, kind: 0x1a5e6fbf, tint: [0x00, 0x06, 0x06, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0xa839d1ac, parent: 0x4d020508, cat: 0xd7c6badd, kind: 0x1a5e6fbf, tint: [0xe9, 0x00, 0x00, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0x918a3c27, parent: 0x5e478c3c, cat: 0xcb9390d3, kind: 0x1a5e6fbf, tint: [0x00, 0x00, 0x00, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0x6df7e091, parent: 0xfb1ebace, cat: 0x596dbab8, kind: 0x1a5e6fbf, tint: [0x00, 0x00, 0x00, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0xecd49679, parent: 0xb9936c3b, cat: 0xeabe0032, kind: 0x00000000, tint: [0xff, 0xff, 0xff, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0xb6f2da7a, parent: 0x86d1eaad, cat: 0x7505ef42, kind: 0xfcef23e3, tint: [0xff, 0xff, 0xff, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0x37d14207, parent: 0x7c92e429, cat: 0xd7c6badd, kind: 0x1a5e6fbf, tint: [0x00, 0x00, 0x00, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0x86d1eaad, parent: 0x764295ab, cat: 0x7505ef42, kind: 0xa7c8d8e0, tint: [0x00, 0x00, 0x00, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0xef7eb545, parent: 0x764295ab, cat: 0x7505ef42, kind: 0xa7c8d8e0, tint: [0x00, 0x00, 0x00, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0x73a62cb1, parent: 0x86d1eaad, cat: 0x7505ef42, kind: 0xfcef23e3, tint: [0xff, 0xff, 0xff, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0xe97fe5f6, parent: 0x764295ab, cat: 0x7505ef42, kind: 0xa7c8d8e0, tint: [0x00, 0x00, 0x00, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0x54a60902, parent: 0x351c25ec, cat: 0x7505ef42, kind: 0xa7c8d8e0, tint: [0x00, 0x00, 0x00, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0xa0446deb, parent: 0x54a60902, cat: 0x7505ef42, kind: 0x2451ecaf, tint: [0x52, 0x06, 0x51, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0x69267fb0, parent: 0x54a60902, cat: 0x7505ef42, kind: 0x2451ecaf, tint: [0xee, 0x06, 0xee, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0x5255520e, parent: 0x54a60902, cat: 0x7505ef42, kind: 0x3a8bf3f2, tint: [0x76, 0x67, 0x62, 0x00], mat: 0x00000000, parts: &[] },
    FileRow { item: 0x7c92e429, parent: 0x422ad688, cat: 0xd7c6badd, kind: 0xa7c8d8e0, tint: [0x00, 0x00, 0x00, 0x00], mat: 0x00000000, parts: &[] },
];

pub fn file_row(item: u32) -> Option<&'static FileRow> {
    FILE_ROWS.iter().find(|r| r.item == item)
}

/// Zones a row tints (byte != 0xff).
pub fn tinted_zones(row: &FileRow) -> Vec<u8> {
    (0..3u8).filter(|z| row.tint[*z as usize] != 0xff).collect()
}

/// The replacement palette index for a zone whose index is `cur` (`fixed` from the config wins).
pub fn alt_index(cur: u8, fixed: Option<u8>) -> u8 {
    match fixed {
        Some(v) if v != cur => v,
        _ if cur != ALT_A => ALT_A,
        _ => ALT_B,
    }
}

/// The u32 to store at record +0x20: the live tint with byte `zone` set to `index`.
pub fn tint_with(live: [u8; 4], zone: u8, index: u8) -> [u8; 4] {
    let mut t = live;
    t[zone as usize & 3] = index;
    t
}

/// Most items one run tests (`recolor_fur_items`) and most whole-tint candidates per item.
pub const MAX_ITEMS: usize = 6;
pub const MAX_TINTS: usize = 8;
/// The `Write` label of a whole-tint candidate (all three zones in one store).
pub const ALL_ZONES: u8 = 3;

/// One item of `recolor_fur_items` (r18h, findings/DX-colour-zones-live.md): the item and the whole tints (rows of
/// zones 0, 1, 2) written in turn. No tints = read-only: the record, the dumps and the colour check only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FurItemPlan {
    pub item: u32,
    pub tints: Vec<[u8; 3]>,
}

/// One candidate of an item's run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FurStep {
    /// The legacy single-zone candidate: zone, fixed index or None = `alt_index`.
    Zone(u8, Option<u8>),
    /// A whole tint: bytes 0..2 replaced, byte 3 kept, one aligned u32 store.
    Tint([u8; 3]),
}

impl FurStep {
    /// The machine's label: the zone, or `ALL_ZONES` for a whole tint.
    pub fn label(self) -> u8 {
        match self {
            FurStep::Zone(z, _) => z,
            FurStep::Tint(_) => ALL_ZONES,
        }
    }
}

/// The u32 a candidate stores (from the live tint `cur`; `file` = the file row's tint). A whole tint never turns a
/// zone on that the file has off (0xff) or off that it has on, and must differ from the live value.
pub fn step_value(cur: [u8; 4], step: FurStep, file: [u8; 4]) -> Result<[u8; 4], &'static str> {
    match step {
        FurStep::Zone(z, fixed) => Ok(tint_with(cur, z, alt_index(cur[z as usize & 3], fixed))),
        FurStep::Tint(t) => {
            for z in 0..3 {
                if (file[z] == 0xff) != (t[z] == 0xff) {
                    return Err("tint_would_switch_a_zone_layer");
                }
            }
            let new = [t[0], t[1], t[2], cur[3]];
            if new == cur {
                return Err("tint_equals_live");
            }
            Ok(new)
        }
    }
}

/// `recolor_fur_items = 6df7e091:390600/e9e800, 918a3c27:390600, 5255520e` (hex item, optional `:` and whole tints
/// separated by `/`). Bad entries are left out with a warning.
pub fn parse_items(v: &str) -> (Vec<FurItemPlan>, Vec<String>) {
    let mut out: Vec<FurItemPlan> = Vec::new();
    let mut w = Vec::new();
    for part in v.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let (id, tints) = match part.split_once(':') {
            Some((a, b)) => (a.trim(), Some(b.trim())),
            None => (part, None),
        };
        let Some(item) = parse_hex_u32(id).filter(|x| *x != 0) else {
            w.push(format!("recolor_fur_items: `{part}` is not a hex item id; left out"));
            continue;
        };
        let mut list = Vec::new();
        let mut ok = true;
        for t in tints.map(|t| t.split('/').map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>()).unwrap_or_default() {
            match (t.len() == 6).then(|| u32::from_str_radix(t, 16).ok()).flatten() {
                Some(x) if list.len() < MAX_TINTS => list.push([(x >> 16) as u8, (x >> 8) as u8, x as u8]),
                Some(_) => {
                    w.push(format!("recolor_fur_items: {item:08x} more than {MAX_TINTS} tints; the rest left out"));
                    break;
                }
                None => ok = false,
            }
        }
        if !ok {
            w.push(format!("recolor_fur_items: {item:08x} has a tint that is not 6 hex digits; item left out"));
            continue;
        }
        if out.iter().any(|p| p.item == item) {
            continue;
        }
        if out.len() >= MAX_ITEMS {
            w.push(format!("recolor_fur_items: more than {MAX_ITEMS} items; the rest left out"));
            break;
        }
        out.push(FurItemPlan { item, tints: list });
    }
    (out, w)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FurConfig {
    pub on: bool,
    pub item: u32,
    /// Zones tried in order (default: the zones the file row tints).
    pub zones: Vec<u8>,
    /// Palette indices written in turn per zone (empty = one `alt_index` per zone); up to `MAX_INDICES`.
    /// A list samples palette rows live (each index = one held candidate).
    pub indices: Vec<u8>,
    pub hold_ms: u64,
    /// The items of the run in order. Without `recolor_fur_items`: the one `item` with the zone / index candidates.
    pub items: Vec<FurItemPlan>,
    /// `recolor_fur_items` was given (whole-tint plans; `zones` / `indices` unused).
    pub by_items: bool,
}

impl FurConfig {
    /// The candidates of one item of the run.
    pub fn plan(&self, p: &FurItemPlan) -> Vec<FurStep> {
        if self.by_items {
            if file_row(p.item).is_none_or(|r| tinted_zones(r).is_empty()) {
                return Vec::new();
            }
            return p.tints.iter().map(|t| FurStep::Tint(*t)).collect();
        }
        if file_row(p.item).is_none() {
            return Vec::new();
        }
        steps(&self.zones, &self.indices).into_iter().map(|(z, i)| FurStep::Zone(z, i)).collect()
    }
}

impl FurConfig {
    /// Keys: recolor_fur on|off (default off), recolor_item hex (shared with recolor_test), recolor_fur_zones
    /// "0,1,2", recolor_fur_index hex byte list "39,64", recolor_fur_hold_ms (3000..60000). Bad values keep the default + warning.
    pub fn parse(text: &str) -> (FurConfig, Vec<String>) {
        let mut w = Vec::new();
        let on = config_value(text, "recolor_fur").is_some_and(|v| v.eq_ignore_ascii_case("on"));
        let item = match config_value(text, "recolor_item").map(|v| (v, parse_hex_u32(v))) {
            Some((_, Some(x))) if x != 0 => x,
            Some((v, _)) => {
                w.push(format!("recolor_item={v} is not a nonzero hex item id; 7fe398da used"));
                0x7fe3_98da
            }
            None => 0x7fe3_98da,
        };
        let row = file_row(item);
        if on && row.is_none() {
            w.push(format!("recolor_item={item:08x} has no file row (not a fur item of DD): read-only dumps, no write"));
        }
        let mut zones = row.map(tinted_zones).unwrap_or_default();
        if let Some(v) = config_value(text, "recolor_fur_zones") {
            let z: Option<Vec<u8>> = v.split(',').map(|s| s.trim().parse::<u8>().ok().filter(|n| *n < 3)).collect();
            match z {
                Some(z) if !z.is_empty() => zones = z,
                _ => w.push(format!("recolor_fur_zones={v} is not a list of 0,1,2; default kept")),
            }
        }
        let mut indices = Vec::new();
        if let Some(v) = config_value(text, "recolor_fur_index") {
            let l: Option<Vec<u8>> = v.split(',').map(|s| parse_hex_u32(s.trim()).filter(|x| *x < 0xff).map(|x| x as u8)).collect();
            match l {
                Some(l) if !l.is_empty() && l.len() <= MAX_INDICES => indices = l,
                _ => w.push(format!("recolor_fur_index={v} is not 1..{MAX_INDICES} hex bytes below ff; default kept")),
            }
        }
        let mut hold_ms = DEFAULT_HOLD_MS;
        if let Some(v) = config_value(text, "recolor_fur_hold_ms") {
            match v.parse::<u64>() {
                Ok(x) if (3_000..=60_000).contains(&x) => hold_ms = x,
                _ => w.push(format!("recolor_fur_hold_ms={v} is not 3000..60000; default kept")),
            }
        }
        let (mut items, mut by_items) = (vec![FurItemPlan { item, tints: Vec::new() }], false);
        if let Some(v) = config_value(text, "recolor_fur_items") {
            let (l, ww) = parse_items(v);
            w.extend(ww);
            if l.is_empty() {
                w.push(format!("recolor_fur_items={v} names no item; recolor_item {item:08x} used"));
            } else {
                for p in &l {
                    if on && file_row(p.item).is_none() {
                        w.push(format!("recolor_fur_items: {:08x} has no file row: read-only dumps, no write", p.item));
                    }
                }
                items = l;
                by_items = true;
            }
        }
        (FurConfig { on, item, zones, indices, hold_ms, items, by_items }, w)
    }
}

/// One compared field of the in-memory record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecField {
    pub name: &'static str,
    pub live: u32,
    pub file: u32,
}

impl RecField {
    pub fn ok(&self) -> bool {
        self.live == self.file
    }
}

/// The in-memory record (def + 0x50, `REC_CHECK_LEN` bytes) against the file row.
pub fn check_record(live: &[u8], row: &FileRow) -> Vec<RecField> {
    let f = |name, off, file| RecField { name, live: u32_at(live, off), file };
    vec![
        f("key", 0, row.item),
        f("parent", 4, row.parent),
        f("cat", 0x18, row.cat),
        f("kind", 0x1c, row.kind),
        f("tint", TINT_OFF, u32::from_le_bytes(row.tint)),
        f("mat", 0x24, row.mat),
    ]
}

/// A write is allowed only when key, parent and tint match the file (the bytes are the item's record).
pub fn write_allowed(fields: &[RecField]) -> Result<(), &'static str> {
    for (n, why) in [("key", "key_mismatch"), ("parent", "parent_mismatch"), ("tint", "tint_mismatch")] {
        if !fields.iter().any(|x| x.name == n && x.ok()) {
            return Err(why);
        }
    }
    Ok(())
}

/// One appearance entry as snapshotted: shader instance, param count, param list pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EntrySnap {
    pub shader: u64,
    pub count: u32,
    pub params: u64,
}

pub fn entry_snap(e: &[u8]) -> EntrySnap {
    let u64_at = |o: usize| u64::from_le_bytes(e[o..o + 8].try_into().unwrap_or([0; 8]));
    EntrySnap { shader: u64_at(E_SHADER), count: u32_at(e, E_COUNT), params: u64_at(E_PARAMS) }
}

/// Entries that are new or changed with the item on (`on`) against the snapshot without it (`off`); with no `off`
/// snapshot every entry with a shader counts.
pub fn changed_entries(off: Option<&[EntrySnap]>, on: &[EntrySnap]) -> Vec<usize> {
    on.iter()
        .enumerate()
        .filter(|(i, e)| e.shader != 0 && off.is_none_or(|o| o.get(*i) != Some(*e)))
        .map(|(i, _)| i)
        .collect()
}

/// One param list item: id (u16 at +0x0C), the u16 after it, the 12-byte value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParamItem {
    pub id: u16,
    pub extra: u16,
    pub value: [u8; 12],
}

pub fn parse_params(b: &[u8]) -> Vec<ParamItem> {
    b.chunks_exact(PARAM)
        .map(|c| {
            let mut value = [0u8; 12];
            value.copy_from_slice(&c[..12]);
            ParamItem { id: u16::from_le_bytes([c[12], c[13]]), extra: u16::from_le_bytes([c[14], c[15]]), value }
        })
        .collect()
}

/// Texture-binding ids of 0x27BF3C0 (0x95..0xCC): not colours.
pub fn is_texture_id(id: u16) -> bool {
    (0x95..=0xCC).contains(&id)
}

/// A value that looks like an RGB colour: three finite f32 in 0..=1 (not all 0, not all 1).
pub fn colour_like(v: &[u8; 12]) -> Option<[f32; 3]> {
    let f = |k: usize| f32::from_le_bytes([v[4 * k], v[4 * k + 1], v[4 * k + 2], v[4 * k + 3]]);
    let c = [f(0), f(1), f(2)];
    let ok = c.iter().all(|x| x.is_finite() && (0.0..=1.0).contains(x));
    (ok && c != [0.0; 3] && c != [1.0; 3]).then_some(c)
}

pub fn value_hex(p: &ParamItem) -> String {
    hex(&p.value)
}

// ------------------------------------------------------------------------------------------------ machine

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FurSeen {
    pub now_ms: u64,
    pub menu_open: bool,
    pub copy: usize,
    pub copy_is_player: bool,
    pub copy_wears: Option<bool>,
    pub player_wears: Option<bool>,
    pub dress: Option<u64>,
    pub unloading: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FurAct {
    Refuse(&'static str),
    Wait(&'static str),
    /// Appearance snapshot without the item (once, before the item is on the copy).
    SnapOff,
    /// Read-only: the record check and the dumps with the item on; answer with `located`.
    Locate,
    /// Write candidate zone `zone`; answer with `wrote`.
    Write(u8),
    /// The copy's item was rebuilt while a candidate is in place (log + dump).
    Redressed(u8),
    /// Put the original tint back (`why`); answer nothing.
    Restore(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FurPhase {
    Waiting,
    Ready { next: usize },
    Holding { k: usize, until: u64, dress: Option<u64> },
    Gap { k: usize, until: u64 },
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FurMachine {
    pub phase: FurPhase,
    pub zones: Vec<u8>,
    pub hold_ms: u64,
    pub writes: u32,
    pub snapped_off: bool,
    last_note: Option<&'static str>,
}

impl FurMachine {
    pub fn new(zones: Vec<u8>, hold_ms: u64) -> FurMachine {
        FurMachine { phase: FurPhase::Waiting, zones, hold_ms, writes: 0, snapped_off: false, last_note: None }
    }

    pub fn done(&self) -> bool {
        self.phase == FurPhase::Done
    }

    fn holding(&self) -> bool {
        matches!(self.phase, FurPhase::Holding { .. })
    }

    fn note(&mut self, a: FurAct, out: &mut Vec<FurAct>) {
        let why = match a {
            FurAct::Refuse(w) | FurAct::Wait(w) => w,
            _ => return,
        };
        if self.last_note != Some(why) {
            self.last_note = Some(why);
            out.push(a);
        }
    }

    fn stop(&mut self, why: &'static str, out: &mut Vec<FurAct>) {
        if self.holding() {
            out.push(FurAct::Restore(why));
        }
        self.phase = FurPhase::Done;
    }

    pub fn step(&mut self, s: &FurSeen) -> Vec<FurAct> {
        let mut out = Vec::new();
        if self.done() {
            return out;
        }
        if s.unloading {
            self.stop("unload", &mut out);
            return out;
        }
        if s.player_wears == Some(true) || s.copy_is_player {
            if self.holding() || matches!(self.phase, FurPhase::Gap { .. }) {
                self.stop(if s.copy_is_player { "copy_is_player" } else { "player_wears_it" }, &mut out);
            } else {
                self.note(FurAct::Refuse(if s.copy_is_player { "copy_is_player" } else { "player_wears_it" }), &mut out);
            }
            return out;
        }
        if s.player_wears.is_none() {
            if self.holding() {
                self.stop("player_unreadable", &mut out);
            } else {
                self.note(FurAct::Refuse("player_unreadable"), &mut out);
            }
            return out;
        }
        if !s.menu_open || s.copy == 0 {
            let why = if !s.menu_open { "menu_closed" } else { "copy_gone" };
            if self.phase == FurPhase::Waiting {
                self.note(FurAct::Wait(if s.copy == 0 && s.menu_open { "no_copy" } else { why }), &mut out);
            } else {
                self.stop(why, &mut out);
            }
            return out;
        }
        match self.phase {
            FurPhase::Waiting => match s.copy_wears {
                Some(false) => {
                    if !self.snapped_off {
                        self.snapped_off = true;
                        out.push(FurAct::SnapOff);
                    }
                    self.note(FurAct::Wait("copy_not_wearing_item"), &mut out);
                }
                Some(true) => out.push(FurAct::Locate),
                None => self.note(FurAct::Wait("copy_unreadable"), &mut out),
            },
            FurPhase::Ready { next } => {
                if next >= self.zones.len() {
                    self.phase = FurPhase::Done;
                } else if s.copy_wears == Some(true) {
                    out.push(FurAct::Write(self.zones[next]));
                } else {
                    self.note(FurAct::Wait("copy_not_wearing_item"), &mut out);
                }
            }
            FurPhase::Holding { k, until, dress } => {
                if s.now_ms >= until {
                    out.push(FurAct::Restore("hold_done"));
                    self.phase = FurPhase::Gap { k, until: s.now_ms + GAP_MS };
                } else if s.dress.is_some() && s.dress != dress {
                    out.push(FurAct::Redressed(self.zones[k]));
                    self.phase = FurPhase::Holding { k, until, dress: s.dress };
                }
            }
            FurPhase::Gap { k, until } => {
                if s.now_ms >= until {
                    self.phase = FurPhase::Ready { next: k + 1 };
                }
            }
            FurPhase::Done => {}
        }
        out
    }

    /// Answer to `Locate`: `allowed` = the record matched and the page is writable (else dumps only, done).
    pub fn located(&mut self, allowed: bool) {
        self.phase = if allowed && !self.zones.is_empty() { FurPhase::Ready { next: 0 } } else { FurPhase::Done };
    }

    /// Answer to `Write`: on success hold; on failure stop (nothing in place).
    pub fn wrote(&mut self, ok: bool, s: &FurSeen) {
        let FurPhase::Ready { next } = self.phase else { return };
        if ok {
            self.writes += 1;
            self.phase = FurPhase::Holding { k: next, until: s.now_ms + self.hold_ms, dress: s.dress };
        } else {
            self.phase = FurPhase::Done;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(now: u64) -> FurSeen {
        FurSeen { now_ms: now, menu_open: true, copy: 0x1000_0000, copy_is_player: false, copy_wears: Some(true), player_wears: Some(false), dress: Some(1), unloading: false }
    }

    #[test]
    fn config_default_off_and_keys() {
        let (c, w) = FurConfig::parse("");
        assert!(!c.on && w.is_empty());
        assert_eq!(c.item, 0x7fe398da);
        assert_eq!(c.zones, vec![0, 1, 2], "tail colour 7 tints all three bytes (0x39, 0x06, 0x00)");
        let (c, w) = FurConfig::parse("recolor_fur = on\nrecolor_item = f253ef95\n");
        assert!(c.on && w.is_empty());
        assert!(c.zones.is_empty(), "the cat head tints no zone (ff ff ff): dumps only");
        let (c, w) = FurConfig::parse("recolor_fur=on\nrecolor_item=6515cecd\nrecolor_fur_zones=2,0\nrecolor_fur_index=39,64\nrecolor_fur_hold_ms=5000\n");
        assert!(w.is_empty(), "{w:?}");
        assert_eq!((c.zones.clone(), c.indices.clone(), c.hold_ms), (vec![2, 0], vec![0x39, 0x64], 5000));
        assert_eq!(steps(&c.zones, &c.indices), vec![(2, Some(0x39)), (2, Some(0x64)), (0, Some(0x39)), (0, Some(0x64))]);
        assert_eq!(steps(&[1], &[]), vec![(1, None)]);
        let (c, w) = FurConfig::parse("recolor_fur=on\nrecolor_item=12345678\nrecolor_fur_zones=3\nrecolor_fur_index=ff\nrecolor_fur_hold_ms=10\n");
        assert_eq!(w.len(), 4, "{w:?}");
        assert!(c.zones.is_empty() && c.indices.is_empty() && c.hold_ms == DEFAULT_HOLD_MS);
    }

    #[test]
    fn r18h_items_and_whole_tints() {
        let cfg = "recolor_fur = on\nrecolor_item = bae12188\nrecolor_fur_items = 6df7e091:390600/e9e800, 918a3c27:390600/e9e800, 5255520e\n";
        let (c, w) = FurConfig::parse(cfg);
        assert!(c.on && c.by_items);
        assert!(w.iter().all(|x| !x.contains("6df7e091") && !x.contains("5255520e")), "{w:?}");
        assert_eq!(c.items.len(), 3);
        assert_eq!(c.items[0], FurItemPlan { item: 0x6df7e091, tints: vec![[0x39, 0x06, 0x00], [0xe9, 0xe8, 0x00]] });
        assert_eq!(c.plan(&c.items[0]), vec![FurStep::Tint([0x39, 0x06, 0x00]), FurStep::Tint([0xe9, 0xe8, 0x00])]);
        // the rabbit mask: no tints = read-only (colour check), no candidate
        assert!(c.items[2].tints.is_empty() && c.plan(&c.items[2]).is_empty());
        // a baked item (ff ff ff) never gets a candidate, even with tints listed
        let (c2, _) = FurConfig::parse("recolor_fur=on\nrecolor_fur_items=f253ef95:390600\n");
        assert!(c2.plan(&c2.items[0]).is_empty());
        // without the key: the legacy single item with zone candidates
        let (c3, _) = FurConfig::parse("recolor_fur=on\nrecolor_item=7fe398da\nrecolor_fur_zones=1\n");
        assert!(!c3.by_items);
        assert_eq!(c3.plan(&c3.items[0]), vec![FurStep::Zone(1, None)]);
        // bad entries are left out with a warning
        let (l, w) = parse_items("zz, 6df7e091:39060, 918a3c27:390600/e9e800, 918a3c27");
        assert_eq!(l, vec![FurItemPlan { item: 0x918a3c27, tints: vec![[0x39, 6, 0], [0xe9, 0xe8, 0]] }]);
        assert_eq!(w.len(), 2, "{w:?}");
        assert_eq!(FurStep::Tint([1, 2, 3]).label(), ALL_ZONES);
    }

    #[test]
    fn whole_tint_value_keeps_byte3_and_zone_layers() {
        let apex = [0, 0, 0, 0];
        assert_eq!(step_value(apex, FurStep::Tint([0x39, 0x06, 0x00]), apex), Ok([0x39, 0x06, 0x00, 0x00]));
        assert_eq!(step_value([0, 0, 0, 0x7f], FurStep::Tint([0xe9, 0xe8, 0x00]), apex), Ok([0xe9, 0xe8, 0x00, 0x7f]));
        assert_eq!(step_value(apex, FurStep::Tint([0, 0, 0]), apex), Err("tint_equals_live"));
        assert_eq!(step_value(apex, FurStep::Tint([0xff, 0, 0]), apex), Err("tint_would_switch_a_zone_layer"));
        let off = [0xff, 0xff, 0xff, 0];
        assert_eq!(step_value(off, FurStep::Tint([0x39, 0xff, 0xff]), off), Err("tint_would_switch_a_zone_layer"));
        assert_eq!(step_value([0x39, 6, 0, 0], FurStep::Zone(1, Some(0x64)), [0x39, 6, 0, 0]), Ok([0x39, 0x64, 0, 0]));
    }

    #[test]
    fn rows_and_values() {
        assert_eq!(FILE_ROWS.len(), 32);
        let mut keys: Vec<u32> = FILE_ROWS.iter().map(|r| r.item).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), FILE_ROWS.len(), "one row per item");
        let tail = file_row(0x7fe398da).unwrap();
        assert_eq!(tinted_zones(tail), vec![0, 1, 2]);
        assert_eq!(tinted_zones(file_row(0xc69879c5).unwrap()), Vec::<u8>::new());
        assert_eq!(alt_index(0x39, None), 0x64);
        assert_eq!(alt_index(0x64, None), 0x39);
        assert_eq!(alt_index(0x00, Some(0x90)), 0x90);
        assert_eq!(alt_index(0x90, Some(0x90)), 0x64, "a fixed index equal to the current one is no test");
        assert_eq!(tint_with([0x39, 0x06, 0x00, 0x00], 1, 0x64), [0x39, 0x64, 0x00, 0x00]);
    }

    #[test]
    fn record_check() {
        let row = file_row(0x7fe398da).unwrap();
        let mut live = [0u8; REC_CHECK_LEN];
        live[0..4].copy_from_slice(&0x7fe398dau32.to_le_bytes());
        live[4..8].copy_from_slice(&0x5e478c3cu32.to_le_bytes());
        live[0x18..0x1c].copy_from_slice(&0xcb9390d3u32.to_le_bytes());
        live[0x1c..0x20].copy_from_slice(&0x1a5e6fbfu32.to_le_bytes());
        live[0x20..0x24].copy_from_slice(&[0x39, 0x06, 0x00, 0x00]);
        let f = check_record(&live, row);
        assert!(f.iter().all(RecField::ok));
        assert_eq!(write_allowed(&f), Ok(()));
        live[0x20] = 0x64;
        assert_eq!(write_allowed(&check_record(&live, row)), Err("tint_mismatch"));
        live[0] ^= 1;
        assert_eq!(write_allowed(&check_record(&live, row)), Err("key_mismatch"));
    }

    #[test]
    fn entries_and_params() {
        let mut e = vec![0u8; APP_ENTRY];
        e[E_SHADER..E_SHADER + 8].copy_from_slice(&0x7000_1000u64.to_le_bytes());
        e[E_COUNT..E_COUNT + 4].copy_from_slice(&3u32.to_le_bytes());
        e[E_PARAMS..E_PARAMS + 8].copy_from_slice(&0x7000_2000u64.to_le_bytes());
        let s = entry_snap(&e);
        assert_eq!(s, EntrySnap { shader: 0x7000_1000, count: 3, params: 0x7000_2000 });
        let off = [EntrySnap::default(), s];
        let mut s2 = s;
        s2.params = 0x7000_3000;
        let on = [s, s2];
        assert_eq!(changed_entries(Some(&off), &on), vec![0, 1]);
        assert_eq!(changed_entries(Some(&on), &on), Vec::<usize>::new());
        assert_eq!(changed_entries(None, &on), vec![0, 1]);
        let mut b = vec![0u8; 2 * PARAM];
        for (k, x) in [0.5f32, 0.25, 0.75].iter().enumerate() {
            b[4 * k..4 * k + 4].copy_from_slice(&x.to_le_bytes());
        }
        b[12..14].copy_from_slice(&0x40u16.to_le_bytes());
        b[PARAM + 12..PARAM + 14].copy_from_slice(&0x95u16.to_le_bytes());
        let p = parse_params(&b);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].id, 0x40);
        assert_eq!(colour_like(&p[0].value), Some([0.5, 0.25, 0.75]));
        assert_eq!(colour_like(&p[1].value), None, "all zero");
        assert!(is_texture_id(p[1].id) && !is_texture_id(p[0].id));
    }

    #[test]
    fn machine_runs_each_zone_once_and_restores() {
        let mut m = FurMachine::new(vec![0, 1], 5_000);
        let mut s = seen(0);
        s.copy_wears = Some(false);
        assert_eq!(m.step(&s), vec![FurAct::SnapOff, FurAct::Wait("copy_not_wearing_item")]);
        s.copy_wears = Some(true);
        assert_eq!(m.step(&s), vec![FurAct::Locate]);
        m.located(true);
        assert_eq!(m.step(&s), vec![FurAct::Write(0)]);
        m.wrote(true, &s);
        s.now_ms = 1_000;
        assert!(m.step(&s).is_empty());
        s.dress = Some(2);
        assert_eq!(m.step(&s), vec![FurAct::Redressed(0)]);
        s.copy_wears = Some(false);
        s.now_ms = 2_000;
        assert!(m.step(&s).is_empty(), "the item off the copy during a hold keeps the candidate (re-dress test)");
        s.now_ms = 5_000;
        assert_eq!(m.step(&s), vec![FurAct::Restore("hold_done")]);
        s.now_ms = 7_000;
        assert!(m.step(&s).is_empty());
        s.copy_wears = Some(true);
        let a = m.step(&s);
        assert_eq!(a, vec![FurAct::Write(1)]);
        m.wrote(true, &s);
        s.now_ms = 20_000;
        assert_eq!(m.step(&s), vec![FurAct::Restore("hold_done")]);
        s.now_ms = 23_000;
        m.step(&s);
        m.step(&s);
        assert!(m.done());
        assert_eq!(m.writes, 2);
    }

    #[test]
    fn machine_stops_and_restores_on_every_gate() {
        for (why, f) in [
            ("player_wears_it", (|s: &mut FurSeen| s.player_wears = Some(true)) as fn(&mut FurSeen)),
            ("player_unreadable", |s: &mut FurSeen| s.player_wears = None),
            ("menu_closed", |s: &mut FurSeen| s.menu_open = false),
            ("copy_gone", |s: &mut FurSeen| s.copy = 0),
            ("unload", |s: &mut FurSeen| s.unloading = true),
            ("copy_is_player", |s: &mut FurSeen| s.copy_is_player = true),
        ] {
            let mut m = FurMachine::new(vec![0], 5_000);
            let mut s = seen(0);
            m.step(&s);
            m.located(true);
            m.step(&s);
            m.wrote(true, &s);
            f(&mut s);
            assert_eq!(m.step(&s), vec![FurAct::Restore(why)], "{why}");
            assert!(m.done());
        }
        // refused before any write: nothing to restore, no write ever
        let mut m = FurMachine::new(vec![0], 5_000);
        let mut s = seen(0);
        s.player_wears = Some(true);
        assert_eq!(m.step(&s), vec![FurAct::Refuse("player_wears_it")]);
        assert!(m.step(&s).is_empty(), "noted once");
        // not allowed after locate: done, no write
        let mut m = FurMachine::new(vec![0], 5_000);
        let s = seen(0);
        m.step(&s);
        m.located(false);
        assert!(m.done());
        assert_eq!(m.writes, 0);
    }
}
