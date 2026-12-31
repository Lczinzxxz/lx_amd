//! Live recolour test (findings/CO-live-recolor.md section 5, owner approval 12-10): the pure part. Config, the file copy
//! of an item's swatch slot and record (data.rpf PSIN, tools/gen_item_assets.py read_swatches), the per-field compare,
//! the signature and needle searches, the copy's worn-slot walk and the state machine that decides when the ONE write
//! may happen and when it must be undone. No I/O here: `dll/src/recolor_test.rs` is the game side.
//! Compiled into the DLL (`#[path]`) and tested on the host by dll/probe-pure.

use crate::probe_logic::{config_value, parse_hex_u32, plausible, Mem, DEF_ITEM, MAX_WORN, META_CHUNKS, META_COUNT, SLOT_SIZE};

/// The owner's Furry Mask (catalog-owner-names.tsv). NOTE: it has no swatch slot in data.rpf's PSIN map (checked 12-10:
/// its id is nowhere in the 0x145710-byte resource), so the write step refuses it; the per-ped dump still runs.
pub const DEFAULT_ITEM: u32 = 0xf253_ef95;
pub const DEFAULT_RGBA: [u8; 4] = [0xff, 0x3f, 0xa0, 0xff];
/// PSIN layout (gen_item_assets.py): records start at 0x50, 0x58 bytes each; map slots are 40 bytes.
pub const REC_BASE: usize = 0x50;
pub const REC_SIZE: usize = 0x58;
pub const SLOT_LEN: usize = 40;
pub const PSIN_SIZE: u32 = 0x14_5710;
/// Seconds after the write before the first look back.
pub const AFTER_MS: u64 = 3_000;
/// Re-dress log lines after the write, at most.
pub const MAX_REDRESS_LOGS: u32 = 5;

/// Which colour is written: the slot's ground colour (+0x08) or one record layer colour (+0x28 + 4*n).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Base,
    L(u8),
}

impl Layer {
    pub fn name(self) -> String {
        match self {
            Layer::Base => "base".into(),
            Layer::L(n) => format!("L{n}"),
        }
    }
    /// `(in_record, offset)`: base = slot +0x08, Ln = record +0x28 + 4n.
    pub fn target(self) -> (bool, usize) {
        match self {
            Layer::Base => (false, 0x08),
            Layer::L(n) => (true, 0x28 + 4 * n as usize),
        }
    }
}

/// The item's slot and record as the file has them. Kept XOR-masked in memory so the DLL's own copy is never a match
/// of the live signature scan; `slot()` / `record()` give the real bytes (callers keep them on the stack).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileCopy {
    /// Offset of the slot in the PSIN resource.
    pub slot_off: u32,
    slot_m: [u8; SLOT_LEN],
    record_m: Option<[u8; REC_SIZE]>,
}

const MASK: u8 = 0x5a;

fn masked<const N: usize>(b: &[u8; N]) -> [u8; N] {
    let mut o = *b;
    o.iter_mut().for_each(|x| *x ^= MASK);
    o
}

impl FileCopy {
    pub fn new(slot_off: u32, slot: [u8; SLOT_LEN], record: Option<[u8; REC_SIZE]>) -> FileCopy {
        FileCopy { slot_off, slot_m: masked(&slot), record_m: record.as_ref().map(masked) }
    }
    pub fn slot(&self) -> [u8; SLOT_LEN] {
        masked(&self.slot_m)
    }
    pub fn record(&self) -> Option<[u8; REC_SIZE]> {
        self.record_m.as_ref().map(masked)
    }
    pub fn item(&self) -> u32 {
        let s = self.slot();
        u32::from_le_bytes([s[0], s[1], s[2], s[3]])
    }
    /// The first 16 bytes (key u64 + colour + pad): the scan signature (CO 5.1a).
    pub fn signature(&self) -> [u8; 16] {
        let s = self.slot();
        let mut o = [0; 16];
        o.copy_from_slice(&s[..16]);
        o
    }
    /// Slot +0x18 as the file has it (`record offset << 20 | 1`, or 0).
    pub fn file_ptr(&self) -> u64 {
        u64_at(&self.slot(), 0x18)
    }
}

fn hex_bytes<const N: usize>(t: &str) -> Option<[u8; N]> {
    let t = t.trim();
    if t.len() != N * 2 || !t.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut o = [0u8; N];
    for (i, b) in o.iter_mut().enumerate() {
        *b = u8::from_str_radix(&t[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(o)
}

/// `slot_off:slot_hex(80):record_hex(176)|-` (the scratch extractor's output, see findings/CO "How to run").
pub fn parse_file_copy(v: &str) -> Option<FileCopy> {
    let mut f = v.split(':');
    let off = parse_hex_u32(f.next()?)?;
    let slot = hex_bytes::<SLOT_LEN>(f.next()?)?;
    let rec = match f.next()?.trim() {
        "-" => None,
        r => Some(hex_bytes::<REC_SIZE>(r)?),
    };
    if f.next().is_some() || off as usize + SLOT_LEN > PSIN_SIZE as usize {
        return None;
    }
    let fc = FileCopy::new(off, slot, rec);
    // slot +0x18 and the record must agree (a record exactly when the pointer is set), and the key's high half is 0
    let ptr = fc.file_ptr();
    if (ptr != 0) != rec.is_some() || u32_at(&slot, 4) != 0 {
        return None;
    }
    if ptr != 0 && (ptr & 0xfffff != 1 || (ptr >> 20) as usize % REC_SIZE != 0) {
        return None;
    }
    Some(fc)
}

/// File copies read from data.rpf PSIN (sha256 bd989aa4...d253) with gen_item_assets.read_swatches on 12-10.
pub const BUILTIN: &[(u32, &str)] = &[
    // Bigness Ski Mask / Navy & Green Tiger Camo, M
    (0xbae1_2188, "fd2f8:8821e1ba00000000302e39ff000000000000000000000000010000ce590000000000000008000000:727ff0d4ace4b85700000000000000000000000000000000000000000000000046da68e2faec9e2ac5af8400857a46006e5a390000000000d8d8d8ff000000000000000048000000000000000000803f0000803f0000803f"),
    // Bigness Ski Mask / Navy & Green Tiger Camo, F
    (0x0f9e_af68, "d8828:68af9e0f00000000302e39ff00000000000000000000000001008008360000000000000008000000:727ff0d4ace4b85700000000000000000000000000000000000000000000000046da68e2faec9e2ac5af8400857a46006e5a3900cccccc00d0cfcfff000000000000000048000000000000000000803f0000803f0000803f"),
    // 1 Hole Ski Mask / Blood Red Skull Stack
    (0xaac3_d157, "135708:57d1c3aa00000000182a49ff00000000000000000000000001000047910000000000000000000000:b352e475d2729a060000000000000000000000000000000000000000000000000000000000000000811917ff00000000000000000000000000000000000000000000000012000000000000000000803f0000803f0000803f"),
];

pub fn builtin_file(item: u32) -> Option<FileCopy> {
    BUILTIN.iter().find(|(i, _)| *i == item).and_then(|(_, v)| parse_file_copy(v))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecolorConfig {
    pub on: bool,
    pub item: u32,
    pub layer: Layer,
    pub rgba: [u8; 4],
    /// None = the item has no slot in the file (or none known): read-only steps only, never a write.
    pub file: Option<FileCopy>,
    /// "builtin", "config" or "none".
    pub file_src: &'static str,
}

impl Default for RecolorConfig {
    fn default() -> Self {
        RecolorConfig { on: false, item: DEFAULT_ITEM, layer: Layer::Base, rgba: DEFAULT_RGBA, file: None, file_src: "none" }
    }
}

impl RecolorConfig {
    /// Keys: recolor_test on|off, recolor_item hex, recolor_layer base|L0..L3, recolor_rgba 8 hex digits,
    /// recolor_file slot_off:slot:record (optional; built-in copies otherwise). Bad values keep the default + warning.
    pub fn parse(text: &str) -> (RecolorConfig, Vec<String>) {
        let mut c = RecolorConfig::default();
        let mut w = Vec::new();
        c.on = config_value(text, "recolor_test").is_some_and(|v| v.eq_ignore_ascii_case("on"));
        if let Some(v) = config_value(text, "recolor_item") {
            match parse_hex_u32(v) {
                Some(x) if x != 0 => c.item = x,
                _ => w.push(format!("recolor_item={v} is not a nonzero hex item id; default kept")),
            }
        }
        if let Some(v) = config_value(text, "recolor_layer") {
            let l = v.to_ascii_lowercase();
            match l.as_str() {
                "base" => c.layer = Layer::Base,
                "l0" | "l1" | "l2" | "l3" => c.layer = Layer::L(l.as_bytes()[1] - b'0'),
                _ => w.push(format!("recolor_layer={v} is not base|L0|L1|L2|L3; default kept")),
            }
        }
        if let Some(v) = config_value(text, "recolor_rgba") {
            match hex_bytes::<4>(v.trim_start_matches("0x")) {
                Some(b) => c.rgba = b,
                None => w.push(format!("recolor_rgba={v} is not 8 hex digits RRGGBBAA; default kept")),
            }
        }
        match config_value(text, "recolor_file") {
            Some(v) => match parse_file_copy(v) {
                Some(f) if f.item() == c.item => {
                    c.file = Some(f);
                    c.file_src = "config";
                }
                Some(_) => w.push("recolor_file is for another item than recolor_item; ignored".into()),
                None => w.push("recolor_file is not slot_off:slot(80 hex):record(176 hex)|-; ignored".into()),
            },
            None => {
                c.file = builtin_file(c.item);
                if c.file.is_some() {
                    c.file_src = "builtin";
                }
            }
        }
        if let (Layer::L(_), Some(f)) = (c.layer, c.file.as_ref()) {
            if f.record().is_none() {
                w.push(format!("recolor_layer={} needs a swatch record; this item has none (no write)", c.layer.name()));
            }
        }
        (c, w)
    }
}

// ------------------------------------------------------------------------------------------------ compare

pub fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

pub fn u64_at(b: &[u8], o: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[o..o + 8]);
    u64::from_le_bytes(a)
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub name: &'static str,
    pub live: String,
    pub file: String,
    pub ok: bool,
}

const SLOT_FIELDS: &[(&str, usize, usize)] = &[("key", 0, 8), ("colour", 8, 4), ("pad0c", 0x0c, 4), ("icon", 0x10, 8), ("ptr", 0x18, 8), ("w20", 0x20, 4), ("w24", 0x24, 4)];
const REC_FIELDS: &[(&str, usize, usize)] = &[
    ("L0_hash", 0, 8),
    ("L1_hash", 8, 8),
    ("L2_hash", 0x10, 8),
    ("L3_hash", 0x18, 8),
    ("decal_hash", 0x20, 8),
    ("L0_rgba", 0x28, 4),
    ("L1_rgba", 0x2c, 4),
    ("L2_rgba", 0x30, 4),
    ("L3_rgba", 0x34, 4),
    ("C0_rgba", 0x38, 4),
    ("C1_rgba", 0x3c, 4),
    ("C2_rgba", 0x40, 4),
    ("flags", 0x44, 4),
    ("tail", 0x48, 0x10),
];

fn fields(spec: &[(&'static str, usize, usize)], live: &[u8], file: &[u8]) -> Vec<Field> {
    spec.iter()
        .map(|(n, o, l)| Field { name: n, live: hex(&live[*o..o + l]), file: hex(&file[*o..o + l]), ok: live[*o..o + l] == file[*o..o + l] })
        .collect()
}

pub fn check_slot(live: &[u8; SLOT_LEN], file: &FileCopy) -> Vec<Field> {
    fields(SLOT_FIELDS, live, &file.slot())
}

pub fn check_record(live: &[u8; REC_SIZE], file: &[u8; REC_SIZE]) -> Vec<Field> {
    fields(REC_FIELDS, live, file)
}

fn field_ok(f: &[Field], name: &str) -> bool {
    f.iter().any(|x| x.name == name && x.ok)
}

/// The record's address from the live slot +0x18: the file's `offset << 20 | 1` form (relative to the live resource
/// start = slot - slot_off) or an absolute pointer. `(address, form)`.
pub fn record_addr(slot_addr: usize, live_ptr: u64, file: &FileCopy) -> Option<(usize, &'static str)> {
    let fp = file.file_ptr();
    if fp == 0 {
        return None;
    }
    if live_ptr == fp {
        let base = slot_addr.checked_sub(file.slot_off as usize)?;
        return Some((base + REC_BASE + (fp >> 20) as usize, "file_offset"));
    }
    plausible(live_ptr).map(|a| (a, "absolute"))
}

/// Whether the write may go ahead: the fields that identify the item and the colour being replaced match the file.
/// Returns the reason when not.
pub fn write_allowed(layer: Layer, slot: &[Field], rec: Option<&[Field]>) -> Result<(), &'static str> {
    if !field_ok(slot, "key") {
        return Err("slot_key_mismatch");
    }
    match layer {
        Layer::Base => field_ok(slot, "colour").then_some(()).ok_or("slot_colour_mismatch"),
        Layer::L(n) => {
            let rec = rec.ok_or("no_record")?;
            for h in ["L0_hash", "L1_hash", "L2_hash", "L3_hash", "decal_hash"] {
                if !field_ok(rec, h) {
                    return Err("record_hash_mismatch");
                }
            }
            let name = ["L0_rgba", "L1_rgba", "L2_rgba", "L3_rgba"][n as usize & 3];
            field_ok(rec, name).then_some(()).ok_or("record_colour_mismatch")
        }
    }
}

// ------------------------------------------------------------------------------------------------ searches

/// Positions (absolute addresses) of `sig` in `hay` (read from `hay_addr`), 8-byte aligned positions only (map slots
/// are 8-aligned in the file layout).
pub fn scan_chunk(hay: &[u8], hay_addr: usize, sig: &[u8; 16], out: &mut Vec<usize>, max: usize) {
    if hay.len() < 16 {
        return;
    }
    let first = u64_at(sig, 0);
    let mut i = (8 - hay_addr % 8) % 8;
    while i + 16 <= hay.len() {
        if u64_at(hay, i) == first && hay[i + 8..i + 16] == sig[8..] {
            if out.len() >= max {
                return;
            }
            out.push(hay_addr + i);
        }
        i += 8;
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Needle {
    /// An address (u64) the block may point at.
    Ptr(&'static str, u64),
    /// Colour bytes as stored (RGBA).
    Rgba(&'static str, [u8; 4]),
    /// r, g, b as three f32 (value/255, or linear), tolerance.
    Rgb(&'static str, [f32; 3]),
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Needles for one colour: the bytes (unless 0 or ffffffff) and the floats (unless near black: too common).
pub fn colour_needles(tag_bytes: &'static str, tag_f: &'static str, tag_lin: &'static str, rgba: [u8; 4], out: &mut Vec<Needle>) {
    if rgba != [0; 4] && rgba != [0xff; 4] {
        out.push(Needle::Rgba(tag_bytes, rgba));
    }
    if rgba[..3].iter().any(|c| *c >= 8) {
        let f = [rgba[0] as f32 / 255.0, rgba[1] as f32 / 255.0, rgba[2] as f32 / 255.0];
        out.push(Needle::Rgb(tag_f, f));
        out.push(Needle::Rgb(tag_lin, [srgb_to_linear(f[0]), srgb_to_linear(f[1]), srgb_to_linear(f[2])]));
    }
}

const RGB_TOL: f32 = 0.002;

/// `(offset, needle tag)` of every needle in `block` (pointers at 8-aligned offsets, colours at 4-aligned), capped.
pub fn find_needles(block: &[u8], needles: &[Needle], max: usize) -> Vec<(usize, &'static str)> {
    let mut out = Vec::new();
    let mut o = 0;
    while o + 4 <= block.len() {
        for n in needles {
            let hit = match n {
                Needle::Ptr(_, v) => o % 8 == 0 && o + 8 <= block.len() && u64_at(block, o) == *v && *v != 0,
                Needle::Rgba(_, b) => block[o..o + 4] == b[..],
                Needle::Rgb(_, f) => {
                    o + 12 <= block.len()
                        && (0..3).all(|k| {
                            let x = f32::from_le_bytes([block[o + 4 * k], block[o + 4 * k + 1], block[o + 4 * k + 2], block[o + 4 * k + 3]]);
                            (x - f[k]).abs() <= RGB_TOL
                        })
                }
            };
            if hit {
                let tag = match n {
                    Needle::Ptr(t, _) | Needle::Rgba(t, _) | Needle::Rgb(t, _) => *t,
                };
                out.push((o, tag));
                if out.len() >= max {
                    return out;
                }
            }
        }
        o += 4;
    }
    out
}

// ------------------------------------------------------------------------------------------------ worn slot

/// The address and 0x28 bytes of the first worn slot (MetaPed component list of `meta`) whose def+0x50 is `item`.
/// Same walk as probe_logic::read_worn. `Ok(None)` = not worn.
pub fn worn_slot_of(m: &dyn Mem, meta: usize, item: u32) -> Result<Option<(usize, [u8; SLOT_SIZE])>, &'static str> {
    let count = m.u32(meta + META_COUNT).ok_or("worn_count_unreadable")?;
    if count > MAX_WORN {
        return Err("worn_count_implausible");
    }
    for i in 0..count as usize {
        let Some(chunk) = m.u64(meta + META_CHUNKS + (i / 3) * 8).and_then(plausible) else { continue };
        let slot = chunk + (i % 3) * SLOT_SIZE;
        let Some(def) = m.u64(slot).and_then(plausible) else { continue };
        if m.u32(def + DEF_ITEM) == Some(item) {
            let mut b = [0u8; SLOT_SIZE];
            if !m.bytes(slot, &mut b) {
                return Err("slot_unreadable");
            }
            return Ok(Some((slot, b)));
        }
    }
    Ok(None)
}

/// A value that changes when the item's worn slot is rebuilt (new slot address or new per-ped pointers): FNV-1a.
pub fn dress_sig(slot_addr: usize, bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in (slot_addr as u64).to_le_bytes().iter().chain(bytes) {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

// ------------------------------------------------------------------------------------------------ machine

/// What the game side read this tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    pub now_ms: u64,
    pub menu_open: bool,
    /// preview_copy::COPY_PED (0 = none).
    pub copy: usize,
    pub copy_is_player: bool,
    /// The copy's worn list holds the item (None = unreadable).
    pub copy_wears: Option<bool>,
    /// The player's worn list holds the item (None = unreadable: treated as "may be").
    pub player_wears: Option<bool>,
    /// dress_sig of the copy's worn slot of the item.
    pub dress: Option<u64>,
    pub unloading: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// Log `recolor_refused why=...` (each reason once while it lasts).
    Refuse(&'static str),
    /// Log `recolor_wait why=...` (each reason once while it lasts).
    Wait(&'static str),
    /// Step 1 (read-only): find the slot/record, compare, dump the copy's blocks; answer with `located`.
    Locate,
    /// Step 2: the one write; answer with `wrote`.
    Write,
    /// 3 s after the write: read back and dump again.
    After,
    /// The copy's slot of the item was rebuilt since the write: read back and dump again.
    Redressed,
    /// Put the saved bytes back (then the machine is done).
    Restore(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Waiting,
    /// Located and allowed: the write goes when the gates hold.
    Ready,
    Written { copy: usize, at_ms: u64, after_done: bool, dress: Option<u64>, redress_logs: u32 },
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Machine {
    pub phase: Phase,
    /// Writes made this session (0 or 1).
    pub writes: u32,
    pub located_once: bool,
    last_note: Option<&'static str>,
}

impl Default for Machine {
    fn default() -> Self {
        Machine { phase: Phase::Waiting, writes: 0, located_once: false, last_note: None }
    }
}

impl Machine {
    pub fn done(&self) -> bool {
        self.phase == Phase::Done
    }

    /// The gate before any step: refusal (player), else waiting reason, else None (go).
    fn gate(s: &Seen) -> Result<(), Act> {
        if s.player_wears == Some(true) {
            return Err(Act::Refuse("player_wears_it"));
        }
        if s.player_wears.is_none() {
            return Err(Act::Refuse("player_unreadable"));
        }
        if s.copy_is_player {
            return Err(Act::Refuse("copy_is_player"));
        }
        if !s.menu_open {
            return Err(Act::Wait("menu_closed"));
        }
        if s.copy == 0 {
            return Err(Act::Wait("no_copy"));
        }
        match s.copy_wears {
            Some(true) => Ok(()),
            Some(false) => Err(Act::Wait("copy_not_wearing_item")),
            None => Err(Act::Wait("copy_unreadable")),
        }
    }

    fn note(&mut self, a: Act, out: &mut Vec<Act>) {
        let why = match a {
            Act::Refuse(w) | Act::Wait(w) => w,
            _ => return,
        };
        if self.last_note != Some(why) {
            self.last_note = Some(why);
            out.push(a);
        }
    }

    pub fn step(&mut self, s: &Seen) -> Vec<Act> {
        let mut out = Vec::new();
        match self.phase {
            Phase::Done => {}
            Phase::Written { copy, at_ms, after_done, dress, redress_logs } => {
                let why = if s.unloading {
                    Some("unload")
                } else if s.player_wears != Some(false) {
                    Some(if s.player_wears.is_none() { "player_unreadable" } else { "player_wears_it" })
                } else if s.copy_is_player {
                    Some("copy_is_player")
                } else if !s.menu_open {
                    Some("menu_closed")
                } else if s.copy == 0 || s.copy != copy {
                    Some("copy_gone")
                } else if s.copy_wears != Some(true) {
                    Some(if s.copy_wears.is_none() { "copy_unreadable" } else { "item_off" })
                } else {
                    None
                };
                if let Some(w) = why {
                    out.push(Act::Restore(w));
                    self.phase = Phase::Done;
                    return out;
                }
                let mut after_done = after_done;
                if !after_done && s.now_ms >= at_ms + AFTER_MS {
                    after_done = true;
                    out.push(Act::After);
                }
                let mut dress_now = dress;
                let mut logs = redress_logs;
                if s.dress.is_some() && s.dress != dress {
                    dress_now = s.dress;
                    if logs < MAX_REDRESS_LOGS {
                        logs += 1;
                        out.push(Act::Redressed);
                    }
                }
                self.phase = Phase::Written { copy, at_ms, after_done, dress: dress_now, redress_logs: logs };
            }
            Phase::Waiting | Phase::Ready => {
                if s.unloading {
                    self.phase = Phase::Done;
                    return out;
                }
                if let Err(a) = Self::gate(s) {
                    self.note(a, &mut out);
                    return out;
                }
                self.last_note = None;
                if self.phase == Phase::Waiting {
                    if !self.located_once {
                        self.located_once = true;
                        out.push(Act::Locate);
                    }
                } else if self.writes == 0 {
                    out.push(Act::Write);
                }
            }
        }
        out
    }

    /// The answer to `Locate`: `allowed` = matched, writable and the config asks for a write. Not allowed: done
    /// (read-only result only).
    pub fn located(&mut self, allowed: bool) {
        if self.phase == Phase::Waiting {
            self.phase = if allowed { Phase::Ready } else { Phase::Done };
        }
    }

    /// The answer to `Write`. `ok` = the 4 bytes were written and read back as written. Anything else: done; the
    /// caller restores whatever it changed (a fault = stop, restore, log).
    pub fn wrote(&mut self, ok: bool, s: &Seen) -> Vec<Act> {
        if self.phase != Phase::Ready || self.writes != 0 {
            return Vec::new();
        }
        self.writes = 1;
        if ok {
            self.phase = Phase::Written { copy: s.copy, at_ms: s.now_ms, after_done: false, dress: s.dress, redress_logs: 0 };
            Vec::new()
        } else {
            self.phase = Phase::Done;
            vec![Act::Restore("write_failed")]
        }
    }

    /// A fault in any game-side step: stop; restore when a write is in place.
    pub fn fault(&mut self) -> Vec<Act> {
        let was = self.phase;
        self.phase = Phase::Done;
        match was {
            Phase::Written { .. } => vec![Act::Restore("fault")],
            _ => Vec::new(),
        }
    }
}

// ------------------------------------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    fn ok_seen(now: u64) -> Seen {
        Seen { now_ms: now, menu_open: true, copy: 0x1000_0000, copy_is_player: false, copy_wears: Some(true), player_wears: Some(false), dress: Some(7), unloading: false }
    }

    fn written(m: &mut Machine) {
        assert_eq!(m.step(&ok_seen(0)), vec![Act::Locate]);
        m.located(true);
        assert_eq!(m.step(&ok_seen(100)), vec![Act::Write]);
        assert!(m.wrote(true, &ok_seen(100)).is_empty());
        assert!(matches!(m.phase, Phase::Written { .. }));
    }

    #[test]
    fn config_defaults_and_keys() {
        let (c, w) = RecolorConfig::parse("");
        assert!(w.is_empty());
        assert!(!c.on);
        assert_eq!((c.item, c.layer, c.rgba), (0xf253_ef95, Layer::Base, [0xff, 0x3f, 0xa0, 0xff]));
        assert_eq!(c.file, None, "the Furry Mask has no slot in the file");
        let (c, w) = RecolorConfig::parse("recolor_test = on\nrecolor_item = BAE12188\nrecolor_layer = L2\nrecolor_rgba = 00ff00ff\n");
        assert!(w.is_empty(), "{w:?}");
        assert!(c.on);
        assert_eq!((c.item, c.layer, c.rgba, c.file_src), (0xbae1_2188, Layer::L(2), [0, 0xff, 0, 0xff], "builtin"));
        assert_eq!(c.file.as_ref().unwrap().item(), 0xbae1_2188);
        let (c, w) = RecolorConfig::parse("recolor_item = zz\nrecolor_layer = L4\nrecolor_rgba = 123\nrecolor_file = 1:2:3\n");
        assert_eq!(w.len(), 4, "{w:?}");
        assert_eq!(c, RecolorConfig::default());
    }

    #[test]
    fn builtins_parse_and_are_consistent() {
        for (item, _) in BUILTIN {
            let f = builtin_file(*item).expect("parses");
            assert_eq!(f.item(), *item);
            let rec = f.record().expect("record");
            // the file's own pointer: record offset << 20 | 1
            assert_eq!(f.file_ptr() & 0xfffff, 1);
            assert_eq!(rec.len(), REC_SIZE);
        }
        let f = builtin_file(0xbae1_2188).unwrap();
        assert_eq!(hex(&f.signature()), "8821e1ba00000000302e39ff00000000");
        assert_eq!(f.file_ptr() >> 20, 0x59ce0, "record at PSIN 0x59d30 = 0x50 + 0x59ce0");
        // masked in memory: the raw signature is not in the struct's bytes
        let raw = format!("{:?}", f.slot_m);
        assert!(!f.slot_m.starts_with(&f.signature()[..8]), "{raw}");
    }

    #[test]
    fn compare_and_write_gate() {
        let f = builtin_file(0xbae1_2188).unwrap();
        let slot = f.slot();
        let rec = f.record().unwrap();
        let s = check_slot(&slot, &f);
        assert!(s.iter().all(|x| x.ok));
        let r = check_record(&rec, &rec);
        assert_eq!(write_allowed(Layer::Base, &s, None), Ok(()));
        assert_eq!(write_allowed(Layer::L(0), &s, Some(&r)), Ok(()));
        assert_eq!(write_allowed(Layer::L(0), &s, None), Err("no_record"));
        let mut live = slot;
        live[8] ^= 1;
        let s2 = check_slot(&live, &f);
        assert_eq!(write_allowed(Layer::Base, &s2, None), Err("slot_colour_mismatch"));
        assert_eq!(s2.iter().filter(|x| !x.ok).map(|x| x.name).collect::<Vec<_>>(), vec!["colour"]);
        let mut lrec = rec;
        lrec[0x21] ^= 1;
        assert_eq!(write_allowed(Layer::L(1), &s, Some(&check_record(&lrec, &rec))), Err("record_hash_mismatch"));
        let mut lrec = rec;
        lrec[0x2c] ^= 1;
        assert_eq!(write_allowed(Layer::L(1), &s, Some(&check_record(&lrec, &rec))), Err("record_colour_mismatch"));
        assert_eq!(write_allowed(Layer::L(0), &s, Some(&check_record(&lrec, &rec))), Ok(()));
    }

    #[test]
    fn record_address_forms() {
        let f = builtin_file(0xbae1_2188).unwrap();
        let slot_addr = 0x2_0000_0000 + 0xfd2f8;
        assert_eq!(record_addr(slot_addr, f.file_ptr(), &f), Some((0x2_0000_0000 + 0x59d30, "file_offset")));
        assert_eq!(record_addr(slot_addr, 0x3_0000_0040, &f), Some((0x3_0000_0040, "absolute")));
        assert_eq!(record_addr(slot_addr, 5, &f), None);
    }

    #[test]
    fn scan_finds_aligned_signature_only() {
        let f = builtin_file(0xbae1_2188).unwrap();
        let sig = f.signature();
        let mut hay = vec![0u8; 256];
        hay[64..80].copy_from_slice(&sig);
        hay[133..149].copy_from_slice(&sig); // unaligned: ignored
        let mut out = Vec::new();
        scan_chunk(&hay, 0x1000, &sig, &mut out, 16);
        assert_eq!(out, vec![0x1040]);
        // a chunk starting off alignment still checks absolute 8-aligned positions
        out.clear();
        scan_chunk(&hay[4..], 0x1004, &sig, &mut out, 16);
        assert_eq!(out, vec![0x1040]);
    }

    #[test]
    fn needles_find_pointers_bytes_and_floats() {
        let mut n = vec![Needle::Ptr("record_ptr", 0x7ff0_1234_5670)];
        colour_needles("rgba", "rgb_f32", "rgb_lin", [0x30, 0x2e, 0x39, 0xff], &mut n);
        let mut b = vec![0u8; 64];
        b[8..16].copy_from_slice(&0x7ff0_1234_5670u64.to_le_bytes());
        b[20..24].copy_from_slice(&[0x30, 0x2e, 0x39, 0xff]);
        for (k, c) in [0x30u8, 0x2e, 0x39].iter().enumerate() {
            b[32 + 4 * k..36 + 4 * k].copy_from_slice(&(*c as f32 / 255.0).to_le_bytes());
        }
        assert_eq!(find_needles(&b, &n, 10), vec![(8, "record_ptr"), (20, "rgba"), (32, "rgb_f32")]);
        // black is not searched as floats (too common), 0 not as bytes
        let mut n = Vec::new();
        colour_needles("rgba", "f", "l", [0, 0, 0, 0], &mut n);
        assert!(n.is_empty());
    }

    struct Fake(Vec<(usize, Vec<u8>)>);
    impl Mem for Fake {
        fn bytes(&self, a: usize, out: &mut [u8]) -> bool {
            for (at, d) in &self.0 {
                if a >= *at && a + out.len() <= at + d.len() {
                    out.copy_from_slice(&d[a - at..a - at + out.len()]);
                    return true;
                }
            }
            false
        }
    }

    #[test]
    fn worn_slot_walk() {
        let meta = 0x10_0000;
        let chunk = 0x20_0000;
        let mut mb = vec![0u8; 0x200];
        mb[META_COUNT..META_COUNT + 4].copy_from_slice(&2u32.to_le_bytes());
        mb[META_CHUNKS..META_CHUNKS + 8].copy_from_slice(&(chunk as u64).to_le_bytes());
        let mut cb = vec![0u8; 0x78];
        cb[0..8].copy_from_slice(&0x30_0000u64.to_le_bytes());
        cb[0x28..0x30].copy_from_slice(&0x30_0100u64.to_le_bytes());
        cb[0x30] = 0xaa;
        let mut db = vec![0u8; 0x200];
        db[DEF_ITEM..DEF_ITEM + 4].copy_from_slice(&1u32.to_le_bytes());
        db[0x100 + DEF_ITEM..0x100 + DEF_ITEM + 4].copy_from_slice(&0xf253_ef95u32.to_le_bytes());
        let m = Fake(vec![(meta, mb), (chunk, cb), (0x30_0000, db)]);
        let (at, b) = worn_slot_of(&m, meta, 0xf253_ef95).unwrap().unwrap();
        assert_eq!((at, b[8]), (chunk + 0x28, 0xaa));
        assert_eq!(worn_slot_of(&m, meta, 2).unwrap(), None);
        assert_ne!(dress_sig(at, &b), dress_sig(at + 0x28, &b));
    }

    #[test]
    fn refuses_while_the_player_wears_it() {
        let mut m = Machine::default();
        let mut s = ok_seen(0);
        s.player_wears = Some(true);
        assert_eq!(m.step(&s), vec![Act::Refuse("player_wears_it")]);
        assert!(m.step(&s).is_empty(), "logged once");
        s.player_wears = None;
        assert_eq!(m.step(&s), vec![Act::Refuse("player_unreadable")]);
        let mut s2 = ok_seen(0);
        s2.copy_is_player = true;
        assert_eq!(m.step(&s2), vec![Act::Refuse("copy_is_player")]);
        assert!(!m.located_once && m.writes == 0, "nothing read or written");
        // ready, then the player puts it on: no write
        let mut m = Machine::default();
        assert_eq!(m.step(&ok_seen(0)), vec![Act::Locate]);
        m.located(true);
        let mut s = ok_seen(10);
        s.player_wears = Some(true);
        assert_eq!(m.step(&s), vec![Act::Refuse("player_wears_it")]);
        assert_eq!(m.writes, 0);
    }

    #[test]
    fn waits_for_the_copy_wearing_it() {
        let mut m = Machine::default();
        let mut s = ok_seen(0);
        s.menu_open = false;
        assert_eq!(m.step(&s), vec![Act::Wait("menu_closed")]);
        s.menu_open = true;
        s.copy = 0;
        assert_eq!(m.step(&s), vec![Act::Wait("no_copy")]);
        s.copy = 0x1000_0000;
        s.copy_wears = Some(false);
        assert_eq!(m.step(&s), vec![Act::Wait("copy_not_wearing_item")]);
        assert_eq!(m.step(&ok_seen(1)), vec![Act::Locate]);
    }

    #[test]
    fn one_locate_one_write() {
        let mut m = Machine::default();
        written(&mut m);
        assert_eq!(m.writes, 1);
        // no second write ever: Written ignores Write, Done ignores everything
        assert!(m.wrote(true, &ok_seen(200)).is_empty());
        assert_eq!(m.writes, 1);
        let mut s = ok_seen(300);
        s.menu_open = false;
        assert_eq!(m.step(&s), vec![Act::Restore("menu_closed")]);
        for t in 0..5 {
            assert!(m.step(&ok_seen(400 + t)).is_empty(), "done for the session");
        }
        assert_eq!(m.writes, 1);
        // a refused locate: read-only, done
        let mut m = Machine::default();
        assert_eq!(m.step(&ok_seen(0)), vec![Act::Locate]);
        m.located(false);
        assert!(m.step(&ok_seen(1)).is_empty());
        assert_eq!(m.writes, 0);
    }

    #[test]
    fn after_three_seconds_and_redress() {
        let mut m = Machine::default();
        written(&mut m);
        assert!(m.step(&ok_seen(3_000)).is_empty());
        assert_eq!(m.step(&ok_seen(3_100)), vec![Act::After]);
        assert!(m.step(&ok_seen(3_200)).is_empty());
        let mut s = ok_seen(4_000);
        s.dress = Some(8);
        assert_eq!(m.step(&s), vec![Act::Redressed]);
        assert!(m.step(&s).is_empty());
        for d in 9..20 {
            s.dress = Some(d);
            m.step(&s);
        }
        if let Phase::Written { redress_logs, .. } = m.phase {
            assert_eq!(redress_logs, MAX_REDRESS_LOGS);
        } else {
            panic!("still written");
        }
    }

    #[test]
    fn restores_on_every_exit_path() {
        let cases: Vec<(&str, Box<dyn Fn(&mut Seen)>)> = vec![
            ("unload", Box::new(|s| s.unloading = true)),
            ("player_wears_it", Box::new(|s| s.player_wears = Some(true))),
            ("player_unreadable", Box::new(|s| s.player_wears = None)),
            ("copy_is_player", Box::new(|s| s.copy_is_player = true)),
            ("menu_closed", Box::new(|s| s.menu_open = false)),
            ("copy_gone", Box::new(|s| s.copy = 0)),
            ("copy_gone", Box::new(|s| s.copy = 0x2000_0000)),
            ("item_off", Box::new(|s| s.copy_wears = Some(false))),
            ("copy_unreadable", Box::new(|s| s.copy_wears = None)),
        ];
        for (why, f) in cases {
            let mut m = Machine::default();
            written(&mut m);
            let mut s = ok_seen(500);
            f(&mut s);
            assert_eq!(m.step(&s), vec![Act::Restore(why)], "{why}");
            assert!(m.done());
            assert!(m.step(&ok_seen(600)).is_empty(), "{why}: no write after restore");
        }
        // fault while written: restore; fault before: nothing to restore
        let mut m = Machine::default();
        written(&mut m);
        assert_eq!(m.fault(), vec![Act::Restore("fault")]);
        assert!(m.done());
        let mut m = Machine::default();
        assert!(m.fault().is_empty());
        // a failed write: restore whatever changed, done
        let mut m = Machine::default();
        m.step(&ok_seen(0));
        m.located(true);
        assert_eq!(m.step(&ok_seen(1)), vec![Act::Write]);
        assert_eq!(m.wrote(false, &ok_seen(1)), vec![Act::Restore("write_failed")]);
        assert!(m.done());
        // unload before any write: done, nothing to restore
        let mut m = Machine::default();
        let mut s = ok_seen(0);
        s.unloading = true;
        assert!(m.step(&s).is_empty());
        assert!(m.done());
    }
}
