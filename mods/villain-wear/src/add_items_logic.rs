//! Add items, the pure part (findings/DN-adding-items.md, build notes findings/DP-add-items-build.md). Config, the
//! file values of the records involved (packs.rpf metaped, PSIN section 2), the record / element / table header
//! decoders, the checks of live memory against the file, the twin plans, the readback checks and the card ->
//! variation rule. No I/O here: `dll/src/add_items.rs` is the game side. Host-tested by dll/probe-pure.
//!
//! Owner target (12-11): ONE card per hairstyle for either body. An fr1 item gets an mr1 "twin" (and an mr1 item an
//! fr1 one, fur pieces later), and the dress paths pick it by the target's body (`apply_twins`): Lucia keeps the
//! item's own default, Jason / male models get the twin. First proof: Beachy Waves 935c3e48 (fr1) gains an mr1
//! variation (var `VAR_MR1`) that is a copy of the live default element of 840d4b5a "Long Wavy Ear Tuck"
//! (hairlob_mr1_032, an existing mr1 hair drawable).
//! - `Method::Element` (preferred, for a record that owns no elements, as Beachy): the game allocates one element
//!   (0x4D9C140) and copy-constructs it from our source (0x14544A0E0), then the record's cap / count / array pointer
//!   are set (pointer first, count last). Variation lookups walk the parent chain per var (0x3E47940), so the default
//!   and the hat var still resolve through Beachy's base 7ad2ae8e.
//! - `Method::ChildItem` (fallback, for a record with its own elements): a new hidden child item, id in our range,
//!   parent = the item, through the game's Reserve 0x26A9E0 + Add 0x3E4A090; the card stays one, the dress layer
//!   swaps the id for that body.
//!
//! In-memory element layout (0xb8 bytes), PROVEN by disassembly 12-11 (copy constructor 0x14544A0E0 and 0x140A02000):
//! +0x00 u32 var (8 bytes copied raw), +0x08 a 0x38-byte block whose first 0x20 bytes are 4 x u64 (drawable murmur,
//! colour texture, normal texture, h4c: INFERRED from the file order; the dump compares them with the file values),
//! +0x28 u8 (file +0x54, 01), +0x30 list; +0x40 u32; +0x48/+0x4c/+0x50 list; +0x58 u8; +0x60 list of 0x24-byte items
//! (u16 count +0x68); +0x70 u8; +0x78 list; +0x88 u8; +0x90 list (u16 count +0x98); +0xa0 u8; +0xa8 list. Every list
//! is deep-copied by the game's copy constructors, so a source that points at the donor's own lists is only read.
//! File layout (tools/meshrender/gamedata.py): the same var at file +0x2c, drawable at +0x34 (the file is packed;
//! the pointers after +0x28 do not map 1:1, the loader converts).

use crate::probe_logic::config_value;

pub const KEY: &str = "add_items";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Off,
    /// Read-only: log the live records and elements and compare them with the file.
    Dump,
    /// The dump, then (only if every check passes) the one add.
    On,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Dump => "dump",
            Mode::On => "on",
        }
    }
}

/// `add_items = off|dump|on` (default off; anything else is off, with a warning).
pub fn parse_mode(cfg_text: &str) -> (Mode, Option<String>) {
    match config_value(cfg_text, KEY).map(|v| v.to_ascii_lowercase()) {
        None => (Mode::Off, None),
        Some(v) => match v.as_str() {
            "off" | "" => (Mode::Off, None),
            "dump" => (Mode::Dump, None),
            "on" => (Mode::On, None),
            _ => (Mode::Off, Some(format!("{KEY} = {v}: not off|dump|on; off"))),
        },
    }
}

// ------------------------------------------------------------------------------------------------ ids and data

/// Our added ids: 0xFFFB0001..=0xFFFB00FF. Checked 12-11: no aligned u32 of the whole metaped PSIN
/// (~/.cache/vw-render/metaped.bin, 9.3 MB) lies in 0xFFFB0000..=0xFFFB00FF (the only aligned 0xFFFBxxxx values are
/// 0xFFFB75BB and 0xFFFBBFDB, outside it), none of the 17,676 ids in catalog-*.tsv / villain-wear-*.tsv either. Live,
/// the game's own lookup must also answer "absent" before the add (pack tables merged at load included).
pub const ADDED_FIRST: u32 = 0xFFFB_0001;
pub const ADDED_LAST: u32 = 0xFFFB_00FF;
/// The first child id (the fallback of the first twin).
pub const NEW_ID: u32 = 0xFFFB_0001;

pub fn is_added(id: u32) -> bool {
    (ADDED_FIRST..=ADDED_LAST).contains(&id)
}

pub const BEACHY: u32 = 0x935c_3e48;
pub const BEACHY_PARENT: u32 = 0x7ad2_ae8e;
/// 840d4b5a "Long Wavy Ear Tuck" / "Long Hairstyle #32", hairlob_mr1_032.
pub const DONOR: u32 = 0x840d_4b5a;
/// 8f8bf2f1 "Work Gloves #07": the shipping record that mixes fr1 and mr1 elements.
pub const MIXED: u32 = 0x8f8b_f2f1;
pub const DEFAULT_VAR: u32 = 0x44E2_1C90;
/// The hat-hair var (hidden poly).
pub const HAT_VAR: u32 = 0x612d_31ea;
/// Items type: every human item sits in type 0 (DN s1.4, PROVEN live).
pub const ITEM_TYPE: u8 = 0;

pub const REC: usize = 0x58;
pub const ELEM: usize = 0xb8;
/// Most elements read per record.
pub const MAX_ELEMS: u32 = 16;
pub const TABLE: usize = 0x30;

/// Game routines (RVAs in game_scarlett_master.exe 1.0.2.1, first 16 bytes from the exe 12-11).
pub const RVA_RESERVE: usize = 0x0026_A9E0; // (u8 type, u64 n): takes lock 0x1498D4618, grows only when cap - count < n
pub const BYTES_RESERVE: [u8; 16] = [0x56, 0x53, 0x48, 0x83, 0xec, 0x28, 0x89, 0xcb, 0x48, 0x8d, 0x0d, 0x29, 0x9c, 0x66, 0x09, 0x48];
pub const RVA_ADD: usize = 0x03E4_A090; // (u8 type, const record*): takes the lock, index insert + deep copy, no capacity check
pub const BYTES_ADD: [u8; 16] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x68];
pub const RVA_LOOKUP: usize = 0x0006_5FB0; // (u8 type, u32 item) -> record* or 0
pub const BYTES_LOOKUP: [u8; 16] = [0x0f, 0xb6, 0xc1, 0x48, 0x8d, 0x0c, 0x40, 0xc1, 0xe1, 0x04, 0x48, 0x03, 0x0d, 0xff, 0x06, 0xaf];
pub const RVA_HAS_VAR: usize = 0x03E4_7940; // (u8 type, u32 item, u32 var) -> bool, per-var parent walk
pub const BYTES_HAS_VAR: [u8; 16] = [0x56, 0x53, 0x48, 0x83, 0xec, 0x28, 0x44, 0x89, 0xc6, 0x89, 0xcb, 0xe8, 0x60, 0xe6, 0x21, 0xfc];
pub const RVA_ALLOC: usize = 0x04D9_C140; // (u32 align, u64 size) -> memory of the game's allocator
pub const BYTES_ALLOC: [u8; 16] = [0x48, 0x89, 0xc8, 0x48, 0x89, 0xd1, 0x48, 0x89, 0xc2, 0xe9, 0x12, 0x00, 0x00, 0x00, 0xcc, 0xcc];
pub const RVA_ELEM_COPY: usize = 0x0544_A0E0; // (dst element*, const src element*): the element copy constructor
pub const BYTES_ELEM_COPY: [u8; 16] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x28, 0x48, 0x8b, 0x02];
/// The item tables' lock (Reserve and Add take it themselves; we take it only around our own reads).
pub const RVA_ITEM_LOCK: usize = 0x098D_4618;

/// An element's file values (var, then the 4 u64 after it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileElem {
    pub var: u32,
    pub drawable: u64,
    pub colour: u64,
    pub normal: u64,
    pub h4c: u64,
}

const fn nib(c: u8) -> u8 {
    match c {
        b'0'..=b'9' => c - b'0',
        b'a'..=b'f' => c - b'a' + 10,
        _ => panic!("bad hex"),
    }
}

const fn hex58(s: &str) -> [u8; REC] {
    let b = s.as_bytes();
    assert!(b.len() == REC * 2);
    let mut out = [0u8; REC];
    let mut i = 0;
    while i < REC {
        out[i] = nib(b[2 * i]) << 4 | nib(b[2 * i + 1]);
        i += 1;
    }
    out
}

// Generated 12-11 from ~/.cache/vw-render/metaped.bin (= packs.rpf 143652..143801), scratch dp/gen.py.
/// packs.rpf metaped record 935c3e48 (file bytes, pointers still file-encoded).
pub const FILE_REC_BEACHY: [u8; REC] = hex58("483e5c938eaed27a00000000000000000000000000000000ae034b8600000000ffffff000000000001000000000000001300001ae20000000400040000000000010000000000000000000000000000000000000000000000");
pub const FILE_ELEMS_BEACHY: &[FileElem] = &[];
/// packs.rpf metaped record 7ad2ae8e.
pub const FILE_REC_BEACHY_PARENT: [u8; REC] = hex58("8eaed27a0000000006000000060000000c0080546a000000ae034b86e0d8c8a7000000000000000001000000000000001300805a3d0000000b000b0000000000010000000000000000000000000000000000000000000000");
pub const FILE_ELEMS_BEACHY_PARENT: &[FileElem] = &[
    FileElem { var: 0x44e21c90, drawable: 0xeddbdd0766d3476c, colour: 0x1ae2616f99a5e7ae, normal: 0x5da763a8ba02520c, h4c: 0x8934e8dd01485b01 },
    FileElem { var: 0x93be327e, drawable: 0xf3ecffb3de5546ee, colour: 0x1ae2616f99a5e7ae, normal: 0x5da763a8ba02520c, h4c: 0x8934e8dd01485b01 },
    FileElem { var: 0xc9da2588, drawable: 0x01e9fb6336ef3a76, colour: 0x1ae2616f99a5e7ae, normal: 0x5da763a8ba02520c, h4c: 0x8934e8dd01485b01 },
    FileElem { var: 0x66f5bfbb, drawable: 0xce67da79ec312bd1, colour: 0x1ae2616f99a5e7ae, normal: 0x5da763a8ba02520c, h4c: 0x8934e8dd01485b01 },
    FileElem { var: 0x54685207, drawable: 0x4d1f941085b0aa10, colour: 0x1ae2616f99a5e7ae, normal: 0x5da763a8ba02520c, h4c: 0x8934e8dd01485b01 },
    FileElem { var: 0x612d31ea, drawable: 0x1a49a1c5bb7da0a2, colour: 0x1e29578a23d839f3, normal: 0x700be8f29f49a005, h4c: 0x62af335189c5eebe },
];
/// packs.rpf metaped record 840d4b5a.
pub const FILE_REC_DONOR: [u8; REC] = hex58("5a4b0d840000000004000000040000000d0000bc0e000000ae034b86e0d8c8a700000000000000000100000000000000140000241e0000000b000b0000000000010000000000000000000000000000000000000000000000");
pub const FILE_ELEMS_DONOR: &[FileElem] = &[
    FileElem { var: 0x44e21c90, drawable: 0x9dfba726ad2e662d, colour: 0x1ae2616f99a5e7ae, normal: 0x5da763a8ba02520c, h4c: 0x8934e8dd01485b01 },
    FileElem { var: 0x93be327e, drawable: 0x9dfba726ad2e662d, colour: 0x1ae2616f99a5e7ae, normal: 0x5da763a8ba02520c, h4c: 0x8934e8dd01485b01 },
    FileElem { var: 0xc9da2588, drawable: 0x870e5d8acdafe5b2, colour: 0x1ae2616f99a5e7ae, normal: 0x5da763a8ba02520c, h4c: 0x8934e8dd01485b01 },
    FileElem { var: 0x612d31ea, drawable: 0x1a49a1c5bb7da0a2, colour: 0x1e29578a23d839f3, normal: 0x700be8f29f49a005, h4c: 0x62af335189c5eebe },
];
/// packs.rpf metaped record 8f8bf2f1.
pub const FILE_REC_MIXED: [u8; REC] = hex58("f1f28b8f0000000006000000060000000e0000d7eb0000003200beea00000000ffffff00000000000100000000000000150080aace0000000500050000000000010000000000000000000000000000000000000000000000");
pub const FILE_ELEMS_MIXED: &[FileElem] = &[
    FileElem { var: 0x44e21c90, drawable: 0xc44f77bc538205db, colour: 0xd2288f458ac8c7e2, normal: 0x13b3a5b916ac7f30, h4c: 0x8dc90d4805245ed9 },
    FileElem { var: 0x4c281f72, drawable: 0x8c4d93fa8ec74fba, colour: 0xd2288f458ac8c7e2, normal: 0x13b3a5b916ac7f30, h4c: 0x8dc90d4805245ed9 },
    FileElem { var: 0x6fa34840, drawable: 0x8c4d93fa8ec74fba, colour: 0xd2288f458ac8c7e2, normal: 0x13b3a5b916ac7f30, h4c: 0x8dc90d4805245ed9 },
    FileElem { var: 0x502846ff, drawable: 0x8c4d93fa8ec74fba, colour: 0xd2288f458ac8c7e2, normal: 0x13b3a5b916ac7f30, h4c: 0x8dc90d4805245ed9 },
    FileElem { var: 0xb8ccc339, drawable: 0x8c4d93fa8ec74fba, colour: 0xd2288f458ac8c7e2, normal: 0x13b3a5b916ac7f30, h4c: 0x8dc90d4805245ed9 },
    FileElem { var: 0x844b8c92, drawable: 0x8c4d93fa8ec74fba, colour: 0xd2288f458ac8c7e2, normal: 0x13b3a5b916ac7f30, h4c: 0x8dc90d4805245ed9 },
];

/// The records the dump reads, with their file bytes and elements.
pub const DUMPED: [(u32, &str, &[u8; REC], &[FileElem]); 4] = [
    (BEACHY, "beachy", &FILE_REC_BEACHY, FILE_ELEMS_BEACHY),
    (BEACHY_PARENT, "beachy_parent", &FILE_REC_BEACHY_PARENT, FILE_ELEMS_BEACHY_PARENT),
    (DONOR, "donor_mr1", &FILE_REC_DONOR, FILE_ELEMS_DONOR),
    (MIXED, "mixed_rig", &FILE_REC_MIXED, FILE_ELEMS_MIXED),
];

// ------------------------------------------------------------------------------------------------ decoders

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}
fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes(b[o..o + 2].try_into().unwrap())
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The 0x58-byte item record (DN s1.1; the second list at +0x48 from the copy constructor 0x5449DE0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rec {
    pub key: u32,
    pub parent: u32,
    pub cap: u32,
    pub count: u32,
    pub elems: u64,
    pub category: u32,
    pub palette: u32,
    pub tint: u32,
    pub material: u32,
    pub b28: u8,
    pub tags: u64,
    pub tag_count: u16,
    pub b40: u8,
    pub tags2: u64,
    pub tag2_count: u16,
}

impl Rec {
    pub fn parse(b: &[u8]) -> Option<Rec> {
        if b.len() < REC {
            return None;
        }
        Some(Rec {
            key: u32_at(b, 0),
            parent: u32_at(b, 4),
            cap: u32_at(b, 8),
            count: u32_at(b, 0xc),
            elems: u64_at(b, 0x10),
            category: u32_at(b, 0x18),
            palette: u32_at(b, 0x1c),
            tint: u32_at(b, 0x20),
            material: u32_at(b, 0x24),
            b28: b[0x28],
            tags: u64_at(b, 0x30),
            tag_count: u16_at(b, 0x38),
            b40: b[0x40],
            tags2: u64_at(b, 0x48),
            tag2_count: u16_at(b, 0x50),
        })
    }

    /// One log value with every decoded field.
    pub fn decoded(&self) -> String {
        format!(
            "key={:08x} parent={:08x} cap={} count={} elems={:#x} cat={:08x} palette={:08x} tint={} mat={:08x} b28={:02x} tags={:#x} tagn={} b40={:02x} tags2={:#x} tag2n={}",
            self.key,
            self.parent,
            self.cap,
            self.count,
            self.elems,
            self.category,
            self.palette,
            hex(&self.tint.to_le_bytes()),
            self.material,
            self.b28,
            self.tags,
            self.tag_count,
            self.b40,
            self.tags2,
            self.tag2_count
        )
    }
}

/// One in-memory element's leading fields (layout in the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Elem {
    pub var: u32,
    pub drawable: u64,
    pub colour: u64,
    pub normal: u64,
    pub h4c: u64,
    pub b28: u8,
}

impl Elem {
    pub fn parse(b: &[u8]) -> Option<Elem> {
        if b.len() < 0x30 {
            return None;
        }
        Some(Elem { var: u32_at(b, 0), drawable: u64_at(b, 8), colour: u64_at(b, 0x10), normal: u64_at(b, 0x18), h4c: u64_at(b, 0x20), b28: b[0x28] })
    }

    pub fn decoded(&self) -> String {
        format!("var={:08x} drawable={:016x} colour={:016x} normal={:016x} h4c={:016x} b28={:02x}", self.var, self.drawable, self.colour, self.normal, self.h4c, self.b28)
    }

    fn file(&self) -> FileElem {
        FileElem { var: self.var, drawable: self.drawable, colour: self.colour, normal: self.normal, h4c: self.h4c }
    }
}

/// A type table object (DN s1.4): `[0xAB566C0] + type*0x30`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TableHdr {
    pub cap: u32,
    pub count: u32,
    pub records: u64,
    pub groups: u32,
    pub used: u32,
    pub index: u64,
    pub built: u8,
}

impl TableHdr {
    pub fn parse(b: &[u8]) -> Option<TableHdr> {
        if b.len() < TABLE {
            return None;
        }
        Some(TableHdr { cap: u32_at(b, 8), count: u32_at(b, 0xc), records: u64_at(b, 0x10), groups: u32_at(b, 0x18), used: u32_at(b, 0x1c), index: u64_at(b, 0x20), built: b[0x28] })
    }

    /// The `used` value at which the next insert regrows the index (Add 0x3E4A17A: `groups*0x570/100`).
    pub fn rehash_at(&self) -> u32 {
        ((u64::from(self.groups) * 0x570) / 100) as u32
    }

    /// Room for one more record with no move of the record vector and no index rebuild. The title makes room for 35,000
    /// at start and takes a larger table as it is (0x0FB65E0); other mods enlarge it.
    pub fn room_for_one(&self) -> Result<(), &'static str> {
        if self.built != 1 {
            return Err("table_not_built");
        }
        if self.count >= self.cap {
            return Err("no_free_capacity");
        }
        if self.groups == 0 || !self.groups.is_power_of_two() {
            return Err("index_groups_implausible");
        }
        if self.used >= self.rehash_at() {
            return Err("index_would_rehash");
        }
        Ok(())
    }

    pub fn decoded(&self) -> String {
        format!("cap={} count={} free={} records={:#x} groups={} used={} rehash_at={} index={:#x} built={}", self.cap, self.count, self.cap.saturating_sub(self.count), self.records, self.groups, self.used, self.rehash_at(), self.index, self.built)
    }
}

// ------------------------------------------------------------------------------------------------ checks

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub what: String,
    pub live: u64,
    pub file: u64,
}

impl Check {
    pub fn ok(&self) -> bool {
        self.live == self.file
    }
}

fn ck(out: &mut Vec<Check>, what: String, live: u64, file: u64) {
    out.push(Check { what, live, file });
}

/// The live record's plain fields against the file (pointers are not comparable and are left out). The in-memory
/// capacity is the count (copy constructor), as on disk.
pub fn check_record(live: &Rec, file: &[u8; REC]) -> Vec<Check> {
    let f = Rec::parse(file).expect("file record");
    let mut v = Vec::new();
    ck(&mut v, "key".into(), live.key.into(), f.key.into());
    ck(&mut v, "parent".into(), live.parent.into(), f.parent.into());
    ck(&mut v, "count".into(), live.count.into(), f.count.into());
    ck(&mut v, "category".into(), live.category.into(), f.category.into());
    ck(&mut v, "palette".into(), live.palette.into(), f.palette.into());
    ck(&mut v, "tint".into(), live.tint.into(), f.tint.into());
    ck(&mut v, "material".into(), live.material.into(), f.material.into());
    ck(&mut v, "tag_count".into(), live.tag_count.into(), f.tag_count.into());
    v
}

/// Each live element against the file element of the same index (var, drawable, textures, h4c).
pub fn check_elements(live: &[Elem], file: &[FileElem]) -> Vec<Check> {
    let mut v = Vec::new();
    ck(&mut v, "elem_count".into(), live.len() as u64, file.len() as u64);
    for (i, (l, f)) in live.iter().zip(file).enumerate() {
        let l = l.file();
        ck(&mut v, format!("e{i}.var"), l.var.into(), f.var.into());
        ck(&mut v, format!("e{i}.drawable"), l.drawable, f.drawable);
        ck(&mut v, format!("e{i}.colour"), l.colour, f.colour);
        ck(&mut v, format!("e{i}.normal"), l.normal, f.normal);
        ck(&mut v, format!("e{i}.h4c"), l.h4c, f.h4c);
    }
    v
}

/// What the dump found for one record.
#[derive(Clone, Debug, Default)]
pub struct Seen {
    pub rec: Option<Rec>,
    pub raw: Option<[u8; REC]>,
    pub elems: Vec<Elem>,
    pub raw_elems: Vec<[u8; ELEM]>,
    pub checks: Vec<Check>,
}

impl Seen {
    pub fn all_ok(&self) -> bool {
        self.rec.is_some() && self.checks.iter().all(Check::ok)
    }
}

/// The element layout is verified when the three records with elements matched the file field by field (var at
/// +0, drawable at +0x08: Beachy's base, the donor and the mixed-rig record), and Beachy itself matched.
pub fn layout_verified(seen: &[(u32, &Seen)]) -> Result<(), String> {
    for (id, s) in seen {
        if s.rec.is_none() {
            return Err(format!("record_{id:08x}_not_found"));
        }
        // palette and tint are colour, not layout: the game sets them at load from the colourway book (owner 12-12
        // run: Beachy live palette 0xa7c8d8e0 / tint 0 against the file's 0 / 0xffffff, every layout field matched)
        if let Some(c) = s.checks.iter().find(|c| !c.ok() && c.what != "palette" && c.what != "tint") {
            return Err(format!("record_{id:08x}_{}_differs", c.what));
        }
    }
    Ok(())
}

// ------------------------------------------------------------------------------------------------ twins

/// The body rig a twin is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rig {
    /// Male bodies (Jason, male models).
    Mr1,
    /// Female bodies (Lucia, female models).
    Fr1,
}

impl Rig {
    /// The variation hash an added element gets: unique per rig, in our range (never a game var: checked live with
    /// 0x3E47940 before the write, and against the file elements here).
    pub fn var(self) -> u32 {
        match self {
            Rig::Mr1 => VAR_MR1,
            Rig::Fr1 => VAR_FR1,
        }
    }
    pub fn of_body(body: cac_core::Gender) -> Option<Rig> {
        match body {
            cac_core::Gender::Male => Some(Rig::Mr1),
            cac_core::Gender::Female => Some(Rig::Fr1),
            cac_core::Gender::Any => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Rig::Mr1 => "mr1",
            Rig::Fr1 => "fr1",
        }
    }
}

pub const VAR_MR1: u32 = 0xFFFB_1001;
pub const VAR_FR1: u32 = 0xFFFB_1002;

/// One twin to add: item `item` gets a `rig` version made from `donor`'s element `donor_var` (its drawable).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TwinSpec {
    pub item: u32,
    pub donor: u32,
    pub donor_var: u32,
    pub rig: Rig,
}

/// The first proof: Beachy Waves (fr1) gets an mr1 variation with 840d4b5a's default drawable.
pub const DEFAULT_TWINS: [TwinSpec; 1] = [TwinSpec { item: BEACHY, donor: DONOR, donor_var: DEFAULT_VAR, rig: Rig::Mr1 }];
/// More twins beside the DLL (optional): `item<TAB>donor<TAB>mr1|fr1[<TAB>donor_var]`, hex ids, `#` comments.
pub const TWINS_FILE: &str = "villain-wear-twins.tsv";
pub const MAX_TWINS: usize = 32;

/// `DEFAULT_TWINS` plus the file's rows (an item listed twice for one rig: the first wins). Returns warnings.
pub fn parse_twins(text: &str) -> (Vec<TwinSpec>, Vec<String>) {
    let mut out: Vec<TwinSpec> = DEFAULT_TWINS.to_vec();
    let mut warn = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let f: Vec<&str> = line.split_whitespace().collect();
        let hexu = |s: &str| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok();
        let rig = match f.get(2).map(|s| s.to_ascii_lowercase()) {
            Some(r) if r == "mr1" => Some(Rig::Mr1),
            Some(r) if r == "fr1" => Some(Rig::Fr1),
            _ => None,
        };
        let spec = match (f.first().and_then(|s| hexu(s)), f.get(1).and_then(|s| hexu(s)), rig) {
            (Some(item), Some(donor), Some(rig)) if item != 0 && donor != 0 && item != donor => {
                let donor_var = f.get(3).and_then(|s| hexu(s)).unwrap_or(DEFAULT_VAR);
                TwinSpec { item, donor, donor_var, rig }
            }
            _ => {
                warn.push(format!("line {}: not `item donor mr1|fr1 [donor_var]`", n + 1));
                continue;
            }
        };
        if out.iter().any(|t| t.item == spec.item && t.rig == spec.rig) {
            continue;
        }
        if out.len() >= MAX_TWINS {
            warn.push(format!("more than {MAX_TWINS} twins; the rest are left out"));
            break;
        }
        out.push(spec);
    }
    (out, warn)
}

/// How a twin goes into the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// Preferred: the item's own record gains one element (var = the rig's var). Only for a record that owns no
    /// elements (a child inheriting them, as Beachy 935c3e48): three fields written, no array moved.
    Element,
    /// Fallback: a new hidden child item (id in our range, parent = the item) owning the element with the default
    /// var; the card stays one, the dress layer swaps the item id for that body.
    ChildItem(u32),
}

/// Element when the item's live record owns no elements; else a child id (ADDED_FIRST + index).
pub fn method_for(target: &Rec, index: usize) -> Method {
    if target.count == 0 && target.cap == 0 && target.elems == 0 {
        Method::Element
    } else {
        Method::ChildItem(ADDED_FIRST + index as u32)
    }
}

/// The source element: the donor's live element `donor_var`, byte for byte, its var set to `var` (its lists are
/// deep-copied by the game's element copy constructor, so they are only read). `want_drawable`: the file value when
/// known (the proof donor), checked.
pub fn build_element(donor_elems: &[[u8; ELEM]], donor_var: u32, var: u32, want_drawable: Option<u64>) -> Result<[u8; ELEM], &'static str> {
    let e = donor_elems.iter().find(|b| u32_at(&b[..], 0) == donor_var).ok_or("donor_has_no_such_element")?;
    let p = Elem::parse(e).ok_or("donor_element_short")?;
    if want_drawable.is_some_and(|d| d != p.drawable) {
        return Err("donor_drawable_differs_from_file");
    }
    if p.drawable == 0 {
        return Err("donor_element_has_no_drawable");
    }
    let mut out = *e;
    out[0..4].copy_from_slice(&var.to_le_bytes());
    Ok(out)
}

/// The file's drawable for (donor, var) when the donor is one of the dumped records.
pub fn file_drawable(donor: u32, var: u32) -> Option<u64> {
    DUMPED.iter().find(|d| d.0 == donor).and_then(|d| d.3.iter().find(|e| e.var == var)).map(|e| e.drawable)
}

/// The element method's precondition on the live record: no own elements, and the rig var not already in the
/// item's chain (`has_var` = the game's 0x3E47940 answer).
pub fn element_write_ok(target: &Rec, var_in_chain: bool) -> Result<(), &'static str> {
    if target.count != 0 || target.cap != 0 || target.elems != 0 {
        return Err("record_owns_elements");
    }
    if var_in_chain {
        return Err("rig_var_already_in_chain");
    }
    Ok(())
}

/// The readback after the element write: one element, ours.
pub fn verify_element_write(rec: &Rec, elem: Option<&Elem>, var: u32, drawable: u64, ptr: u64) -> Result<(), &'static str> {
    if (rec.cap, rec.count, rec.elems) != (1, 1, ptr) {
        return Err("record_fields_differ");
    }
    let e = elem.ok_or("element_unreadable")?;
    if e.var != var || e.drawable != drawable {
        return Err("element_differs");
    }
    Ok(())
}

/// The fallback child record: the item's live record with key `id`, parent = the item, one element at `elems`
/// (category, palette, tint, material, flags and both tag lists stay the item's; the game deep-copies them).
pub fn build_child_record(target_live: &[u8; REC], id: u32, elems: u64) -> Result<[u8; REC], &'static str> {
    let r = Rec::parse(target_live).ok_or("target_short")?;
    if !is_added(id) && !is_skin_child(id) {
        return Err("id_not_in_our_range");
    }
    if r.key == 0 {
        return Err("target_key_zero");
    }
    if elems == 0 {
        return Err("no_element_buffer");
    }
    let mut out = *target_live;
    out[0..4].copy_from_slice(&id.to_le_bytes());
    out[4..8].copy_from_slice(&r.key.to_le_bytes());
    out[8..12].copy_from_slice(&1u32.to_le_bytes());
    out[0xc..0x10].copy_from_slice(&1u32.to_le_bytes());
    out[0x10..0x18].copy_from_slice(&elems.to_le_bytes());
    Ok(out)
}

/// What the id lookups said before a child add.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdState {
    Free,
    /// Present with our shape (key, parent = the item, one element with the default var): added before (a DLL reload
    /// in the same game session).
    Ours,
    Foreign,
}

pub fn id_state(found: Option<(&Rec, Option<&Elem>)>, id: u32, item: u32, drawable: u64) -> IdState {
    match found {
        None => IdState::Free,
        Some((r, e)) => {
            if r.key == id && r.parent == item && r.count == 1 && e.is_some_and(|e| e.var == DEFAULT_VAR && e.drawable == drawable) {
                IdState::Ours
            } else {
                IdState::Foreign
            }
        }
    }
}

/// The readback after a child Add.
pub fn verify_child(rec: &Rec, elem: Option<&Elem>, src: &[u8; REC], drawable: u64) -> Result<(), &'static str> {
    let s = Rec::parse(src).ok_or("source_short")?;
    if rec.key != s.key {
        return Err("key_differs");
    }
    if rec.parent != s.parent {
        return Err("parent_differs");
    }
    if rec.count != 1 {
        return Err("count_differs");
    }
    if (rec.category, rec.palette, rec.tint, rec.material, rec.tag_count) != (s.category, s.palette, s.tint, s.material, s.tag_count) {
        return Err("fields_differ_from_source");
    }
    if rec.elems == s.elems {
        return Err("element_array_not_copied");
    }
    let e = elem.ok_or("element_unreadable")?;
    if e.var != DEFAULT_VAR || e.drawable != drawable {
        return Err("element_differs");
    }
    Ok(())
}

// ------------------------------------------------------------------------------------------------ card -> variation

/// A twin that is live in the game this session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveTwin {
    pub item: u32,
    pub rig: Rig,
    pub method: Method,
}

/// The live twins (written by add_items on the script thread, read by the dress paths).
pub static LIVE_TWINS: std::sync::RwLock<Vec<LiveTwin>> = std::sync::RwLock::new(Vec::new());

/// Parents walked above a pair's item (colourways are children of a base; Beachy is a child of 7ad2ae8e).
pub const MAX_CHAIN: usize = 6;

/// The live twin covering `item` for `rig`: on the item itself, else on an ancestor (`parent_of`, the record's +0x04;
/// 0 / None ends the chain). An element twin on a record is inherited by every child that owns no element for that
/// var (the game's per-var parent walk, 0x3E47940), so one twin on a base carries all its colourways.
pub fn twin_for(item: u32, rig: Rig, live: &[LiveTwin], parent_of: &dyn Fn(u32) -> Option<u32>) -> Option<LiveTwin> {
    let mut k = item;
    for depth in 0..=MAX_CHAIN {
        if let Some(t) = live.iter().find(|t| t.item == k && t.rig == rig) {
            // a child-item fallback stands for that one item only (it owns the element, not the base)
            if depth == 0 || t.method == Method::Element {
                return Some(*t);
            }
            return None;
        }
        match parent_of(k) {
            Some(p) if p != 0 && p != k => k = p,
            _ => return None,
        }
    }
    None
}

/// One card for both bodies: every pair still on the default variation whose item (or an ancestor) has a live twin
/// for `body`'s rig is dressed as that twin (Element: the rig var; ChildItem: the child id with the default var).
/// Other pairs (the other body, a hat variant, a chosen colour variant) are left alone. Colourways stay their own item
/// ids behind the card; each resolves the twin through its parent chain. Returns the items changed. Pure.
pub fn apply_twins(pairs: &mut [(u32, u32)], body: Option<cac_core::Gender>, live: &[LiveTwin], parent_of: &dyn Fn(u32) -> Option<u32>) -> Vec<u32> {
    let Some(rig) = body.and_then(Rig::of_body) else { return Vec::new() };
    let mut changed = Vec::new();
    for (item, var) in pairs.iter_mut() {
        if *var != DEFAULT_VAR {
            continue;
        }
        if let Some(t) = twin_for(*item, rig, live, parent_of) {
            changed.push(*item);
            match t.method {
                Method::Element => *var = rig.var(),
                Method::ChildItem(id) => *item = id,
            }
        }
    }
    changed
}

/// `apply_twins` with the live registry and a parent reader (the live record's +0x04).
pub fn apply_live_twins(pairs: &mut [(u32, u32)], body: Option<cac_core::Gender>, parent_of: &dyn Fn(u32) -> Option<u32>) -> Vec<u32> {
    match LIVE_TWINS.read() {
        Ok(l) if !l.is_empty() => apply_twins(pairs, body, &l, parent_of),
        _ => Vec::new(),
    }
}

/// The card's item for a worn child id (the fallback): the dress readback looks for the card's item.
pub fn card_item_of(worn: u32, live: &[LiveTwin]) -> u32 {
    live.iter().find(|t| t.method == Method::ChildItem(worn)).map_or(worn, |t| t.item)
}

// ------------------------------------------------------------------------------------------------ colourways

// Per-character colourways (findings/DR-fur-suits.md section 2, findings/DX-colour-zones-live.md): one hidden child
// item per (parent, colourway), parent = the card's item or its body twin (Lucia: the fr1 twin), palette +0x1c and
// rows +0x20..+0x22 its own, NO elements (cap / count 0, array null: the game walks the parent chain per var). The
// card stays one card; only the lead whose book names the colourway is dressed with the child. Added through the same
// Reserve + Add as the twin fallback, once per session per (parent, colourway).

/// Our colourway ids: 0xFFFB2001..=0xFFFB2FFF (outside the twin range `ADDED_FIRST..=ADDED_LAST` and the rig vars).
pub const COLOURWAY_FIRST: u32 = 0xFFFB_2001;
pub const COLOURWAY_LAST: u32 = 0xFFFB_2FFF;

pub fn is_colourway(id: u32) -> bool {
    (COLOURWAY_FIRST..=COLOURWAY_LAST).contains(&id)
}

/// One colourway child that stands in the table (or was refused: `id` None, never retried this session).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveColourway {
    pub parent: u32,
    pub cw: cac_core::colourway::Colourway,
    pub id: Option<u32>,
}

pub static LIVE_COLOURWAYS: std::sync::RwLock<Vec<LiveColourway>> = std::sync::RwLock::new(Vec::new());

/// The id for (parent, colourway): the one already given (live), else the lowest id of our range no entry used
/// (refused entries keep theirs reserved: `taken` lists every id handed out this session). None when the range is full.
pub fn colourway_id(live: &[LiveColourway], taken: &[u32], parent: u32, cw: cac_core::colourway::Colourway) -> Option<u32> {
    if let Some(l) = live.iter().find(|l| l.parent == parent && l.cw == cw) {
        return l.id;
    }
    (COLOURWAY_FIRST..=COLOURWAY_LAST).find(|id| !taken.contains(id) && !live.iter().any(|l| l.id == Some(*id)))
}

/// The child record from the parent's live record: key = id, parent = the parent, cap / count 0, array null,
/// palette + rows set (byte 3 of +0x20 kept), everything else (category, material, tag lists) the parent's. Refused
/// unless the parent record is the one named, is zone-tinted (palette non-zero) and the colourway keeps its palette
/// (a palette hash the game may not have loaded is never written).
pub fn build_colourway_record(parent_live: &[u8; REC], id: u32, parent: u32, cw: cac_core::colourway::Colourway) -> Result<[u8; REC], &'static str> {
    let r = Rec::parse(parent_live).ok_or("parent_short")?;
    if !is_colourway(id) {
        return Err("id_not_in_colourway_range");
    }
    if r.key != parent || parent == 0 {
        return Err("parent_key_differs");
    }
    if r.palette == 0 {
        return Err("parent_not_zone_tinted");
    }
    if cw.palette != r.palette {
        return Err("palette_differs_from_parent");
    }
    let mut out = *parent_live;
    out[0..4].copy_from_slice(&id.to_le_bytes());
    out[4..8].copy_from_slice(&parent.to_le_bytes());
    out[8..12].copy_from_slice(&0u32.to_le_bytes());
    out[0xc..0x10].copy_from_slice(&0u32.to_le_bytes());
    out[0x10..0x18].copy_from_slice(&0u64.to_le_bytes());
    out[0x20..0x24].copy_from_slice(&cw.tint_value(r.tint).to_le_bytes());
    Ok(out)
}

/// Before an add: the id is free, ours from before (a DLL reload in the same game session: same key, parent,
/// palette, tint, no elements) or someone else's.
pub fn colourway_id_state(found: Option<&Rec>, src: &[u8; REC]) -> IdState {
    let Some(r) = found else { return IdState::Free };
    match Rec::parse(src) {
        Some(s) if (r.key, r.parent, r.count, r.palette, r.tint) == (s.key, s.parent, 0, s.palette, s.tint) => IdState::Ours,
        _ => IdState::Foreign,
    }
}

/// The readback after the Add.
pub fn verify_colourway(rec: &Rec, src: &[u8; REC]) -> Result<(), &'static str> {
    let s = Rec::parse(src).ok_or("source_short")?;
    if rec.key != s.key {
        return Err("key_differs");
    }
    if rec.parent != s.parent {
        return Err("parent_differs");
    }
    if rec.count != 0 {
        return Err("count_not_zero");
    }
    if rec.palette != s.palette || rec.tint != s.tint {
        return Err("palette_or_rows_differ");
    }
    if (rec.category, rec.material, rec.tag_count) != (s.category, s.material, s.tag_count) {
        return Err("fields_differ_from_source");
    }
    Ok(())
}

/// What the dress paths do with a lead's book: pair `k` (card item `cards[k]`, already twin-applied into
/// `pairs[k]`) with a colourway for `lead` takes the live child of (pairs[k].0, colourway); one not added yet goes to
/// the returned wants (parent, colourway) and the pair stays as it is (black, as on NPCs). Refused entries stay as
/// they are. Returns (changed card items, wants). Pure.
pub fn apply_colourways(
    pairs: &mut [(u32, u32)],
    cards: &[u32],
    lead: Option<cac_core::colourway::Lead>,
    book: &cac_core::colourway::ColourwayBook,
    live: &[LiveColourway],
) -> (Vec<u32>, Vec<(u32, cac_core::colourway::Colourway)>) {
    let (mut changed, mut wants) = (Vec::new(), Vec::new());
    let Some(lead) = lead else { return (changed, wants) };
    for (k, (item, _)) in pairs.iter_mut().enumerate() {
        let card = cards.get(k).copied().unwrap_or(*item);
        let Some(cw) = book.get(lead, card) else { continue };
        match live.iter().find(|l| l.parent == *item && l.cw == cw) {
            Some(LiveColourway { id: Some(id), .. }) => {
                changed.push(card);
                *item = *id;
            }
            Some(_) => {}
            None => {
                if !wants.contains(&(*item, cw)) {
                    wants.push((*item, cw));
                }
            }
        }
    }
    (changed, wants)
}

/// Why `apply_colourways` leaves a pair on the plain item although the lead's book names a colourway for its card:
/// (card, item worn, reason). `refused_earlier`: the child was refused this session (never retried);
/// `child_not_added_yet`: asked for, the plain item shows until the studio adds it. A pair with no book entry is not
/// a skip. Pure; run on the pairs before `apply_colourways`.
pub fn colourway_skips(
    pairs: &[(u32, u32)],
    cards: &[u32],
    lead: Option<cac_core::colourway::Lead>,
    book: &cac_core::colourway::ColourwayBook,
    live: &[LiveColourway],
) -> Vec<(u32, u32, &'static str)> {
    let Some(lead) = lead else { return Vec::new() };
    let mut out = Vec::new();
    for (k, (item, _)) in pairs.iter().enumerate() {
        let card = cards.get(k).copied().unwrap_or(*item);
        let Some(cw) = book.get(lead, card) else { continue };
        match live.iter().find(|l| l.parent == *item && l.cw == cw) {
            Some(LiveColourway { id: Some(_), .. }) => {}
            Some(_) => out.push((card, *item, "refused_earlier")),
            None => out.push((card, *item, "child_not_added_yet")),
        }
    }
    out
}

// ------------------------------------------------------------------------------------------------ female fur items

// Female fur items (owner 12-19: "We should be making NEW ITEMS for the female remesh versions, so they should never
// load the wrong fit"; "The male body should never interact with the female fur items we have made, and the female
// body should never interact with the default male fur items"). Every item whose elements name a male fur model with a
// fitted female copy (`fur_copies`) gets a hidden female twin: a new item of ours whose elements name the copy. The
// dress paths put Lucia in the twin and never in the item; Jason only ever gets the item. Nothing guesses the body
// while a model loads: the item a ped wears names the model it draws.

pub const FUR_FIRST: u32 = 0xFFFB_4001;
pub const FUR_LAST: u32 = 0xFFFB_43FF;

pub fn is_fur_child(id: u32) -> bool {
    (FUR_FIRST..=FUR_LAST).contains(&id)
}

/// True when `item` is a female fur child (`0xfffb4xxx`) or has a live fitted female fur copy in `LIVE_FUR`.
pub fn has_female_fur_copy(item: u32) -> bool {
    is_fur_child(item) || LIVE_FUR.try_read().ok().is_some_and(|l| l.iter().any(|f| f.item == item))
}

/// Any id of ours (twins, eyes, colourways, skins, female fur): never a record of the title's.
pub fn is_ours(id: u32) -> bool {
    (0xFFFB_0000..=0xFFFB_FFFF).contains(&id)
}

/// One female fur item live in the table this session: `item` (the title's, male fit) is worn as `id` on Lucia.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveFur {
    pub item: u32,
    pub id: u32,
}

pub static LIVE_FUR: std::sync::RwLock<Vec<LiveFur>> = std::sync::RwLock::new(Vec::new());

/// The female copy of an item's elements: every element, byte for byte, its drawable swapped where `pairs`
/// (male model murmur, female copy murmur) names it. None when no element names a male model with a copy.
pub fn fur_elements(own: &[[u8; ELEM]], pairs: &[(u64, u64)]) -> Option<Vec<[u8; ELEM]>> {
    let mut out = own.to_vec();
    let mut swapped = false;
    for e in out.iter_mut() {
        let d = u64_at(&e[..], 8);
        if let Some(&(_, copy)) = pairs.iter().find(|(orig, _)| *orig == d && d != 0) {
            e[8..16].copy_from_slice(&copy.to_le_bytes());
            swapped = true;
        }
    }
    swapped.then_some(out)
}

/// How a female fur item is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FurKind {
    /// The item owns elements naming a male fur model: the female item owns their copies (parent = the item).
    Owns,
    /// The item owns no elements and inherits them from `0`, which has a female item: the female item inherits from
    /// that one (parent = its female item), keeping this item's own colours.
    Inherits(u32),
    /// The item owns elements that name no model of their own (drawable 0: colours, zones; the mesh comes from its
    /// parent, as pack shoes 07e75ff4 / 8c896b7a do from 7c92e429) and its parent has a female item: the female item
    /// keeps those elements byte for byte and takes the parent's female item as its parent, so the mesh is the fitted copy
    /// and the zone texture stays the item's own (Cat gloves d33c31b3, Cat paws a839d1ac, Fox feet 07e75ff4 each have one).
    /// Run 12-20: Fox feet were not drawn because they went out on 44e21c90, a variation neither they nor 7c92e429 have
    /// (`NO_DEFAULT_EXTRA`), not because of these elements; Cat gloves and paws made this way drew.
    OwnsBare(u32),
}

/// The items to make, in an order where a parent's female item always comes before its children's. `recs`: every
/// record of the title's as (key, parent, owns elements, owns an element naming a male fur model, owns elements that
/// all name no model). Inheritance is followed `MAX_CHAIN` deep. Pure.
pub fn fur_plan(recs: &[(u32, u32, bool, bool, bool)]) -> Vec<(u32, FurKind)> {
    let mut out: Vec<(u32, FurKind)> = recs.iter().filter(|r| r.3 && !is_ours(r.0)).map(|r| (r.0, FurKind::Owns)).collect();
    let mut have: std::collections::HashSet<u32> = out.iter().map(|o| o.0).collect();
    for _ in 0..MAX_CHAIN {
        let next: Vec<(u32, FurKind)> = recs
            .iter()
            .filter(|r| (!r.2 || (r.4 && !r.3)) && !is_ours(r.0) && r.1 != 0 && r.1 != r.0 && !have.contains(&r.0) && have.contains(&r.1))
            .map(|r| (r.0, if r.2 { FurKind::OwnsBare(r.1) } else { FurKind::Inherits(r.1) }))
            .collect();
        if next.is_empty() {
            break;
        }
        have.extend(next.iter().map(|n| n.0));
        out.extend(next);
    }
    out
}

/// The female fur item's record: the item's live record with key `id` and parent `parent` (category, palette, tint,
/// material, flags and both tag lists stay the item's). `elems`/`count`: the copied elements, or 0/0 to inherit.
pub fn build_fur_record(item_live: &[u8; REC], id: u32, parent: u32, elems: u64, count: u32) -> Result<[u8; REC], &'static str> {
    build_shared_record(item_live, id, parent, elems, count, is_fur_child(id), "id_not_in_fur_range")
}

/// `build_fur_record` for any of our id ranges: `id_ok` says whether `id` lies in the range the caller owns (`why` is
/// the refusal otherwise). The female fur items and the Garment Studio items are built by this one function.
pub fn build_shared_record(item_live: &[u8; REC], id: u32, parent: u32, elems: u64, count: u32, id_ok: bool, why: &'static str) -> Result<[u8; REC], &'static str> {
    let r = Rec::parse(item_live).ok_or("item_short")?;
    if !id_ok {
        return Err(why);
    }
    if r.key == 0 || parent == 0 || is_ours(r.key) {
        return Err("item_key_not_the_titles");
    }
    if (elems == 0) != (count == 0) || count > MAX_ELEMS {
        return Err("element_buffer_implausible");
    }
    let mut out = *item_live;
    out[0..4].copy_from_slice(&id.to_le_bytes());
    out[4..8].copy_from_slice(&parent.to_le_bytes());
    out[8..12].copy_from_slice(&count.to_le_bytes());
    out[0xc..0x10].copy_from_slice(&count.to_le_bytes());
    out[0x10..0x18].copy_from_slice(&elems.to_le_bytes());
    Ok(out)
}

// Garment Studio items: a kit made by the Garment Studio (`villain-wear-garments/<kit>/additem.txt`, written by
// cac_garment::kit::build) becomes a NEW wardrobe item of ours: the donor item's live record (category, palette, tint,
// flags) with its elements copied and the drawable swapped for the kit's, shown as a card of the donor's category and
// worn on the kit's body only. Same record builder as the female fur items (`build_shared_record`). The id of a kit is
// its place among the valid kits sorted by folder name, so the catalog (read at start) and the table (built later)
// agree without talking to each other; a removed kit shifts the later ones, which only matters for a saved look that
// names the id (a look is not saved with these ids, see `is_garment_item` users).
pub const GARMENT_FIRST: u32 = 0xFFFB_5001;
pub const GARMENT_LAST: u32 = 0xFFFB_5FFF;

pub fn is_garment_item(id: u32) -> bool {
    (GARMENT_FIRST..=GARMENT_LAST).contains(&id)
}

/// What a kit's `additem.txt` says: the donor item, the body (1 Jason, 2 Lucia) and the drawables to swap
/// (the donor's murmur, the kit's murmur).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GarmentSpec {
    pub kit: String,
    pub label: String,
    pub donor: u32,
    pub sex: i32,
    pub maps: Vec<(u64, u64)>,
    /// The id the kit's own `additem.txt` names (`id <hex>`, written once when the kit was made); None = the kit has none
    /// (made before ids were stored) or the one it names is not usable (outside the range, or another kit's).
    pub stored_id: Option<u32>,
}

/// One kit with its id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GarmentItem {
    pub id: u32,
    pub spec: GarmentSpec,
}

/// One garment item live in the table this session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveGarment {
    pub kit: String,
    pub label: String,
    pub id: u32,
    pub item: u32,
    pub sex: i32,
}

pub static LIVE_GARMENT: std::sync::RwLock<Vec<LiveGarment>> = std::sync::RwLock::new(Vec::new());

/// `additem.txt` of kit `kit`: lines `item <tag>`, `label <text>`, `kit <hash> <name>`, `donor <hex item>`, `sex <1|2>`,
/// `file <name> <bytes>`, `map <old murmur> <name> <new murmur>`, `end`. Never panics; Err says what is wrong.
pub fn parse_additem(kit: &str, text: &str) -> Result<GarmentSpec, String> {
    let (mut label, mut donor, mut sex, mut ended, mut stored_id) = (None, None, None, false, None);
    let mut maps: Vec<(u64, u64)> = Vec::new();
    for line in text.lines().take(512) {
        let line = line.trim();
        let (key, rest) = line.split_once(' ').unwrap_or((line, ""));
        match key {
            "label" => label = Some(rest.trim().chars().take(80).collect::<String>()),
            "donor" => donor = u32::from_str_radix(rest.trim(), 16).ok().filter(|d| *d != 0),
            "sex" => sex = rest.trim().parse::<i32>().ok().filter(|s| *s == 1 || *s == 2),
            "id" => stored_id = u32::from_str_radix(rest.trim(), 16).ok().filter(|i| is_garment_item(*i)),
            "map" => {
                let w: Vec<&str> = rest.split_whitespace().collect();
                let (Some(old), Some(new)) = (w.first().and_then(|x| u64::from_str_radix(x, 16).ok()), w.get(2).and_then(|x| u64::from_str_radix(x, 16).ok())) else {
                    return Err(format!("{kit}: a map line is malformed"));
                };
                if old == 0 || new == 0 || old == new {
                    return Err(format!("{kit}: a map line names no drawable"));
                }
                maps.push((old, new));
            }
            "end" => {
                ended = true;
                break;
            }
            _ => {}
        }
    }
    if !ended {
        return Err(format!("{kit}: additem.txt is cut off"));
    }
    let label = label.filter(|l| !l.is_empty()).ok_or_else(|| format!("{kit}: no label"))?;
    let donor = donor.ok_or_else(|| format!("{kit}: no donor item"))?;
    let sex = sex.ok_or_else(|| format!("{kit}: no body"))?;
    if maps.is_empty() {
        return Err(format!("{kit}: no drawable to swap"));
    }
    Ok(GarmentSpec { kit: kit.to_string(), label, donor, sex, maps, stored_id })
}

/// Ids for the valid kits: `kits` is every (folder name, additem.txt text) found; a kit that does not parse is left out
/// with a warning. A kit's id is the one its `additem.txt` stores (assigned once, when it was made): a saved look keeps
/// naming the same garment whatever is made or removed later. `retired` are the ids of removed kits, never given out
/// again. A kit without a usable stored id (made before ids were stored, or a clash) gets the id its folder name hashes
/// to (FNV-1a into `GARMENT_FIRST..=GARMENT_LAST`, the next free one on a clash, kits in name order, probing only
/// against the stored and retired ids and those already given): `GarmentSpec::stored_id` None says it still has to be
/// written. Kits beyond the range get a warning.
pub fn plan_garments(kits: &[(String, String)], retired: &[u32]) -> (Vec<GarmentItem>, Vec<String>) {
    let (mut specs, mut warn) = (Vec::new(), Vec::new());
    for (name, text) in kits {
        match parse_additem(name, text) {
            Ok(s) => specs.push(s),
            Err(w) => warn.push(w),
        }
    }
    specs.sort_by(|a, b| a.kit.cmp(&b.kit));
    let room = GARMENT_LAST - GARMENT_FIRST + 1;
    if specs.len() > room as usize {
        warn.push(format!("{} garments are too many, the last {} are left out", specs.len(), specs.len() - room as usize));
        specs.truncate(room as usize);
    }
    let mut taken = std::collections::HashSet::new();
    // stored ids first (the first kit in name order keeps a doubled one), then the retired ones
    for spec in &mut specs {
        if let Some(id) = spec.stored_id {
            if !taken.insert(id) {
                warn.push(format!("{}: its stored id is another kit's, a new one is given", spec.kit));
                spec.stored_id = None;
            }
        }
    }
    taken.extend(retired.iter().copied().filter(|i| is_garment_item(*i)));
    let items = specs
        .into_iter()
        .map(|spec| {
            let id = match spec.stored_id {
                Some(id) => id,
                None => {
                    let h = spec.kit.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
                    let mut k = h % room;
                    while !taken.insert(GARMENT_FIRST + k) {
                        k = (k + 1) % room;
                    }
                    GARMENT_FIRST + k
                }
            };
            GarmentItem { id, spec }
        })
        .collect();
    (items, warn)
}

/// The items among `plan` whose every new drawable is a copy `fur_copies` registered (`registered`: the kit murmurs,
/// `fur_copies::kit_pairs`); the others are named in the warnings. Pure.
pub fn registered_garments<'a>(plan: &'a [GarmentItem], registered: &[(u64, u64)]) -> (Vec<&'a GarmentItem>, Vec<String>) {
    let (mut ok, mut warn) = (Vec::new(), Vec::new());
    for g in plan {
        if g.spec.maps.iter().all(|(_, new)| registered.iter().any(|(_, copy)| copy == new)) {
            ok.push(g);
        } else {
            warn.push(format!("{}: its drawables are not registered with the title (restart after making it)", g.spec.kit));
        }
    }
    (ok, warn)
}

/// The garment item's elements: the donor's own elements with the kit's drawables swapped in. None when the donor owns
/// none naming a drawable of the map (a donor that inherits its elements, or a kit made for another item).
pub fn garment_elements(donor_own: &[[u8; ELEM]], spec: &GarmentSpec) -> Option<Vec<[u8; ELEM]>> {
    fur_elements(donor_own, &spec.maps)
}

/// The garment item's record: the donor's live record under `id`, parent the donor.
pub fn build_garment_record(donor_live: &[u8; REC], id: u32, donor: u32, elems: u64, count: u32) -> Result<[u8; REC], &'static str> {
    if elems == 0 {
        return Err("garment_without_elements");
    }
    build_shared_record(donor_live, id, donor, elems, count, is_garment_item(id), "id_not_in_garment_range")
}

/// The wardrobe card of a garment item: its label, the donor's category, the kit's body. `category` is the donor's in
/// the catalog; None (donor not in the catalog) leaves no card.
pub fn garment_card(item: &GarmentItem, category: Option<&str>) -> Option<cac_core::catalog::Item> {
    let category = category?;
    let gender = if item.spec.sex == 2 { cac_core::Gender::Female } else { cac_core::Gender::Male };
    Some(cac_core::catalog::Item { id: item.id, gender, category: category.to_string(), name: item.spec.label.clone(), variant: None, sources: cac_core::catalog::Sources::NONE })
}

/// The card a garment item is worn as: itself (unlike a fur item, which is worn for its title card), or `id` for any other.
pub fn garment_card_of(id: u32) -> u32 {
    id
}

/// The title's item a garment item is made from (identity for any other id).
pub fn garment_donor_of(id: u32, live: &[LiveGarment]) -> u32 {
    live.iter().find(|g| g.id == id).map_or(id, |g| g.item)
}

/// The female body wears every item that has a female fur item as that item, whatever its variation; any other
/// body is left alone. Returns the items changed. Pure.
pub fn apply_fur(pairs: &mut [(u32, u32)], body: Option<cac_core::Gender>, live: &[LiveFur]) -> Vec<u32> {
    if body != Some(cac_core::Gender::Female) {
        return Vec::new();
    }
    let mut changed = Vec::new();
    for (item, _) in pairs.iter_mut() {
        if let Some(f) = live.iter().find(|f| f.item == *item) {
            changed.push(*item);
            *item = f.id;
        }
    }
    changed
}

/// The title's item a female fur item stands for (identity for any other id).
pub fn fur_card_of(id: u32) -> u32 {
    if !is_fur_child(id) {
        return id;
    }
    LIVE_FUR.try_read().ok().and_then(|l| l.iter().find(|f| f.id == id).map(|f| f.item)).unwrap_or(id)
}

/// Maps any synthetic child id we created (colourway child, female fur twin, body twin child) back to its
/// underlying catalog item id, walking up to 4 hops (e.g. colourway -> female fur twin -> catalog item).
pub fn base_card_of(mut id: u32) -> u32 {
    for _ in 0..4 {
        if !is_ours(id) {
            return id;
        }
        let next = if is_colourway(id) {
            LIVE_COLOURWAYS.try_read().ok().and_then(|l| l.iter().find(|c| c.id == Some(id)).map(|c| c.parent)).unwrap_or(id)
        } else if is_fur_child(id) {
            LIVE_FUR.try_read().ok().and_then(|l| l.iter().find(|f| f.id == id).map(|f| f.item)).unwrap_or(id)
        } else {
            LIVE_TWINS.try_read().ok().map_or(id, |l| card_item_of(id, &l))
        };
        if next == id {
            break;
        }
        id = next;
    }
    id
}

// ------------------------------------------------------------------------------------------------ when

#[derive(Clone, Copy, Debug, Default)]
pub struct Facts {
    /// The played character is known (not loading).
    pub loaded: bool,
    /// The Villain Wear menu is open (the world is paused: a quiet moment).
    pub menu_open: bool,
    /// A model change is running.
    pub swap_busy: bool,
    pub done: bool,
    pub faulted: bool,
    /// Player eye colour (Lead scope) is active: allow layout verification & eye child creation before F5 opens.
    pub eye_active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Nothing,
    Wait(&'static str),
    Run,
}

/// Once per session, when the game is loaded, no model change runs, and either the menu is open or Lead-scope eye colour is active.
pub fn step(mode: Mode, f: Facts) -> Step {
    if mode == Mode::Off || f.done || f.faulted {
        return Step::Nothing;
    }
    if !f.loaded {
        return Step::Wait("loading");
    }
    if !f.menu_open && !f.eye_active {
        return Step::Wait("menu_closed");
    }
    if f.swap_busy {
        return Step::Wait("model_change_running");
    }
    Step::Run
}

// ------------------------------------------------------------------------------------------------ player eye children

/// Player-only eye colour (owner 12-13: "only touches the player character eye colors"): the player's eye item gets a
/// child of ours with one element, a copy of the chain's default element whose colour texture is the private eye
/// texture (1_3:4821, no NPC head names it), and the dress paths put that child on in place of the eye item. Only the
/// private texture is recoloured, so NPC eyes never change. Ids: the top of our range (twins use the low ids).
pub const EYE_FIRST: u32 = 0xFFFB_00C0;
pub const EYE_LAST: u32 = ADDED_LAST;
// twins take ADDED_FIRST + index for index < MAX_TWINS (method_for): they must stay below the eye range
const _: () = assert!(ADDED_FIRST + MAX_TWINS as u32 <= EYE_FIRST, "twin ids would run into the eye ids");
/// The eyes slot (category) of a human item.
pub const EYE_CATEGORY: u32 = 0xea24_b45e;

pub fn is_eye_child(id: u32) -> bool {
    (EYE_FIRST..=EYE_LAST).contains(&id)
}

/// An eye child that stands in the table (or was refused: `id` None, never retried this session).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveEye {
    pub parent: u32,
    pub id: Option<u32>,
}

pub static LIVE_EYES: std::sync::RwLock<Vec<LiveEye>> = std::sync::RwLock::new(Vec::new());

/// Eye children the cutscene (and any game-composed) outfits swap in: slots of `parent << 32 | body << 8 | (child -
/// EYE_FIRST)`, 0 = empty. Lock-free: read by the game's add-a-piece hook on every piece.
pub const EYE_SWAP_SLOTS: usize = 8;

pub fn eye_swap_pack(parent: u32, body: u8, child: u32) -> u64 {
    (u64::from(parent) << 32) | (u64::from(body) << 8) | u64::from(child.wrapping_sub(EYE_FIRST) & 0xff)
}

/// The eye child that stands for `item` in a piece a game state is given: `item` is a parent in `slots`, its body (0 =
/// any) is the player's `player_body` (1 male, 2 female, 0 unknown = no swap), so the other lead's eye item and every
/// NPC piece stay as they are. Pure.
pub fn eye_swap_of(slots: &[u64], item: u32, player_body: u8) -> Option<u32> {
    if player_body == 0 || item == 0 {
        return None;
    }
    slots.iter().find(|s| **s != 0 && (**s >> 32) as u32 == item && (((**s >> 8) & 0xff) as u8 == 0 || ((**s >> 8) & 0xff) as u8 == player_body)).map(|s| EYE_FIRST + (*s & 0xff) as u32)
}

/// The id for `parent`'s eye child: the one already given, else the lowest of the eye range not handed out (`taken`).
pub fn eye_id(live: &[LiveEye], taken: &[u32], parent: u32) -> Option<u32> {
    if let Some(l) = live.iter().find(|l| l.parent == parent) {
        return l.id;
    }
    (EYE_FIRST..=EYE_LAST).find(|id| !taken.contains(id) && !live.iter().any(|l| l.id == Some(*id)))
}

/// The eye child's element: the first default element up the item's chain (`chain` = each record's elements, the
/// item first), byte for byte, its colour texture (+0x10) set to `texture`.
pub fn eye_element(chain: &[Vec<[u8; ELEM]>], texture: u64) -> Result<[u8; ELEM], &'static str> {
    let e = chain.iter().flatten().find(|b| u32_at(&b[..], 0) == DEFAULT_VAR).ok_or("no_default_eye_element_in_chain")?;
    if u64_at(&e[..], 8) == 0 {
        return Err("eye_element_has_no_drawable");
    }
    if texture == 0 {
        return Err("no_private_texture");
    }
    let mut out = *e;
    out[0x10..0x18].copy_from_slice(&texture.to_le_bytes());
    Ok(out)
}

/// What the dress paths do while a player eye colour is set: each eye item (`is_eye`) with a live child takes it;
/// one without a child goes to the returned wants and stays as it is until the child stands. Refused parents stay.
/// The variation stays the pair's (as colourways).
/// Returns (changed items, wants). Pure.
pub fn apply_eye_children(pairs: &mut [(u32, u32)], is_eye: &dyn Fn(u32) -> bool, live: &[LiveEye]) -> (Vec<u32>, Vec<u32>) {
    let (mut changed, mut wants) = (Vec::new(), Vec::new());
    for (item, _) in pairs.iter_mut() {
        if is_eye_child(*item) || !is_eye(*item) {
            continue;
        }
        match live.iter().find(|l| l.parent == *item) {
            Some(LiveEye { id: Some(id), .. }) => {
                changed.push(*item);
                *item = *id;
            }
            Some(_) => {}
            None => wants.push(*item),
        }
    }
    (changed, wants)
}

// ------------------------------------------------------------------------------------------------ skin-matched extension layers

/// Dynamic skin-matched extension layer children for Lucia, Jason, and any swapped `fr1`/`mr1` model:
/// copies the target ped's live `bodylowers`/`bodyuppers` `(colour, normal, h4c)` or extension-supplied
/// texture/drawable overrides onto a hidden child record of the working base item with zero pack holds.
pub const SKIN_FIRST: u32 = 0xFFFB_3001;
pub const SKIN_LAST: u32 = 0xFFFB_30FF;
pub const BODY_LOWERS_CAT: u32 = 0x4492_5bfd;
pub const BODY_UPPERS_CAT: u32 = 0x3817_131d;
pub const FO1_LOWER_DRAWABLE: u64 = 0x67d9_5e22_aaa3_f03e; // feet_fo1_000_nude_cull

/// Leaf metaped records (`9b098d4e` Lucia eye, `90355d25` Jason eye) carry `tint = 0x00000000` and inherit white
/// (`ffffff00`) from their parent only while `count == 0`. Once our synthetic child carries its own element, a zero
/// tint multiplies the texture pure black — normalize zero tint to white `[0xff, 0xff, 0xff, 0x00]`.
pub fn ensure_white_tint(raw: &mut [u8; REC]) {
    if raw[0x20..0x24] == [0, 0, 0, 0] {
        raw[0x20..0x24].copy_from_slice(&[0xff, 0xff, 0xff, 0x00]);
    }
}

/// Maps any live synthetic child ID (eye, skin, or colourway) back to its original parent item ID so collection
/// dress can safely fall back to the parent if the child is ever refused.
pub fn parent_of_added_child(id: u32) -> Option<u32> {
    if is_eye_child(id) {
        return LIVE_EYES.try_read().ok()?.iter().find(|l| l.id == Some(id)).map(|l| l.parent);
    }
    if is_skin_child(id) {
        return LIVE_SKINS.try_read().ok()?.iter().find(|l| l.id == Some(id)).map(|l| l.key.base);
    }
    if is_colourway(id) {
        return LIVE_COLOURWAYS.try_read().ok()?.iter().find(|l| l.id == Some(id)).map(|l| l.parent);
    }
    if is_fur_child(id) {
        return LIVE_FUR.try_read().ok()?.iter().find(|f| f.id == id).map(|f| f.item);
    }
    None
}

/// True when `worn` wears `item` as one of our children of it (a colourway, eye or skin child, or a child of such a
/// child): the copy shows the item, under another id.
pub fn worn_has_added_child(worn: &[u32], item: u32) -> bool {
    worn.iter().any(|&w| {
        if base_card_of(w) == item {
            return true;
        }
        let p = parent_of_added_child(w);
        p == Some(item) || p.and_then(parent_of_added_child) == Some(item)
    })
}

pub fn is_skin_child(id: u32) -> bool {
    (SKIN_FIRST..=SKIN_LAST).contains(&id)
}

/// True when `worn` satisfies `item` via a live skin-matched child record or resolved extension item.
/// The live skin children as the add-on ABI hands them over.
pub fn live_skin_entries() -> Vec<crate::addon_host::LiveSkinEntry> {
    let Ok(g) = LIVE_SKINS.try_read() else { return Vec::new() };
    g.iter()
        .map(|l| crate::addon_host::LiveSkinEntry {
            base: l.key.base,
            var: l.key.var,
            drawable: l.key.drawable,
            colour: l.key.colour,
            normal: l.key.normal,
            h4c: l.key.h4c,
            child_id: l.id.unwrap_or(0),
        })
        .collect()
}

pub fn worn_has_skin_child(worn: &[u32], item: u32) -> bool {
    if !crate::addon_host::is_loaded() {
        return false;
    }
    let Ok(g) = LIVE_SKINS.try_read() else { return false };
    // one buffer per thread: callers ask item by item over a whole list
    thread_local! {
        static ENTRIES: std::cell::RefCell<Vec<crate::addon_host::LiveSkinEntry>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    ENTRIES.with(|b| {
        let Ok(mut entries) = b.try_borrow_mut() else { return false };
        entries.clear();
        entries.extend(g.iter().map(|l| crate::addon_host::LiveSkinEntry {
            base: l.key.base,
            var: l.key.var,
            drawable: l.key.drawable,
            colour: l.key.colour,
            normal: l.key.normal,
            h4c: l.key.h4c,
            child_id: l.id.unwrap_or(0),
        }));
        drop(g);
        crate::addon_host::worn_satisfies_item(worn, item, &entries)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SkinKey {
    pub base: u32,
    pub var: u32,
    pub drawable: u64,
    pub colour: u64,
    pub normal: u64,
    pub h4c: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveSkin {
    pub key: SkinKey,
    pub id: Option<u32>,
}

pub static LIVE_SKINS: std::sync::RwLock<Vec<LiveSkin>> = std::sync::RwLock::new(Vec::new());

pub fn skin_id(live: &[LiveSkin], taken: &[u32], key: SkinKey) -> Option<u32> {
    if let Some(l) = live.iter().find(|l| l.key == key) {
        return l.id;
    }
    (SKIN_FIRST..=SKIN_LAST).find(|id| !taken.contains(id) && !live.iter().any(|l| l.id == Some(*id)))
}

/// Builds a `DEFAULT_VAR` element for a skin-matched bare-layer child from the base item's parent chain,
/// taking `drawable_ovr` when non-zero else the mesh drawable for `style_var` (falling back to `DEFAULT_VAR`),
/// and substituting `(colour, normal, h4c)`.
pub fn skin_element(
    chain: &[Vec<[u8; ELEM]>],
    style_var: u32,
    drawable_ovr: u64,
    colour: u64,
    normal: u64,
    h4c: u64,
) -> Result<[u8; ELEM], &'static str> {
    let base_el = chain
        .iter()
        .flatten()
        .find(|b| u32_at(&b[..], 0) == DEFAULT_VAR && u64_at(&b[..], 8) != 0)
        .ok_or("no_default_skin_element_in_chain")?;
    let drawable = if drawable_ovr != 0 {
        drawable_ovr
    } else {
        chain
            .iter()
            .flatten()
            .find(|b| u32_at(&b[..], 0) == style_var && u64_at(&b[..], 8) != 0)
            .map(|b| u64_at(&b[..], 8))
            .unwrap_or_else(|| u64_at(&base_el[..], 8))
    };
    if drawable == 0 {
        return Err("skin_element_has_no_drawable");
    }
    if colour == 0 {
        return Err("skin_colour_zero");
    }
    let mut out = *base_el;
    out[0..4].copy_from_slice(&DEFAULT_VAR.to_le_bytes());
    out[0x08..0x10].copy_from_slice(&drawable.to_le_bytes());
    out[0x10..0x18].copy_from_slice(&colour.to_le_bytes());
    if normal != 0 {
        out[0x18..0x20].copy_from_slice(&normal.to_le_bytes());
    }
    if h4c != 0 {
        out[0x20..0x28].copy_from_slice(&h4c.to_le_bytes());
    }
    Ok(out)
}

/// Resolves registered extension cards in `pairs` via `addon_host::resolve_skin_item` into direct rewrites
/// or synthetic skin-matched child records. Returns `(changed_bases, wants)`.
pub fn apply_skin_children(
    pairs: &mut [(u32, u32)],
    lower_skin: Option<(u64, u64, u64)>,
    upper_skin: Option<(u64, u64, u64)>,
    live: &[LiveSkin],
) -> (Vec<u32>, Vec<SkinKey>) {
    apply_skin_children_with(pairs, lower_skin, upper_skin, live, |item, var, lower, upper| {
        crate::addon_host::resolve_skin_item(item, var, lower, upper)
    })
}

pub fn apply_skin_children_with(
    pairs: &mut [(u32, u32)],
    lower_skin: Option<(u64, u64, u64)>,
    upper_skin: Option<(u64, u64, u64)>,
    live: &[LiveSkin],
    resolve: impl Fn(u32, u32, Option<(u64, u64, u64)>, Option<(u64, u64, u64)>) -> Option<crate::addon_host::SkinResolution>,
) -> (Vec<u32>, Vec<SkinKey>) {
    use crate::addon_host::{SKIN_ACTION_CHILD, SKIN_ACTION_REWRITE};
    let (mut changed, mut wants) = (Vec::new(), Vec::new());
    for (item, var) in pairs.iter_mut() {
        let Some(res) = resolve(*item, *var, lower_skin, upper_skin) else { continue };
        match res.action {
            SKIN_ACTION_REWRITE => {
                *item = res.base;
                *var = if res.var == 0 { DEFAULT_VAR } else { res.var };
                changed.push(res.base);
            }
            SKIN_ACTION_CHILD => {
                let key = SkinKey {
                    base: res.base,
                    var: if res.var == 0 { DEFAULT_VAR } else { res.var },
                    drawable: res.drawable,
                    colour: res.colour,
                    normal: res.normal,
                    h4c: res.h4c,
                };
                let fb_var = if res.fallback_var == 0 { DEFAULT_VAR } else { res.fallback_var };
                match live.iter().find(|l| l.key == key) {
                    Some(LiveSkin { id: Some(id), .. }) => {
                        *item = *id;
                        *var = DEFAULT_VAR;
                        changed.push(key.base);
                    }
                    Some(_) => {
                        if res.force_base {
                            *item = key.base;
                            *var = fb_var;
                        }
                    }
                    None => {
                        if !wants.contains(&key) {
                            wants.push(key);
                        }
                        if res.force_base {
                            *item = key.base;
                            *var = fb_var;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    (changed, wants)
}

/// A refusal that only means "not yet": the item's or donor's pack is not in the table yet. Such a twin is asked
/// again when a pack comes in. Pure.
pub fn twin_not_yet(why: &str) -> bool {
    matches!(why, "item_not_in_table" | "donor_not_in_table" | "table_not_built")
}

/// The item table's identity at a build: its record vector and record count. A different pair means a pack came in
/// or went, or the table was rebuilt: the records of ours are read back. Pure.
pub fn table_moved(seen: (u64, u32), now: &TableHdr) -> bool {
    seen != (now.records, now.count)
}

/// Whether a twin still reads back: a child item by its id (key, parent), an element twin by an element with its rig's
/// variation on the item's own record. Pure.
pub fn twin_present(t: &LiveTwin, rec: &Rec, els: &[[u8; ELEM]]) -> bool {
    match t.method {
        Method::ChildItem(id) => rec.key == id && rec.parent == t.item && rec.count >= 1,
        Method::Element => rec.key == t.item && els.iter().filter_map(|e| Elem::parse(e)).any(|e| e.var == t.rig.var()),
    }
}

/// Whether a garment or female fur record still reads back under its id and parent. Pure.
pub fn item_present(rec: &Rec, id: u32, parent: u32) -> bool {
    rec.key == id && rec.parent == parent
}

/// A patched stock record is given the title's bytes back only while it still holds what was written. Pure.
pub fn restore_due(current: &[u8], written: &[u8]) -> bool {
    !current.is_empty() && current == written
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_piece_worn_in_custom_colours_counts_as_worn() {
        let cw = cac_core::colourway::Colourway { palette: 0x1a5e_6fbf, rows: [0xaf, 0xe8, 0xe8] };
        LIVE_COLOURWAYS.write().unwrap().push(LiveColourway { parent: 0x1a63_cd8e, cw, id: Some(COLOURWAY_LAST) });
        assert!(worn_has_added_child(&[0x1234, COLOURWAY_LAST], 0x1a63_cd8e), "the Cat body as its colourway child");
        assert!(!worn_has_added_child(&[0x1234], 0x1a63_cd8e));
        assert!(!worn_has_added_child(&[COLOURWAY_LAST], 0x5424_b945), "another item's child");
        LIVE_COLOURWAYS.write().unwrap().retain(|l| l.id != Some(COLOURWAY_LAST));
    }
    use super::*;

    #[test]
    fn eye_children_take_the_top_of_our_range_and_keep_clear_of_twins() {
        assert!(is_added(EYE_FIRST) && is_added(EYE_LAST) && !is_eye_child(NEW_ID) && !is_colourway(EYE_FIRST));
        let live = [LiveEye { parent: 1, id: Some(EYE_FIRST) }, LiveEye { parent: 2, id: None }];
        assert_eq!(eye_id(&live, &[EYE_FIRST, EYE_FIRST + 1], 1), Some(EYE_FIRST));
        assert_eq!(eye_id(&live, &[EYE_FIRST, EYE_FIRST + 1], 2), None, "refused: never retried");
        assert_eq!(eye_id(&live, &[EYE_FIRST, EYE_FIRST + 1], 3), Some(EYE_FIRST + 2));
    }

    #[test]
    fn the_eye_element_is_the_chains_default_with_the_private_texture() {
        let mut other = [0u8; ELEM];
        other[0..4].copy_from_slice(&HAT_VAR.to_le_bytes());
        let mut dflt = [0u8; ELEM];
        dflt[0..4].copy_from_slice(&DEFAULT_VAR.to_le_bytes());
        dflt[8..16].copy_from_slice(&0x1234u64.to_le_bytes());
        dflt[0x10..0x18].copy_from_slice(&0x1766u64.to_le_bytes());
        dflt[0x18] = 0x77;
        let chain = vec![Vec::new(), vec![other, dflt]];
        let e = eye_element(&chain, 0xbee1).unwrap();
        let p = Elem::parse(&e).unwrap();
        assert_eq!((p.var, p.drawable, p.colour, e[0x18]), (DEFAULT_VAR, 0x1234, 0xbee1, 0x77));
        assert_eq!(eye_element(&[vec![other]], 0xbee1), Err("no_default_eye_element_in_chain"));
        assert_eq!(eye_element(&chain, 0), Err("no_private_texture"));
    }

    #[test]
    fn eye_swap_is_for_the_players_body_only() {
        let a = eye_swap_pack(0x9b098d4e, 2, EYE_FIRST + 1);
        let b = eye_swap_pack(0x9035_5d25, 1, EYE_FIRST + 2);
        let slots = [a, b, 0];
        assert_eq!(eye_swap_of(&slots, 0x9b098d4e, 2), Some(EYE_FIRST + 1));
        assert_eq!(eye_swap_of(&slots, 0x9b098d4e, 1), None, "the other lead is the player: his eyes are not hers");
        assert_eq!(eye_swap_of(&slots, 0x9035_5d25, 1), Some(EYE_FIRST + 2));
        assert_eq!(eye_swap_of(&slots, 0x1234, 2), None, "no NPC piece");
        assert_eq!(eye_swap_of(&slots, 0x9b098d4e, 0), None, "player unknown");
        assert_eq!(eye_swap_of(&[eye_swap_pack(7, 0, EYE_FIRST)], 7, 1), Some(EYE_FIRST), "body 0 = any");
        assert_eq!(eye_swap_of(&[0], 0, 1), None);
    }

    #[test]
    fn only_eye_items_with_a_live_child_are_swapped() {
        let live = [LiveEye { parent: 0xe1, id: Some(EYE_FIRST) }, LiveEye { parent: 0xe3, id: None }];
        let is_eye = |i: u32| matches!(i, 0xe1 | 0xe2 | 0xe3);
        let mut pairs = [(0xe1, 5), (0xa, 1), (0xe2, 0), (0xe3, 0), (EYE_FIRST + 1, 0)];
        let (changed, wants) = apply_eye_children(&mut pairs, &is_eye, &live);
        assert_eq!(changed, [0xe1]);
        assert_eq!(wants, [0xe2]);
        assert_eq!(pairs, [(EYE_FIRST, 5), (0xa, 1), (0xe2, 0), (0xe3, 0), (EYE_FIRST + 1, 0)]);
    }
    use cac_core::Gender;

    /// 840d4b5a element 0 as the file has it from the var on (file +0x2c..+0x58), the rest zero.
    fn donor_elem_real() -> [u8; ELEM] {
        let h = "901ce244000000002d662ead26a7fb9daee7a5996f61e21a0c5202baa863a75d015b4801dde8348901000000";
        let mut e = [0u8; ELEM];
        for i in 0..h.len() / 2 {
            e[i] = u8::from_str_radix(&h[2 * i..2 * i + 2], 16).unwrap();
        }
        e
    }

    #[test]
    fn mode_defaults_off_and_parses() {
        assert_eq!(parse_mode("").0, Mode::Off);
        assert_eq!(parse_mode("add_items = dump\n").0, Mode::Dump);
        assert_eq!(parse_mode("ADD_ITEMS = On # x\n").0, Mode::On);
        let (m, w) = parse_mode("add_items = yes\n");
        assert_eq!(m, Mode::Off);
        assert!(w.is_some());
    }

    #[test]
    fn real_records_decode() {
        let b = Rec::parse(&FILE_REC_BEACHY).unwrap();
        assert_eq!((b.key, b.parent, b.cap, b.count, b.elems, b.category, b.tint, b.tag_count), (BEACHY, BEACHY_PARENT, 0, 0, 0, 0x864b03ae, 0x00ffffff, 4));
        let p = Rec::parse(&FILE_REC_BEACHY_PARENT).unwrap();
        assert_eq!((p.key, p.parent, p.count, p.category, p.palette), (BEACHY_PARENT, 0, 6, 0x864b03ae, 0xa7c8d8e0));
        let d = Rec::parse(&FILE_REC_DONOR).unwrap();
        assert_eq!((d.key, d.count, d.category), (DONOR, 4, 0x864b03ae));
        let m = Rec::parse(&FILE_REC_MIXED).unwrap();
        assert_eq!((m.key, m.count, m.category), (MIXED, 6, 0xeabe0032));
        // the mixed record: fr1 default, mr1 for the other five (DN s1.3)
        assert_ne!(FILE_ELEMS_MIXED[0].drawable, FILE_ELEMS_MIXED[1].drawable);
        assert!(FILE_ELEMS_MIXED[1..].iter().all(|e| e.drawable == FILE_ELEMS_MIXED[1].drawable));
        assert_eq!(FILE_ELEMS_BEACHY_PARENT[0].drawable, 0xeddbdd0766d3476c);
        for (id, _, rec, els) in DUMPED {
            let r = Rec::parse(rec).unwrap();
            assert_eq!(r.key, id);
            assert_eq!(r.count as usize, els.len());
        }
        // our rig vars are no var of any dumped record
        for (.., els) in DUMPED {
            assert!(els.iter().all(|e| e.var != VAR_MR1 && e.var != VAR_FR1));
        }
    }

    #[test]
    fn live_equal_to_file_passes_and_a_difference_fails() {
        let live = Rec::parse(&FILE_REC_DONOR).unwrap();
        assert!(check_record(&live, &FILE_REC_DONOR).iter().all(Check::ok));
        let mut moved = live;
        moved.parent = 1;
        assert!(check_record(&moved, &FILE_REC_DONOR).iter().any(|c| c.what == "parent" && !c.ok()));
        let e = Elem::parse(&donor_elem_real()).unwrap();
        assert_eq!((e.var, e.drawable, e.b28), (DEFAULT_VAR, FILE_ELEMS_DONOR[0].drawable, 1));
        assert!(check_elements(&[e], &FILE_ELEMS_DONOR[..1]).iter().all(Check::ok));
        // the parser's file offsets read as memory (var at +0x2c) fail: the dump tells the two layouts apart
        let mut shifted = [0u8; ELEM];
        shifted[0x2c..].copy_from_slice(&donor_elem_real()[..ELEM - 0x2c]);
        assert!(!check_elements(&[Elem::parse(&shifted).unwrap()], &FILE_ELEMS_DONOR[..1]).iter().all(Check::ok));
        assert!(!check_elements(&[e], FILE_ELEMS_DONOR).iter().all(Check::ok));
    }

    #[test]
    fn layout_needs_every_record_found_and_matching() {
        let r = Rec::parse(&FILE_REC_BEACHY).unwrap();
        let ok = Seen { rec: Some(r), checks: check_record(&r, &FILE_REC_BEACHY), ..Default::default() };
        assert!(layout_verified(&[(BEACHY, &ok)]).is_ok());
        assert_eq!(layout_verified(&[(BEACHY, &ok), (DONOR, &Seen::default())]), Err("record_840d4b5a_not_found".into()));
        let mut bad = ok.clone();
        bad.checks.push(Check { what: "e0.drawable".into(), live: 1, file: 2 });
        assert!(layout_verified(&[(BEACHY, &bad)]).unwrap_err().contains("e0.drawable"));
    }

    #[test]
    fn twin_element_is_the_donors_with_the_rig_var() {
        let mut hat = donor_elem_real();
        hat[0..4].copy_from_slice(&HAT_VAR.to_le_bytes());
        let want = file_drawable(DONOR, DEFAULT_VAR);
        assert_eq!(want, Some(0x9dfba726ad2e662d));
        let e = build_element(&[hat, donor_elem_real()], DEFAULT_VAR, VAR_MR1, want).unwrap();
        assert_eq!(u32::from_le_bytes(e[0..4].try_into().unwrap()), VAR_MR1);
        assert_eq!(e[4..], donor_elem_real()[4..]);
        assert_eq!(build_element(&[hat], DEFAULT_VAR, VAR_MR1, want), Err("donor_has_no_such_element"));
        let mut wrong = donor_elem_real();
        wrong[8] ^= 1;
        assert_eq!(build_element(&[wrong], DEFAULT_VAR, VAR_MR1, want), Err("donor_drawable_differs_from_file"));
        assert!(build_element(&[wrong], DEFAULT_VAR, VAR_MR1, None).is_ok());
    }

    #[test]
    fn beachy_takes_the_element_method_and_a_base_record_the_child() {
        let beachy = Rec::parse(&FILE_REC_BEACHY).unwrap();
        assert_eq!(method_for(&beachy, 0), Method::Element);
        assert!(element_write_ok(&beachy, false).is_ok());
        assert_eq!(element_write_ok(&beachy, true), Err("rig_var_already_in_chain"));
        let base = Rec::parse(&FILE_REC_BEACHY_PARENT).unwrap();
        assert_eq!(method_for(&base, 2), Method::ChildItem(ADDED_FIRST + 2));
        assert_eq!(element_write_ok(&base, false), Err("record_owns_elements"));
        let after = Rec { cap: 1, count: 1, elems: 0x7000_0000, ..beachy };
        let mut el = Elem::parse(&donor_elem_real()).unwrap();
        el.var = VAR_MR1;
        assert_eq!(verify_element_write(&after, Some(&el), VAR_MR1, 0x9dfba726ad2e662d, 0x7000_0000), Ok(()));
        assert_eq!(verify_element_write(&after, Some(&el), VAR_MR1, 0x9dfba726ad2e662d, 0x7000_0008), Err("record_fields_differ"));
        assert_eq!(verify_element_write(&after, None, VAR_MR1, 0x9dfba726ad2e662d, 0x7000_0000), Err("element_unreadable"));
    }

    #[test]
    fn child_record_is_the_items_with_new_key_and_one_element() {
        let src = build_child_record(&FILE_REC_BEACHY, NEW_ID, 0x1234_5678_9000).unwrap();
        let r = Rec::parse(&src).unwrap();
        assert_eq!((r.key, r.parent, r.cap, r.count, r.elems), (NEW_ID, BEACHY, 1, 1, 0x1234_5678_9000));
        assert_eq!(src[0x18..], FILE_REC_BEACHY[0x18..]);
        assert_eq!(build_child_record(&FILE_REC_BEACHY, BEACHY, 1), Err("id_not_in_our_range"));
        assert_eq!(build_child_record(&FILE_REC_BEACHY, NEW_ID, 0), Err("no_element_buffer"));
        let d = 0x9dfba726ad2e662d;
        let mut live = r;
        live.elems = 0x6000_0000;
        let e = Elem::parse(&donor_elem_real()).unwrap();
        assert_eq!(id_state(None, NEW_ID, BEACHY, d), IdState::Free);
        assert_eq!(id_state(Some((&live, Some(&e))), NEW_ID, BEACHY, d), IdState::Ours);
        assert_eq!(id_state(Some((&Rec::parse(&FILE_REC_DONOR).unwrap(), None)), NEW_ID, BEACHY, d), IdState::Foreign);
        assert_eq!(verify_child(&live, Some(&e), &src, d), Ok(()));
        assert_eq!(verify_child(&Rec { elems: 0x1234_5678_9000, ..live }, Some(&e), &src, d), Err("element_array_not_copied"));
        assert_eq!(verify_child(&Rec { parent: 0, ..live }, Some(&e), &src, d), Err("parent_differs"));
    }

    #[test]
    fn added_ids_are_in_our_range_only() {
        assert!(is_added(NEW_ID) && is_added(ADDED_LAST));
        assert!(!is_added(0xFFFB_75BB) && !is_added(0xFFFB_BFDB) && !is_added(BEACHY));
        for (id, ..) in DUMPED {
            assert!(!is_added(id));
        }
    }

    #[test]
    fn room_only_without_any_move_or_rehash() {
        let ok = TableHdr { cap: 35_000, count: 19_900, records: 0x1000_0000, groups: 2048, used: 19_900, index: 0x2000_0000, built: 1 };
        assert_eq!(ok.rehash_at(), 28_508);
        assert!(ok.room_for_one().is_ok());
        assert_eq!(TableHdr { count: 35_000, ..ok }.room_for_one(), Err("no_free_capacity"));
        assert_eq!(TableHdr { used: 28_508, ..ok }.room_for_one(), Err("index_would_rehash"));
        assert_eq!(TableHdr { built: 0, ..ok }.room_for_one(), Err("table_not_built"));
        assert!(TableHdr { cap: 40_000, ..ok }.room_for_one().is_ok(), "another mod enlarged the table");
        assert!(TableHdr { cap: 40_000, count: 36_000, groups: 4096, used: 36_000, ..ok }.room_for_one().is_ok());
        assert_eq!(TableHdr { groups: 3000, ..ok }.room_for_one(), Err("index_groups_implausible"));
        let mut raw = [0u8; TABLE];
        raw[8..12].copy_from_slice(&35_000u32.to_le_bytes());
        raw[0xc..0x10].copy_from_slice(&19_900u32.to_le_bytes());
        raw[0x18..0x1c].copy_from_slice(&2048u32.to_le_bytes());
        raw[0x28] = 1;
        let h = TableHdr::parse(&raw).unwrap();
        assert_eq!((h.cap, h.count, h.groups, h.built), (35_000, 19_900, 2048, 1));
    }

    #[test]
    fn one_card_picks_the_variation_by_body() {
        let none = |_: u32| None;
        let live = [LiveTwin { item: BEACHY, rig: Rig::Mr1, method: Method::Element }];
        let look = vec![(BEACHY, DEFAULT_VAR), (0x1111_1111, DEFAULT_VAR)];
        // Jason / male models: the added mr1 variation
        let mut p = look.clone();
        assert_eq!(apply_twins(&mut p, Some(Gender::Male), &live, &none), vec![BEACHY]);
        assert_eq!(p, vec![(BEACHY, VAR_MR1), (0x1111_1111, DEFAULT_VAR)]);
        // Lucia: the item's own fr1 default
        let mut p = look.clone();
        assert!(apply_twins(&mut p, Some(Gender::Female), &live, &none).is_empty());
        assert_eq!(p, look);
        // unknown body: unchanged
        let mut p = look.clone();
        assert!(apply_twins(&mut p, None, &live, &none).is_empty());
        assert_eq!(p, look);
        // a hat variant or a chosen variation is left alone
        let mut p = vec![(BEACHY, HAT_VAR)];
        apply_twins(&mut p, Some(Gender::Male), &live, &none);
        assert_eq!(p, vec![(BEACHY, HAT_VAR)]);
        // nothing live: unchanged
        let mut p = look.clone();
        assert!(apply_twins(&mut p, Some(Gender::Male), &[], &none).is_empty());
        // the fallback: the same card dresses the hidden child id on the twin's body
        let child = [LiveTwin { item: BEACHY, rig: Rig::Mr1, method: Method::ChildItem(NEW_ID) }];
        let mut p = look.clone();
        apply_twins(&mut p, Some(Gender::Male), &child, &none);
        assert_eq!(p[0], (NEW_ID, DEFAULT_VAR));
        assert_eq!(card_item_of(NEW_ID, &child), BEACHY);
        assert_eq!(card_item_of(0x1111_1111, &child), 0x1111_1111);
        // an fr1 twin (fur on Lucia) is the mirror case
        let fur = [LiveTwin { item: 0x2222_2222, rig: Rig::Fr1, method: Method::Element }];
        let mut p = vec![(0x2222_2222, DEFAULT_VAR)];
        apply_twins(&mut p, Some(Gender::Female), &fur, &none);
        assert_eq!(p, vec![(0x2222_2222, VAR_FR1)]);
        let mut p = vec![(0x2222_2222, DEFAULT_VAR)];
        apply_twins(&mut p, Some(Gender::Male), &fur, &none);
        assert_eq!(p, vec![(0x2222_2222, DEFAULT_VAR)]);
    }

    #[test]
    fn colourways_behind_one_card_inherit_a_base_twin() {
        // fur suit base b with colourway children c1, c2 (0 elements each); the fr1 twin element sits on the base
        let (b, c1, c2, other) = (0x3000_0000u32, 0x3000_0001u32, 0x3000_0002u32, 0x4000_0000u32);
        let parent = move |i: u32| match i {
            x if x == c1 || x == c2 => Some(b),
            x if x == b => Some(0),
            _ => None,
        };
        let live = [LiveTwin { item: b, rig: Rig::Fr1, method: Method::Element }];
        let mut p = vec![(c1, DEFAULT_VAR), (c2, DEFAULT_VAR), (b, DEFAULT_VAR), (other, DEFAULT_VAR)];
        assert_eq!(apply_twins(&mut p, Some(Gender::Female), &live, &parent), vec![c1, c2, b]);
        assert_eq!(p, vec![(c1, VAR_FR1), (c2, VAR_FR1), (b, VAR_FR1), (other, DEFAULT_VAR)]);
        // male bodies keep each colourway's own default
        let mut p = vec![(c1, DEFAULT_VAR)];
        assert!(apply_twins(&mut p, Some(Gender::Male), &live, &parent).is_empty());
        // a child-item fallback on the base does not stand for its colourways
        let child = [LiveTwin { item: b, rig: Rig::Fr1, method: Method::ChildItem(NEW_ID) }];
        let mut p = vec![(c1, DEFAULT_VAR), (b, DEFAULT_VAR)];
        apply_twins(&mut p, Some(Gender::Female), &child, &parent);
        assert_eq!(p, vec![(c1, DEFAULT_VAR), (NEW_ID, DEFAULT_VAR)]);
        // Beachy: the twin on 935c3e48 itself, its parent never consulted for it
        let beachy = [LiveTwin { item: BEACHY, rig: Rig::Mr1, method: Method::Element }];
        let par = |i: u32| (i == BEACHY).then_some(BEACHY_PARENT);
        assert_eq!(twin_for(BEACHY, Rig::Mr1, &beachy, &par), Some(beachy[0]));
        assert_eq!(twin_for(BEACHY_PARENT, Rig::Mr1, &beachy, &par), None);
        // a looping chain ends
        let lp = |i: u32| Some(i ^ 1);
        assert_eq!(twin_for(0x10, Rig::Mr1, &beachy, &lp), None);
    }

    #[test]
    fn twins_file_adds_rows_after_the_proof() {
        let (t, w) = parse_twins("# fur\n7fe398da\t918a3c27\tfr1\n935c3e48 840d4b5a mr1\nbad line\nabc def mr2\n6df7e091 0x1a2b3c4d FR1 4c281f72\n");
        assert_eq!(t[0], DEFAULT_TWINS[0]);
        assert_eq!(t.len(), 3);
        assert_eq!(t[1], TwinSpec { item: 0x7fe398da, donor: 0x918a3c27, donor_var: DEFAULT_VAR, rig: Rig::Fr1 });
        assert_eq!(t[2], TwinSpec { item: 0x6df7e091, donor: 0x1a2b3c4d, donor_var: 0x4c281f72, rig: Rig::Fr1 });
        assert_eq!(w.len(), 2);
        assert_eq!(parse_twins("").0, DEFAULT_TWINS.to_vec());
    }

    #[test]
    fn runs_once_with_the_menu_open() {
        let f = Facts { loaded: true, menu_open: true, ..Default::default() };
        assert_eq!(step(Mode::Off, f), Step::Nothing);
        assert_eq!(step(Mode::Dump, f), Step::Run);
        assert_eq!(step(Mode::On, Facts { loaded: false, ..f }), Step::Wait("loading"));
        assert_eq!(step(Mode::On, Facts { menu_open: false, ..f }), Step::Wait("menu_closed"));
        assert_eq!(step(Mode::On, Facts { menu_open: false, eye_active: true, ..f }), Step::Run);
        assert_eq!(step(Mode::On, Facts { swap_busy: true, ..f }), Step::Wait("model_change_running"));
        assert_eq!(step(Mode::On, Facts { done: true, ..f }), Step::Nothing);
        assert_eq!(step(Mode::On, Facts { faulted: true, ..f }), Step::Nothing);
    }

    fn apex_rec() -> [u8; REC] {
        let mut b = [0u8; REC];
        b[0..4].copy_from_slice(&0x6df7_e091u32.to_le_bytes());
        b[8..12].copy_from_slice(&2u32.to_le_bytes());
        b[0xc..0x10].copy_from_slice(&2u32.to_le_bytes());
        b[0x10..0x18].copy_from_slice(&0x1234_5000u64.to_le_bytes());
        b[0x18..0x1c].copy_from_slice(&0x0e00_00d7u32.to_le_bytes());
        b[0x1c..0x20].copy_from_slice(&0x1a5e_6fbfu32.to_le_bytes());
        b[0x20..0x24].copy_from_slice(&[0, 0, 0, 0xff]);
        b[0x24..0x28].copy_from_slice(&0xbeea_0032u32.to_le_bytes());
        b
    }

    fn cw(rows: [u8; 3]) -> cac_core::colourway::Colourway {
        cac_core::colourway::Colourway { palette: 0x1a5e_6fbf, rows }
    }

    #[test]
    fn colourway_id_choice() {
        let a = cw([0x39, 0x06, 0]);
        let b = cw([0xe9, 0xe8, 0]);
        assert_eq!(colourway_id(&[], &[], 0x6df7e091, a), Some(COLOURWAY_FIRST));
        let live = [LiveColourway { parent: 0x6df7e091, cw: a, id: Some(COLOURWAY_FIRST) }];
        assert_eq!(colourway_id(&live, &[COLOURWAY_FIRST], 0x6df7e091, a), Some(COLOURWAY_FIRST), "cached per session");
        assert_eq!(colourway_id(&live, &[COLOURWAY_FIRST], 0x6df7e091, b), Some(COLOURWAY_FIRST + 1));
        assert_eq!(colourway_id(&live, &[COLOURWAY_FIRST, COLOURWAY_FIRST + 1], 0xFFFB_0002, a), Some(COLOURWAY_FIRST + 2), "same colours on the fr1 twin: own child");
        let refused = [LiveColourway { parent: 1, cw: a, id: None }];
        assert_eq!(colourway_id(&refused, &[COLOURWAY_FIRST], 1, a), None, "refused: never retried");
        let all: Vec<u32> = (COLOURWAY_FIRST..=COLOURWAY_LAST).collect();
        assert_eq!(colourway_id(&[], &all, 1, a), None);
        assert!(is_colourway(0xFFFB_2001) && !is_colourway(ADDED_FIRST) && !is_colourway(VAR_MR1) && !is_added(COLOURWAY_FIRST));
    }

    #[test]
    fn colourway_record_build_and_checks() {
        let p = apex_rec();
        let a = cw([0x39, 0x06, 0]);
        let out = build_colourway_record(&p, COLOURWAY_FIRST, 0x6df7e091, a).unwrap();
        let r = Rec::parse(&out).unwrap();
        assert_eq!((r.key, r.parent, r.cap, r.count, r.elems), (COLOURWAY_FIRST, 0x6df7e091, 0, 0, 0), "no elements");
        assert_eq!((r.palette, r.tint.to_le_bytes()), (0x1a5e6fbf, [0x39, 0x06, 0, 0xff]), "rows set, byte 3 kept");
        assert_eq!(&out[0x18..0x1c], &p[0x18..0x1c]);
        assert_eq!(&out[0x24..], &p[0x24..], "the rest is the parent's");
        assert_eq!(build_colourway_record(&p, ADDED_FIRST, 0x6df7e091, a), Err("id_not_in_colourway_range"));
        assert_eq!(build_colourway_record(&p, COLOURWAY_FIRST, 0x918a3c27, a), Err("parent_key_differs"));
        assert_eq!(build_colourway_record(&p, COLOURWAY_FIRST, 0x6df7e091, cac_core::colourway::Colourway { palette: 0xa7c8d8e0, rows: [1, 1, 1] }), Err("palette_differs_from_parent"));
        let mut flat = p;
        flat[0x1c..0x20].fill(0);
        assert_eq!(build_colourway_record(&flat, COLOURWAY_FIRST, 0x6df7e091, a), Err("parent_not_zone_tinted"));
        assert_eq!(colourway_id_state(None, &out), IdState::Free);
        assert_eq!(colourway_id_state(Some(&r), &out), IdState::Ours);
        assert_eq!(colourway_id_state(Some(&Rec::parse(&p).unwrap()), &out), IdState::Foreign);
        assert_eq!(verify_colourway(&r, &out), Ok(()));
        let mut bad = r;
        bad.tint = 0xff00_0000;
        assert_eq!(verify_colourway(&bad, &out), Err("palette_or_rows_differ"));
        bad = r;
        bad.count = 1;
        assert_eq!(verify_colourway(&bad, &out), Err("count_not_zero"));
    }

    #[test]
    fn colourway_skips_name_why_a_pair_stays_plain() {
        use cac_core::colourway::{ColourwayBook, Lead};
        let a = cw([0xeb, 0x06, 0x06]);
        let mut book = ColourwayBook::new();
        book.set(Lead::Lucia, 0x1a63cd8e, Some(a));
        let pairs = [(0xFFFB_4001, 0), (0x5424b945, 0)];
        let cards = [0x1a63cd8e, 0x5424b945];
        assert_eq!(colourway_skips(&pairs, &cards, Some(Lead::Lucia), &book, &[]), vec![(0x1a63cd8e, 0xFFFB_4001, "child_not_added_yet")]);
        let refused = [LiveColourway { parent: 0xFFFB_4001, cw: a, id: None }];
        assert_eq!(colourway_skips(&pairs, &cards, Some(Lead::Lucia), &book, &refused)[0].2, "refused_earlier");
        let done = [LiveColourway { parent: 0xFFFB_4001, cw: a, id: Some(COLOURWAY_FIRST) }];
        assert!(colourway_skips(&pairs, &cards, Some(Lead::Lucia), &book, &done).is_empty());
        assert!(colourway_skips(&pairs, &cards, None, &book, &[]).is_empty());
    }

    #[test]
    fn colourway_per_lead_dress() {
        use cac_core::colourway::{ColourwayBook, Lead};
        let (a, b) = (cw([0x39, 0x06, 0]), cw([0xe9, 0xe8, 0]));
        let mut book = ColourwayBook::new();
        book.set(Lead::Jason, 0x6df7e091, Some(a));
        book.set(Lead::Lucia, 0x6df7e091, Some(b));
        // Lucia's pair is already twin-applied (child 0xFFFB0002); the card stays 6df7e091
        let live = [
            LiveColourway { parent: 0x6df7e091, cw: a, id: Some(COLOURWAY_FIRST) },
            LiveColourway { parent: 0xFFFB_0002, cw: b, id: Some(COLOURWAY_FIRST + 1) },
        ];
        let cards = [0x6df7e091, 0x918a3c27];
        let mut j = [(0x6df7e091, DEFAULT_VAR), (0x918a3c27, DEFAULT_VAR)];
        assert_eq!(apply_colourways(&mut j, &cards, Some(Lead::Jason), &book, &live), (vec![0x6df7e091], vec![]));
        assert_eq!(j[0].0, COLOURWAY_FIRST);
        assert_eq!(j[1].0, 0x918a3c27, "no colourway: the item itself");
        let mut l = [(0xFFFB_0002, DEFAULT_VAR), (0x918a3c27, DEFAULT_VAR)];
        assert_eq!(apply_colourways(&mut l, &cards, Some(Lead::Lucia), &book, &live).0, vec![0x6df7e091]);
        assert_eq!(l[0].0, COLOURWAY_FIRST + 1, "Lucia's child sits under the fr1 twin");
        // not added yet: wanted once, the pair unchanged (black)
        let mut n = [(0x6df7e091, DEFAULT_VAR), (0x6df7e091, DEFAULT_VAR)];
        let (c, w) = apply_colourways(&mut n, &[0x6df7e091, 0x6df7e091], Some(Lead::Jason), &book, &[]);
        assert_eq!((c, w), (vec![], vec![(0x6df7e091, a)]));
        assert_eq!(n[0].0, 0x6df7e091);
        // an NPC (no lead) is never changed
        let mut npc = [(0x6df7e091, DEFAULT_VAR)];
        assert_eq!(apply_colourways(&mut npc, &cards, None, &book, &live), (vec![], vec![]));
        assert_eq!(npc[0].0, 0x6df7e091);
    }
    #[test]
    fn colour_fields_do_not_block_layout() {
        let mut r = Rec::parse(&FILE_REC_BEACHY).unwrap();
        r.palette = 0xa7c8_d8e0;
        r.tint = 0;
        let s = Seen { rec: Some(r), checks: check_record(&r, &FILE_REC_BEACHY), ..Default::default() };
        assert!(layout_verified(&[(BEACHY, &s)]).is_ok());
        r.parent ^= 1;
        let s = Seen { rec: Some(r), checks: check_record(&r, &FILE_REC_BEACHY), ..Default::default() };
        assert!(layout_verified(&[(BEACHY, &s)]).is_err());
    }

    #[test]
    fn ensure_white_tint_fixes_leaf_zero_tint_and_addon_child_cloning() {
        let mut raw = [0u8; REC];
        ensure_white_tint(&mut raw);
        assert_eq!(&raw[0x20..0x24], &[0xff, 0xff, 0xff, 0x00]);
        let mut non_zero = [0u8; REC];
        non_zero[0x20..0x24].copy_from_slice(&[0x11, 0x22, 0x33, 0x00]);
        ensure_white_tint(&mut non_zero);
        assert_eq!(&non_zero[0x20..0x24], &[0x11, 0x22, 0x33, 0x00]);

        const ANCHOR: u32 = 0x1111_2222;
        const VIRT_A: u32 = 0xfffb_9001;
        const VIRT_B: u32 = 0xfffb_9002;
        let resolver = |item: u32, _var: u32, _lo: Option<(u64, u64, u64)>, _up: Option<(u64, u64, u64)>| {
            match item {
                VIRT_A | VIRT_B => Some(crate::addon_host::SkinResolution {
                    action: crate::addon_host::SKIN_ACTION_CHILD,
                    force_base: true,
                    base: ANCHOR,
                    var: DEFAULT_VAR,
                    fallback_var: DEFAULT_VAR,
                    drawable: u64::from(item),
                    colour: 0xaa00 + u64::from(item & 0xff),
                    normal: 0xbb00,
                    h4c: 0xcc00,
                }),
                _ => None,
            }
        };

        let mut pairs = [(VIRT_A, DEFAULT_VAR), (VIRT_B, DEFAULT_VAR)];
        let (changed, wants) = apply_skin_children_with(&mut pairs, None, None, &[], resolver);
        assert!(changed.is_empty());
        assert_eq!(wants.len(), 2);
        assert!(wants.iter().all(|w| w.base == ANCHOR && w.normal == 0xbb00 && w.h4c == 0xcc00));
        assert!(pairs.iter().all(|(i, v)| *i == ANCHOR && *v == DEFAULT_VAR));

        let live: Vec<LiveSkin> = wants
            .iter()
            .enumerate()
            .map(|(k, &key)| LiveSkin { key, id: Some(SKIN_FIRST + k as u32) })
            .collect();
        let mut pairs2 = [(VIRT_A, DEFAULT_VAR), (VIRT_B, DEFAULT_VAR)];
        let (changed2, wants2) = apply_skin_children_with(&mut pairs2, None, None, &live, resolver);
        assert!(wants2.is_empty());
        assert_eq!(changed2.len(), 2);
        assert_eq!(pairs2[0].0, SKIN_FIRST);
        assert_eq!(pairs2[1].0, SKIN_FIRST + 1);
    }

    fn fur_elem(var: u32, drawable: u64) -> [u8; ELEM] {
        let mut e = [0u8; ELEM];
        e[0..4].copy_from_slice(&var.to_le_bytes());
        e[8..16].copy_from_slice(&drawable.to_le_bytes());
        e[0x10..0x18].copy_from_slice(&0x77u64.to_le_bytes());
        e
    }

    const MASK_M: u64 = 0xc94b_809d_278e_62d5;
    const MASK_F: u64 = 0x1111_2222_3333_4444;

    #[test]
    fn a_female_fur_item_names_the_copy_in_every_element_that_named_the_male_model() {
        let own = [fur_elem(DEFAULT_VAR, MASK_M), fur_elem(0x1234, MASK_M), fur_elem(HAT_VAR, 0xabc)];
        let f = fur_elements(&own, &[(MASK_M, MASK_F)]).unwrap();
        assert_eq!(f.len(), 3, "every variation comes along");
        let d: Vec<u64> = f.iter().map(|e| Elem::parse(e).unwrap().drawable).collect();
        assert_eq!(d, [MASK_F, MASK_F, 0xabc]);
        assert_eq!(&f[0][0x10..], &own[0][0x10..], "everything but the model is the item's");
        assert!(fur_elements(&[fur_elem(DEFAULT_VAR, 0xabc)], &[(MASK_M, MASK_F)]).is_none(), "not a fur item");
    }

    #[test]
    fn parents_get_their_female_item_before_the_items_that_inherit_from_them() {
        // (key, parent, owns elements, names a male fur model)
        let recs = [(0x30, 0x20, false, false, false), (0x20, 0x10, false, false, false), (0x10, 0x01, true, true, false), (0x40, 0x01, false, false, false), (COLOURWAY_FIRST, 0x10, false, false, false)];
        let plan = fur_plan(&recs);
        assert_eq!(plan, vec![(0x10, FurKind::Owns), (0x20, FurKind::Inherits(0x10)), (0x30, FurKind::Inherits(0x20))]);
    }

    #[test]
    fn pack_shoes_with_colour_only_elements_get_a_female_item_under_their_parents() {
        // 07e75ff4 / 8c896b7a: own element(s), drawable 0, parent 7c92e429 (the fur shoe). Run 12-19: no female item, Lucia's shoes missing.
        let recs = [(0x7c92_e429, 0x01, true, true, false), (0x07e7_5ff4, 0x7c92_e429, true, false, true), (0x50, 0x7c92_e429, true, false, false), (0x60, 0x7c92_e429, true, true, true)];
        let plan = fur_plan(&recs);
        assert!(plan.contains(&(0x07e7_5ff4, FurKind::OwnsBare(0x7c92_e429))));
        assert!(!plan.iter().any(|p| p.0 == 0x50), "an own model that is no fur model stays as it is");
        assert!(plan.contains(&(0x60, FurKind::Owns)), "naming a fur model wins");
    }

    #[test]
    fn only_the_female_body_wears_the_female_fur_items_and_in_every_variation() {
        let live = [LiveFur { item: 0xc698_79c5, id: FUR_FIRST }];
        let mut p = vec![(0xc698_79c5, 0x1234), (0x5555, DEFAULT_VAR)];
        assert_eq!(apply_fur(&mut p, Some(cac_core::Gender::Female), &live), vec![0xc698_79c5]);
        assert_eq!(p, vec![(FUR_FIRST, 0x1234), (0x5555, DEFAULT_VAR)]);
        for body in [Some(cac_core::Gender::Male), Some(cac_core::Gender::Any), None] {
            let mut p = vec![(0xc698_79c5, DEFAULT_VAR)];
            assert!(apply_fur(&mut p, body, &live).is_empty());
            assert_eq!(p[0].0, 0xc698_79c5, "{body:?} keeps the title's item");
        }
    }

    #[test]
    fn the_female_fur_record_is_the_items_own_under_our_id() {
        let mut item = [0u8; REC];
        item[0..4].copy_from_slice(&0xc698_79c5u32.to_le_bytes());
        item[4..8].copy_from_slice(&0x0101_0101u32.to_le_bytes());
        item[0x1c..0x20].copy_from_slice(&0xa7c8_d8e0u32.to_le_bytes());
        let r = Rec::parse(&build_fur_record(&item, FUR_FIRST, 0xc698_79c5, 0x1000, 3).unwrap()).unwrap();
        assert_eq!((r.key, r.parent, r.cap, r.count, r.elems, r.palette), (FUR_FIRST, 0xc698_79c5, 3, 3, 0x1000, 0xa7c8_d8e0));
        assert!(build_fur_record(&item, COLOURWAY_FIRST, 0xc698_79c5, 0x1000, 3).is_err());
        assert!(build_fur_record(&item, FUR_FIRST, 0xc698_79c5, 0x1000, 0).is_err());
        let r = Rec::parse(&build_fur_record(&item, FUR_FIRST + 1, FUR_FIRST, 0, 0).unwrap()).unwrap();
        assert_eq!((r.parent, r.count, r.elems), (FUR_FIRST, 0, 0), "inherits from the parent's female item");
    }

    #[test]
    fn a_female_fur_item_counts_as_its_item_worn() {
        LIVE_FUR.write().unwrap().push(LiveFur { item: 0xf253_ef95, id: FUR_LAST });
        assert!(worn_has_added_child(&[FUR_LAST], 0xf253_ef95));
        assert!(has_female_fur_copy(FUR_LAST));
        assert!(has_female_fur_copy(0xf253_ef95));
        assert!(!has_female_fur_copy(0x1234));
        assert_eq!(fur_card_of(FUR_LAST), 0xf253_ef95);
        assert_eq!(fur_card_of(0x1234), 0x1234);
    }

    const KIT: &str = "item gabc\nlabel Tube top\nkit 0f101adb gabc\ndonor 4336a5cf\nsex 2\nfile a.zdd 10\nmap 1122334455667788 a 99aabbccddeeff00\nend\n";

    fn spec(sex: i32) -> GarmentSpec {
        GarmentSpec { kit: "gabc".into(), label: "Tube top".into(), donor: 0x4336_a5cf, sex, maps: vec![(0x1122_3344_5566_7788, 0x99aa_bbcc_ddee_ff00)], stored_id: None }
    }

    #[test]
    fn an_additem_file_names_donor_body_and_drawables() {
        assert_eq!(parse_additem("gabc", KIT), Ok(spec(2)));
        for bad in [
            "",
            "label x\ndonor 1\nsex 1\nmap 1 a 2\n",                                 // cut off
            "label x\ndonor 1\nsex 3\nmap 1 a 2\nend\n",                           // body
            "label x\ndonor zz\nsex 1\nmap 1 a 2\nend\n",                          // donor
            "label x\ndonor 0\nsex 1\nmap 1 a 2\nend\n",                           // donor 0
            "label x\ndonor 1\nsex 1\nend\n",                                      // nothing to swap
            "label x\ndonor 1\nsex 1\nmap 1 a\nend\n",                             // malformed map
            "label x\ndonor 1\nsex 1\nmap 5 a 5\nend\n",                           // swaps nothing
            "label \ndonor 1\nsex 1\nmap 1 a 2\nend\n",                            // no label
        ] {
            assert!(parse_additem("k", bad).is_err(), "{bad:?}");
        }
        assert!(parse_additem("k", &"x\u{0}\u{ff}\n".repeat(10_000)).is_err(), "garbage never panics");
    }

    #[test]
    fn garment_ids_are_ours_kept_per_kit_and_clear_of_every_other_range() {
        let kits = vec![("gzz".to_string(), KIT.to_string()), ("gaa".to_string(), KIT.to_string()), ("gbad".to_string(), "nope".to_string())];
        let (plan, warn) = plan_garments(&kits, &[]);
        assert_eq!(plan.iter().map(|p| p.spec.kit.as_str()).collect::<Vec<_>>(), vec!["gaa", "gzz"]);
        assert!(plan.iter().all(|p| is_garment_item(p.id)) && plan[0].id != plan[1].id);
        assert_eq!(warn.len(), 1, "the malformed kit is skipped with a warning: {warn:?}");
        assert_eq!(plan_garments(&kits, &[]).0, plan, "same kits, same ids (catalog and table agree)");
        // another kit made or one removed: the rest keep their ids (a saved look still names the same garment)
        let id_of = |plan: &[GarmentItem], k: &str| plan.iter().find(|p| p.spec.kit == k).map(|p| p.id);
        let more = vec![("gaa".to_string(), KIT.to_string()), ("gmm".to_string(), KIT.to_string()), ("gzz".to_string(), KIT.to_string())];
        let (with, _) = plan_garments(&more, &[]);
        let (without, _) = plan_garments(&more[2..], &[]);
        assert_eq!((id_of(&with, "gaa"), id_of(&with, "gzz")), (id_of(&plan, "gaa"), id_of(&plan, "gzz")));
        assert_eq!(id_of(&without, "gzz"), id_of(&plan, "gzz"));
        let (g0, g1) = (GARMENT_FIRST, GARMENT_LAST);
        for (a, b) in [(ADDED_FIRST, ADDED_LAST), (EYE_FIRST, EYE_LAST), (COLOURWAY_FIRST, COLOURWAY_LAST), (FUR_FIRST, FUR_LAST), (SKIN_FIRST, SKIN_LAST), (VAR_FR1, VAR_FR1)] {
            assert!(b < g0 || a > g1, "{a:#x}..{b:#x} overlaps the garment range");
        }
        assert!(is_ours(g0) && is_ours(g1) && is_garment_item(g0) && !is_garment_item(FUR_FIRST) && !is_fur_child(g0) && !is_added(g0));
        let many: Vec<(String, String)> = (0..GARMENT_LAST - GARMENT_FIRST + 3).map(|i| (format!("g{i:05}"), KIT.to_string())).collect();
        let (plan, warn) = plan_garments(&many, &[]);
        let ids: std::collections::HashSet<u32> = plan.iter().map(|p| p.id).collect();
        assert_eq!((plan.len(), ids.len(), warn.len()), ((GARMENT_LAST - GARMENT_FIRST + 1) as usize, (GARMENT_LAST - GARMENT_FIRST + 1) as usize, 1), "a full range: every id once, the rest left out with a warning");
        assert!(ids.iter().all(|i| is_garment_item(*i)));
    }

    #[test]
    fn a_stored_id_is_kept_and_a_retired_one_never_given_again() {
        let with_id = |id: u32| KIT.replace("end\n", &format!("id {id:08x}\nend\n"));
        let a = GARMENT_FIRST + 7;
        let (plan, _) = plan_garments(&[("gaa".to_string(), with_id(a))], &[]);
        assert_eq!((plan[0].id, plan[0].spec.stored_id), (a, Some(a)));
        // an id outside the range is not a stored id
        assert_eq!(parse_additem("k", &with_id(0x1234)).unwrap().stored_id, None);
        // two kits naming one id: the first keeps it, the other is given another and still has to be written
        let (plan, warn) = plan_garments(&[("gaa".to_string(), with_id(a)), ("gbb".to_string(), with_id(a))], &[]);
        assert_eq!((plan[0].id, plan[0].spec.stored_id), (a, Some(a)));
        assert!(plan[1].id != a && plan[1].spec.stored_id.is_none() && warn.len() == 1);
        // a kit without an id never takes a stored or a retired one
        let (plain, _) = plan_garments(&[("gzz".to_string(), KIT.to_string())], &[]);
        let h = plain[0].id;
        let (moved, _) = plan_garments(&[("gzz".to_string(), KIT.to_string()), ("gaa".to_string(), with_id(h))], &[]);
        assert!(moved.iter().find(|p| p.spec.kit == "gzz").unwrap().id != h);
        let (retired, _) = plan_garments(&[("gzz".to_string(), KIT.to_string())], &[h]);
        assert!(retired[0].id != h, "a removed kit's id is not handed out again");
    }

    #[test]
    fn a_kit_is_made_only_when_the_title_has_its_drawables() {
        let (plan, _) = plan_garments(&[("gabc".to_string(), KIT.to_string())], &[]);
        let (ok, warn) = registered_garments(&plan, &[(0x1122_3344_5566_7788, 0x99aa_bbcc_ddee_ff00)]);
        assert_eq!((ok.len(), warn.len()), (1, 0));
        let (ok, warn) = registered_garments(&plan, &[(1, 2)]);
        assert_eq!((ok.len(), warn.len()), (0, 1), "not registered: left out, named");
        assert_eq!(registered_garments(&plan, &[]).0.len(), 0);
    }

    #[test]
    fn the_garment_item_is_the_donors_record_and_elements_with_the_kits_drawable() {
        let mut own = [[0u8; ELEM]; 2];
        own[0][8..16].copy_from_slice(&0x1122_3344_5566_7788u64.to_le_bytes());
        own[0][0x20] = 7;
        own[1][8..16].copy_from_slice(&0x5555u64.to_le_bytes());
        let e = garment_elements(&own, &spec(2)).unwrap();
        assert_eq!((u64_at(&e[0][..], 8), u64_at(&e[1][..], 8), e[0][0x20]), (0x99aa_bbcc_ddee_ff00, 0x5555, 7), "only the named drawable is swapped, the rest byte for byte");
        assert!(garment_elements(&own[1..], &spec(2)).is_none(), "a donor that names none of the kit's drawables is refused");
        assert!(garment_elements(&[], &spec(2)).is_none());
        let mut item = [0u8; REC];
        item[0..4].copy_from_slice(&0x4336_a5cfu32.to_le_bytes());
        item[0x1c..0x20].copy_from_slice(&0xa7c8_d8e0u32.to_le_bytes());
        let r = Rec::parse(&build_garment_record(&item, GARMENT_FIRST, 0x4336_a5cf, 0x1000, 2).unwrap()).unwrap();
        assert_eq!((r.key, r.parent, r.count, r.elems, r.palette), (GARMENT_FIRST, 0x4336_a5cf, 2, 0x1000, 0xa7c8_d8e0));
        assert!(build_garment_record(&item, FUR_FIRST, 0x4336_a5cf, 0x1000, 2).is_err(), "only our garment ids");
        assert!(build_garment_record(&item, GARMENT_FIRST, 0x4336_a5cf, 0, 0).is_err());
    }

    #[test]
    fn a_garment_card_is_in_the_donors_category_for_the_kits_body_and_maps_back_to_its_donor() {
        let (plan, _) = plan_garments(&[("gabc".to_string(), KIT.to_string())], &[]);
        let c = garment_card(&plan[0], Some("Tops")).unwrap();
        assert_eq!((c.id, c.category.as_str(), c.name.as_str(), c.gender), (plan[0].id, "Tops", "Tube top", cac_core::Gender::Female));
        assert!(c.gender.fits(cac_core::Gender::Female) && !c.gender.fits(cac_core::Gender::Male), "Lucia only");
        assert!(garment_card(&plan[0], None).is_none(), "a donor outside the catalog leaves no card");
        let male = GarmentItem { id: GARMENT_FIRST, spec: spec(1) };
        assert_eq!(garment_card(&male, Some("Hats")).unwrap().gender, cac_core::Gender::Male);
        let live = [LiveGarment { kit: "gabc".into(), label: "Tube top".into(), id: GARMENT_FIRST, item: 0x4336_a5cf, sex: 2 }];
        assert_eq!((garment_donor_of(GARMENT_FIRST, &live), garment_donor_of(0x1234, &live), garment_card_of(GARMENT_FIRST)), (0x4336_a5cf, 0x1234, GARMENT_FIRST));
    }

    #[test]
    fn table_watch_decisions() {
        assert!(twin_not_yet("donor_not_in_table") && twin_not_yet("item_not_in_table") && twin_not_yet("table_not_built"));
        assert!(!twin_not_yet("readback:record_fields_differ"));
        let beachy = Rec::parse(&FILE_REC_BEACHY).unwrap();
        let hdr = TableHdr { cap: 10, count: 5, records: 0x1000, groups: 0, used: 0, index: 0, built: 1 };
        assert!(!table_moved((0x1000, 5), &hdr));
        assert!(table_moved((0x2000, 5), &hdr) && table_moved((0x1000, 6), &hdr));
        let child = LiveTwin { item: beachy.key, rig: Rig::Mr1, method: Method::ChildItem(ADDED_FIRST) };
        assert!(!twin_present(&child, &beachy, &[]));
        assert!(twin_present(&child, &Rec { key: ADDED_FIRST, parent: beachy.key, count: 1, ..beachy }, &[]));
        assert!(item_present(&beachy, beachy.key, beachy.parent));
        assert!(!item_present(&beachy, beachy.key + 1, beachy.parent));
    }

    #[test]
    fn restore_only_what_was_written() {
        assert!(restore_due(&[1, 2, 3, 4], &[1, 2, 3, 4]));
        assert!(!restore_due(&[9, 2, 3, 4], &[1, 2, 3, 4]));
        assert!(!restore_due(&[], &[]));
    }
}
