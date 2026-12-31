//! Mesh patch, the pure part (findings/DZ-mesh-patch.md). Retargeted geometry goes in through the game's memory: the
//! worn piece's vertex blocks (u32 0x4042, stream table, base f32x3 +0x60, axis mode u32 +0x6C, step f32x3 +0x70,
//! 8-byte position words from +0x80) and Beachy Waves' strand blocks (u32 points start/end +0x44/+0x48, u16 strand
//! count +0x58, u32 points per strand +0x5C, f16 x,y,z + u16 per point) are found from the ped's appearance list,
//! identified by the sha256 of their original bytes, and edited in place. Method from Modmee 0.31.0 clothmesh.inc /
//! facemesh.inc (GPL-3.0, KLVS and Z-ROX; reimplemented from the facts, credit in NOTICE.md).
//!
//! Data beside the DLL: `villain-wear-meshpatch/index.tsv` + `<id>.bin` (+ `<id>.box.bin`), made offline by
//! tools/meshpatch/pack.py. Config: `mesh_patch = off|on` (default on), `mesh_patch_header = on|off` (default on:
//! a block whose box the retarget grew gets the new box too; off: the words re-encoded into the block's own box, refused
//! when that clamps a point further than `mesh_patch_clamp_mm`, default 3). No I/O here: `mesh_patch.rs` is the game
//! side. Host-tested by dll/probe-pure.

use std::collections::HashMap;

use crate::probe_logic::config_value;

pub const KEY: &str = "mesh_patch";
pub const KEY_HEADER: &str = "mesh_patch_header";
pub const KEY_CLAMP: &str = "mesh_patch_clamp_mm";
pub const KEY_STRANDS: &str = "mesh_patch_strands";
/// The folder beside the DLL and its index.
pub const DIR: &str = "villain-wear-meshpatch";
pub const INDEX: &str = "index.tsv";
pub const VB_MAGIC: u32 = 0x4042;
/// Header bytes read per candidate: a vertex block's whole header; a strand block's needs 0x60.
pub const HDR: usize = 0x80;
pub const MAX_VERTS: u32 = 200_000;
/// The ps (points start) a strand block may have at most (the files: 0x43c .. a few KiB).
pub const MAX_STRAND_PS: u32 = 0x10_0000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Config {
    pub on: bool,
    pub header: bool,
    pub clamp_mm: f32,
    pub strands: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config { on: true, header: true, clamp_mm: 3.0, strands: false }
    }
}

fn on_off(text: &str, key: &str, default: bool, warns: &mut Vec<String>) -> bool {
    match config_value(text, key).map(|v| v.to_ascii_lowercase()) {
        None => default,
        Some(v) => match v.as_str() {
            "on" => true,
            "off" => false,
            "" => default,
            _ => {
                warns.push(format!("{key} = {v}: not off|on; {}", if default { "on" } else { "off" }));
                default
            }
        },
    }
}

pub fn parse_config(text: &str) -> (Config, Vec<String>) {
    let mut w = Vec::new();
    let d = Config::default();
    let on = on_off(text, KEY, d.on, &mut w);
    let header = on_off(text, KEY_HEADER, d.header, &mut w);
    let strands = on_off(text, KEY_STRANDS, d.strands, &mut w);
    let clamp_mm = match config_value(text, KEY_CLAMP) {
        None | Some("") => d.clamp_mm,
        Some(v) => match v.parse::<f32>() {
            Ok(f) if f.is_finite() && (0.0..=1000.0).contains(&f) => f,
            _ => {
                w.push(format!("{KEY_CLAMP} = {v}: not a number 0..1000; {}", d.clamp_mm));
                d.clamp_mm
            }
        },
    };
    (Config { on, header, clamp_mm, strands }, w)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Vb,
    Strand,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Rig {
    Mr1,
    Fr1,
}

impl Rig {
    pub fn as_str(self) -> &'static str {
        match self {
            Rig::Mr1 => "mr1",
            Rig::Fr1 => "fr1",
        }
    }
    pub fn of_body(g: Option<cac_core::Gender>) -> Option<Rig> {
        match g {
            Some(cac_core::Gender::Male) => Some(Rig::Mr1),
            Some(cac_core::Gender::Female) => Some(Rig::Fr1),
            _ => None,
        }
    }
}

/// One patched block (index.tsv row, columns as tools/meshpatch/pack.py HEADER).
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub kind: Kind,
    pub rig: Rig,
    pub label: String,
    pub entry: u32,
    pub block: u32,
    pub n: u32,
    /// sha256 of the original key bytes (vb: header 0x80 + words; strand: +0x44..+0x4C, +0x58..+0x60, points).
    pub orig: [u8; 32],
    /// sha256 of the original words only (a header difference vs another block, for the log).
    pub words: [u8; 32],
    pub payload_sha: [u8; 32],
    pub payload_bytes: usize,
    pub box_changed: bool,
    pub clamped: u32,
    pub clamp_max_mm: f32,
    pub box_sha: Option<[u8; 32]>,
}

pub fn hex_digest(s: &str) -> Option<[u8; 32]> {
    let s = s.trim();
    if s.len() != 64 {
        return None;
    }
    let mut o = [0u8; 32];
    for (i, b) in o.iter_mut().enumerate() {
        *b = u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(o)
}

pub fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

const COLS: [&str; 18] = [
    "id", "kind", "rig", "label", "entry", "block", "offset", "n", "orig_sha256", "words_sha256", "new_sha256", "payload_sha256",
    "payload_bytes", "box_changed", "clamped", "clamp_max_mm", "err_max_mm", "box_sha256",
];

/// index.tsv: `#` comments, a header line naming the columns, one row per block. Returns rows and warnings (a bad row
/// is left out, never half used).
pub fn parse_index(text: &str) -> (Vec<Row>, Vec<String>) {
    let (mut rows, mut warns) = (Vec::new(), Vec::new());
    let mut col: Option<HashMap<&str, usize>> = None;
    for (ln, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = line.split('\t').collect();
        let Some(c) = col.as_ref() else {
            let m: HashMap<&str, usize> = f.iter().enumerate().map(|(i, s)| (s.trim(), i)).collect();
            if let Some(miss) = COLS.iter().find(|k| !m.contains_key(*k)) {
                warns.push(format!("{INDEX}: header line {} has no column {miss}; nothing used", ln + 1));
                return (Vec::new(), warns);
            }
            col = Some(m);
            continue;
        };
        let g = |k: &str| f.get(c[k]).map(|s| s.trim()).unwrap_or("");
        let row = (|| -> Option<Row> {
            let id = g("id");
            if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
                return None;
            }
            Some(Row {
                id: id.to_string(),
                kind: match g("kind") {
                    "vb" => Kind::Vb,
                    "strand" => Kind::Strand,
                    _ => return None,
                },
                rig: match g("rig") {
                    "mr1" => Rig::Mr1,
                    "fr1" => Rig::Fr1,
                    _ => return None,
                },
                label: g("label").to_string(),
                entry: g("entry").parse().ok()?,
                block: g("block").parse().ok()?,
                n: g("n").parse().ok().filter(|n| (1..=MAX_VERTS).contains(n))?,
                orig: hex_digest(g("orig_sha256"))?,
                words: hex_digest(g("words_sha256"))?,
                payload_sha: hex_digest(g("payload_sha256"))?,
                payload_bytes: g("payload_bytes").parse().ok()?,
                box_changed: g("box_changed") == "1",
                clamped: g("clamped").parse().ok()?,
                clamp_max_mm: g("clamp_max_mm").parse().ok().filter(|f: &f32| f.is_finite())?,
                box_sha: match g("box_sha256") {
                    "-" => None,
                    s => Some(hex_digest(s)?),
                },
            })
        })();
        match row {
            Some(r) if payload_len(r.kind, r.n) == r.payload_bytes && (r.kind == Kind::Strand) == r.box_sha.is_none() => rows.push(r),
            _ => warns.push(format!("{INDEX}: line {} unreadable; left out", ln + 1)),
        }
    }
    if col.is_none() {
        warns.push(format!("{INDEX}: no header line; nothing used"));
    }
    (rows, warns)
}

/// The payload (`<id>.bin`) size: vb = new header +0x60..+0x80 then n words; strand = n points.
pub fn payload_len(kind: Kind, n: u32) -> usize {
    match kind {
        Kind::Vb => 0x20 + 8 * n as usize,
        Kind::Strand => 8 * n as usize,
    }
}

/// A row's files checked against the index (a payload that does not hash to the row is refused, the row unused).
pub fn verify_payload(row: &Row, payload: &[u8], boxp: Option<&[u8]>) -> Result<(), String> {
    if payload.len() != row.payload_bytes || sha256(payload) != row.payload_sha {
        return Err(format!("{}.bin does not match the index (size or sha256)", row.id));
    }
    if row.kind == Kind::Vb {
        // the axis mode is never ours to change
        let Some(b) = boxp else { return Err(format!("{}.box.bin missing", row.id)) };
        if b.len() != 8 * row.n as usize || Some(sha256(b)) != row.box_sha {
            return Err(format!("{}.box.bin does not match the index (size or sha256)", row.id));
        }
    }
    Ok(())
}

/// Vertex count of a vertex block from its header: u32 0x4042 at +0, positions from +0x80 to the next stream of the
/// stream table (Modmee fm_parse). None when not a vertex block.
pub fn vb_count(hdr: &[u8]) -> Option<u32> {
    if hdr.len() < HDR || u32_at(hdr, 0) != VB_MAGIC {
        return None;
    }
    let mut mn = u32::MAX;
    for s in 1..23usize {
        let v = u32_at(hdr, s * 4);
        let off = (v >> 8) * 2;
        if v != 0 && s * 4 < 0x5C && off > 0x80 && off < mn {
            mn = off;
        }
    }
    let n = (mn != u32::MAX).then(|| (mn - 0x80) / 8)?;
    (1..=MAX_VERTS).contains(&n).then_some(n)
}

/// A strand block's points start and point count from its first 0x60 bytes. None when not plausible.
pub fn strand_layout(hdr: &[u8]) -> Option<(u32, u32)> {
    if hdr.len() < 0x60 {
        return None;
    }
    let (ps, pe) = (u32_at(hdr, 0x44), u32_at(hdr, 0x48));
    let ns = u16::from_le_bytes([hdr[0x58], hdr[0x59]]) as u32;
    let npt = u32_at(hdr, 0x5C);
    let n = ns.checked_mul(npt)?;
    (ns > 0 && npt > 0 && npt <= 256 && (0x60..MAX_STRAND_PS).contains(&ps) && pe > ps && pe - ps == n * 8 && n <= MAX_VERTS).then_some((ps, n))
}

/// The key hash of a block in memory: `hdr` its first `HDR` bytes, `body` the n words (vb, from +0x80) or n points.
pub fn key_hash(kind: Kind, hdr: &[u8], body: &[u8]) -> [u8; 32] {
    let mut s = Sha256::new();
    match kind {
        Kind::Vb => s.update(&hdr[..0x80]),
        Kind::Strand => {
            s.update(&hdr[0x44..0x4C]);
            s.update(&hdr[0x58..0x60]);
        }
    }
    s.update(body);
    s.finish()
}

/// Where in the block the key body starts (vb +0x80; strand its points start).
pub fn body_at(kind: Kind, hdr: &[u8]) -> Option<(usize, u32)> {
    match kind {
        Kind::Vb => vb_count(hdr).map(|n| (0x80, n)),
        Kind::Strand => strand_layout(hdr).map(|(ps, n)| (ps as usize, n)),
    }
}

/// What to write for a row in a block: (offset in the block, bytes). `payload`/`boxp` verified (`verify_payload`).
pub fn plan(row: &Row, cfg: &Config, payload: &[u8], boxp: Option<&[u8]>, body_off: usize) -> Result<(usize, Vec<u8>), String> {
    match row.kind {
        Kind::Strand => Ok((body_off, payload.to_vec())),
        Kind::Vb if !row.box_changed => Ok((0x80, payload[0x20..].to_vec())),
        Kind::Vb if cfg.header => Ok((0x60, payload.to_vec())),
        Kind::Vb => {
            if row.clamp_max_mm > cfg.clamp_mm {
                return Err(format!("in-box words clamp {:.1} mm > {KEY_CLAMP} {:.1}", row.clamp_max_mm, cfg.clamp_mm));
            }
            Ok((0x80, boxp.ok_or("no box payload")?.to_vec()))
        }
    }
}

/// Who uses a block now: our ped of a known rig, our ped of no known rig, or anybody else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum User {
    Ours(Rig),
    OursUnknown,
    Other,
}

/// The shared-block rule (the block is the drawable's, so EVERY ped wearing the piece shows the edit): patch only when
/// every user is one of ours with the row's body. Err = the log reason.
/// Rig mismatch is checked before `shared` so an opposite-rig block worn by our ped AND an NPC returns `"rig"`
/// (no wasted slow `shared` poll storm).
pub fn may_patch(rig: Rig, users: &[User]) -> Result<(), &'static str> {
    if users.iter().any(|u| matches!(u, User::OursUnknown) || matches!(u, User::Ours(r) if *r != rig)) {
        return Err("rig");
    }
    if users.iter().any(|u| *u == User::Other) {
        return Err("shared");
    }
    if users.is_empty() {
        return Err("unused");
    }
    Ok(())
}

/// The rows by (kind, n): the cheap first test for a candidate block.
#[derive(Default, Debug)]
pub struct Lookup {
    pub by_n: HashMap<(Kind, u32), Vec<usize>>,
}

impl Lookup {
    pub fn new(rows: &[Row]) -> Self {
        let mut by_n: HashMap<(Kind, u32), Vec<usize>> = HashMap::new();
        for (i, r) in rows.iter().enumerate() {
            by_n.entry((r.kind, r.n)).or_default().push(i);
        }
        Lookup { by_n }
    }
    pub fn has(&self, kind: Kind, n: u32) -> bool {
        self.by_n.contains_key(&(kind, n))
    }
    /// The row whose original hash is `key` among the rows of (kind, n); `Err(true)` when only the words match (the
    /// header differs: logged, refused), `Err(false)` when nothing matches. `words` is computed lazily only on a key
    /// miss when at least one row shares `(kind, n)`.
    pub fn find<F: FnOnce() -> [u8; 32]>(&self, rows: &[Row], kind: Kind, n: u32, key: &[u8; 32], words: F) -> Result<usize, bool> {
        let list = self.by_n.get(&(kind, n)).map(|v| v.as_slice()).unwrap_or(&[]);
        if list.is_empty() {
            return Err(false);
        }
        if let Some(i) = list.iter().copied().find(|&i| rows[i].orig == *key) {
            return Ok(i);
        }
        let w = words();
        Err(list.iter().any(|&i| rows[i].words == w))
    }
}

/// Full passes still run after the worn signature last changed, even when it stays the same: the blocks of a
/// fresh re-dress may still be streaming in (no node pointers yet, or outside the allocation), and a pass that
/// found nothing would otherwise never come back until the next re-dress (EH r18h P2 5). 20 x 500 ms = 10 s.
pub const RETRY_PASSES: u8 = 50;

/// Whether this tick runs a full pass, and the retry count to keep. `sig`/`last` the worn signature now / at the
/// last pass, `ours_ok` every patched block still holds our bytes, `left` passes still owed since the last change.
pub fn pass_due(sig: u64, last: u64, ours_ok: bool, left: u8) -> (bool, u8) {
    if sig != last {
        (true, RETRY_PASSES)
    } else if !ours_ok {
        (true, left)
    } else if left > 0 {
        (true, left - 1)
    } else {
        (false, 0)
    }
}

/// Folder of the fur rows (masks, costume animal suits, gloves, tail belt, shoes, fur strands; about 2.5 MB). Ships with
/// the mod itself on both platforms (data folder / beside the DLL), unlike the large optional hair pack in `DIR`.
pub const FUR_DIR: &str = "villain-wear-meshpatch-fur";

/// Hair retarget rows (the big optional pack): strand rows labelled `hair_*` or by hair drawable `935c3e48-*`.
pub fn is_hair_row(row: &Row) -> bool {
    row.label.starts_with("hair_") || row.label.starts_with("935c3e48")
}

/// Rows of the optional hair pack (`base`) and of the shipped fur folder, one list. With a fur folder present, the
/// base keeps only its hair rows: an old full pack still carries (older) fur rows, which must not compete with it.
/// Without one the base is used whole. The flag is true for rows from the fur
/// folder, so payloads are read from the folder the row came from.
pub fn merge_rows(base: Vec<Row>, fur: Vec<Row>) -> (Vec<Row>, Vec<bool>) {
    let have_fur = !fur.is_empty();
    let mut rows = Vec::with_capacity(base.len() + fur.len());
    let mut from_fur = Vec::with_capacity(base.len() + fur.len());
    for r in base {
        if !have_fur || is_hair_row(&r) {
            rows.push(r);
            from_fur.push(false);
        }
    }
    for r in fur {
        rows.push(r);
        from_fur.push(true);
    }
    (rows, from_fur)
}

/// The walk time budget (us) of a pass: no limit on the passes right after the worn lists changed (the first one and
/// its retries), as in 0.1.10, so a fursuit is patched in the pass that first sees its blocks (owner 12-17: a 2 ms /
/// 8 ms capped walk left previewed fursuits unpatched); the normal small one on every later check.
pub const FIRST_PASS_BUDGET_US: u128 = u128::MAX;

pub fn walk_budget_us(first_pass_after_change: bool, normal_us: u128) -> u128 {
    if first_pass_after_change { normal_us.max(FIRST_PASS_BUDGET_US) } else { normal_us }
}

/// Whether a block we patched is put back to its original bytes now (plan F1: only on a complete walk).
/// `listed` the block is still under a worn model, `holds` it still holds our bytes, `cutscene` a cutscene plays,
/// `partial_walk` the walk stopped at its time budget so `listed` is incomplete.
pub fn restore_now(listed: bool, geo_ok: bool, holds: bool, cutscene: bool, partial_walk: bool) -> bool {
    if listed && geo_ok && holds {
        return false;
    }
    !(holds && (cutscene || partial_walk))
}

/// How long a patched block may be missing from the worn lists before its original bytes go back (ms). A menu preview
/// re-dresses the copy and the suit's models leave the lists for a pass or two; within this they come back unchanged.
pub const MISSING_GRACE_MS: u64 = 3_000;

/// Whether a patch `restore_now` would put back stays for now: the block left the worn lists `missing_since` (ms) and
/// still holds our bytes, and the grace is not over. A block still listed is never held here (its rig or strand user
/// changed: `restore_now` decides).
pub fn hold_missing(listed: bool, holds: bool, missing_since: u64, now: u64) -> bool {
    !listed && holds && now.saturating_sub(missing_since) < MISSING_GRACE_MS
}

/// One summary per fur item (plan F7): when its last block landed, or that it gave up.
#[derive(Debug, Default)]
pub struct ItemRun {
    pub key: String,
    pub start_ms: u64,
    pub last_ms: u64,
    pub applied: Vec<usize>,
    pub refused: Vec<usize>,
    pub said: bool,
}

#[derive(Debug, Default)]
pub struct ItemTracker {
    pub runs: Vec<ItemRun>,
}

impl ItemTracker {
    pub const fn new() -> Self {
        Self { runs: Vec::new() }
    }

    fn run(&mut self, key: &str, now: u64) -> &mut ItemRun {
        if let Some(i) = self.runs.iter().position(|r| r.key == key) {
            if self.runs[i].said {
                // a new equip after the item was reported: a new run
                self.runs.remove(i);
            } else {
                return &mut self.runs[i];
            }
        }
        if self.runs.len() >= 128 {
            self.runs.remove(0);
        }
        self.runs.push(ItemRun { key: key.to_string(), start_ms: now, last_ms: now, ..ItemRun::default() });
        self.runs.last_mut().expect("just pushed")
    }

    pub fn applied(&mut self, key: &str, block: usize, now: u64) {
        let r = self.run(key, now);
        r.refused.retain(|&b| b != block);
        if !r.applied.contains(&block) {
            r.applied.push(block);
            r.last_ms = now;
        }
    }

    pub fn refused(&mut self, key: &str, block: usize, now: u64) {
        let r = self.run(key, now);
        if !r.applied.contains(&block) && !r.refused.contains(&block) {
            r.refused.push(block);
        }
    }

    /// The log lines owed once no pass is owed any more (`quiet`): "done" for an item with blocks written, "gave up" for
    /// one whose blocks were only refused. Each run is reported once.
    pub fn settle(&mut self, quiet: bool) -> Vec<String> {
        let mut out = Vec::new();
        if !quiet {
            return out;
        }
        for r in self.runs.iter_mut().filter(|r| !r.said) {
            r.said = true;
            out.push(if r.applied.is_empty() {
                format!("mesh_patch_gave_up item={} refused={} (nothing written; stays in the title's own fit)", r.key, r.refused.len())
            } else {
                format!(
                    "mesh_patch_done item={} ms={} blocks={} refused={}",
                    r.key,
                    r.last_ms.saturating_sub(r.start_ms),
                    r.applied.len(),
                    r.refused.len()
                )
            });
        }
        out
    }
}

/// Gap between slow re-check passes while a block was refused as `shared` (ms).
pub const SHARED_POLL_MS: u64 = 500;
/// Slow re-check passes owed after a `shared` refusal (120 x 500 ms = 60 s), reset by every re-dress.
pub const SHARED_POLLS: u8 = 120;

/// Whether a quiet tick (no pass owed by `pass_due`) still runs a pass because a block was refused as `shared`:
/// another pool ped (the game's item-menu preview ped, a ped being torn down) held the same model when the piece was
/// put back on, and the fast retries (`RETRY_PASSES` x 33 ms, about 1.7 s) ended before it let go. `pending` slow
/// polls owed, `now`/`next` the clock and the earliest time of the next poll. Without this a mask put back through the
/// game's item menu kept its stock strand zones and fit for good (owner 12-13).
pub fn shared_poll_due(due: bool, pending: u8, now: u64, next: u64) -> bool {
    !due && pending > 0 && now >= next
}

/// Live body morph parameters (native character DOFs + `body_shape` sliders: chest, belly, butt/hips)
/// applied to female-fitted male fursuit body meshes (`004`/`005`), their fur strands, and Fox tail.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChestMorph {
    pub size: f32,
    pub fat: f32,
    pub muscle: f32,
    pub height: f32,
    pub spacing: f32,
    pub round: f32,
    pub cleavage: f32,
    pub belly: f32,
    pub butt: f32,
    pub hips: f32,
}

impl ChestMorph {
    /// Quantized signature (0.02 slider steps) so any slider drag or character switch triggers a live re-morph.
    pub fn sig(self) -> u64 {
        let vals = [
            self.size, self.fat, self.muscle, self.height, self.spacing,
            self.round, self.cleavage, self.belly, self.butt, self.hips,
        ];
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for v in vals {
            let q = (v.clamp(-2.0, 3.0) * 50.0).round() as i16 as u16 as u64;
            h ^= q;
            h = h.wrapping_mul(0x100_0000_01b3);
        }
        h
    }
}

/// Whether an index row is a female-fitted male fursuit body (mesh or strand) that should receive live chest morphing.
pub fn is_fursuit_body_row(row: &Row) -> bool {
    if row.rig != Rig::Fr1 {
        return false;
    }
    row.label.starts_with("costumeanimal_mr1_000")
        || row.label.starts_with("costumeanimal_mr1_004")
        || row.label.starts_with("costumeanimal_mr1_005")
        || row.label.starts_with("fur_ae55c064")
        || row.label.starts_with("fur_83350801")
        || row.label.starts_with("fur_408405aa")
        || row.label.starts_with("fur_6515cecd")
        || row.label.starts_with("fur_6df7e091")
        || row.label.starts_with("fur_f8d36144")
        || row.label.starts_with("fur_1a63cd8e")
}

/// Whether an index row is a female-fitted male fursuit tail (mesh or strand) that needs rear/up alignment
/// to sit cleanly on Lucia's curved glutes instead of sunk forward into the butt.
pub fn is_fursuit_tail_row(row: &Row) -> bool {
    if row.rig != Rig::Fr1 {
        return false;
    }
    row.label.starts_with("beltattachmentnovelty_mr1_000")
        || row.label.starts_with("fur_7fe398da")
        || row.label.starts_with("fur_918a3c27")
}

/// Bind-space offset for female-fitted Fox tail VBs and strands (zero: keeps tail VB and fur sim aligned).
pub fn tail_shift(_m: ChestMorph) -> [f32; 3] {
    [0.0, 0.0, 0.0]
}

/// Extra distance (m) the suit keeps over the bra cups and the front of the briefs, so underwear under a fursuit does not
/// show through it (owner 12-17).
pub const UNDERWEAR_CLEAR: f32 = 0.006;

/// Smooth chest/breast + belly displacement in model bind space (X right/left, -Y front, +Z up).
pub fn breast_disp(p: [f32; 3], m: ChestMorph) -> [f32; 3] {
    // Front torso (-Y) only; back/glutes stay at retargeted shell so back fur strands stay flush.
    if p[1] >= -0.01 {
        return [0.0, 0.0, 0.0];
    }
    // 10 cm ramp (was 5 cm): a steep ramp sheared the side wall of the chest and opened a strand gap (owner 12-12 "hole").
    let front = ((-0.02 - p[1]) / 0.10).clamp(0.0, 1.0);
    let front = front * front * (3.0 - 2.0 * front);
    let size = m.size.max(0.0);
    let fat = m.fat.max(0.0);
    let muscle = m.muscle.max(0.0);
    let height = m.height.clamp(-1.0, 1.0);
    let round = m.round.clamp(-1.0, 1.0);
    let cleavage = m.cleavage.clamp(-1.0, 1.0);
    let fwd = (0.008 + size * 0.040 + fat * 0.015 + muscle * 0.006 + m.size.min(0.0) * 0.008).max(0.004) + UNDERWEAR_CLEAR;
    let cx_abs = (0.096 + m.spacing.clamp(-1.0, 1.0) * 0.016 - cleavage * 0.012).clamp(0.068, 0.132);
    let cz = 0.200 + height * 0.026;
    // Broad, rounded footprint (wide rx + softer lower rz_dn + smooth sternum blend) to avoid triangular peaks.
    let rx = 0.156 + size * 0.022 + round.max(0.0) * 0.012;
    let rz_up = 0.160 + size * 0.018 + round.max(0.0) * 0.010;
    let rz_dn = 0.142 + size * 0.020;

    let mut ch = [0.0f32; 3];
    for sign in [-1.0f32, 1.0f32] {
        let cx = sign * cx_abs;
        let dx = (p[0] - cx) / rx;
        let rz = if p[2] >= cz { rz_up } else { rz_dn };
        let dz = (p[2] - cz) / rz;
        let r2 = dx * dx + dz * dz;
        if r2 < 1.0 {
            // Broad quartic smooth dome: zero 2nd derivative at apex (never pointy/triangular), C1-smooth rim.
            let q = 1.0 - r2 * r2;
            let w = q * q * (3.0 - 2.0 * q) * front;
            ch[0] += ((p[0] - cx) * (size * 0.05) + sign * (0.006 + size * 0.010)) * w;
            ch[1] -= fwd * w;
            ch[2] += w * (height * 0.010 - size * 0.012);
            // Upper-outer fill so fox/cat suits curve smoothly toward the armpit without a sharp ridge.
            let out_t = (sign * (p[0] - cx) / rx).clamp(0.0, 1.0);
            let up_t = ((p[2] - cz) / rz_up).clamp(0.0, 1.0);
            let pad = out_t * (1.0 - out_t) * 4.0 * up_t * (1.0 - up_t) * 4.0 * w;
            ch[0] += sign * 0.005 * pad;
            ch[1] -= fwd * 0.18 * pad;
        }
    }
    let max_fwd = fwd * (1.05 + cleavage.max(0.0) * 0.08);
    if ch[1] < -max_fwd {
        ch[1] = -max_fwd;
    }
    let mut out = ch;

    // Upper chest / sternum / collarbone / front-shoulder clearance (-Y and slight +Z over clavicle)
    // for all fr1-fitted fursuits (Z 0.24..0.50, |X| < 0.25). Applied after max_fwd so size=0 still clears.
    if p[1] < -0.01 && p[2] > 0.24 && p[2] < 0.50 && p[0].abs() < 0.25 {
        let fu = ((-0.01 - p[1]) / 0.05).clamp(0.0, 1.0);
        let fu = fu * fu * (3.0 - 2.0 * fu);
        let ux = p[0] / 0.25;
        let uz = (p[2] - 0.37) / 0.13;
        let r2 = ux * ux + uz * uz;
        if r2 < 1.0 {
            let t = 1.0 - r2;
            out[1] -= 0.014 * t * t * fu;
        }
    }

    // Clavicle & top-of-shoulder clearance (+Z lift and -Y relief across Z 0.36..0.50, |X| 0.04..0.25)
    // so cat/fox suit necklines and shoulder caps never clip female collarbones/deltoids.
    if p[2] > 0.36 && p[2] < 0.50 && p[0].abs() > 0.04 && p[0].abs() < 0.25 && p[1] > -0.15 && p[1] < 0.08 {
        let sx = ((p[0].abs() - 0.145) / 0.105).clamp(-1.0, 1.0);
        let sz = ((p[2] - 0.43) / 0.07).clamp(-1.0, 1.0);
        let sy = ((p[1] + 0.035) / 0.115).clamp(-1.0, 1.0);
        let r2 = sx * sx + sz * sz + sy * sy;
        if r2 < 1.0 {
            let t = 1.0 - r2;
            let s = t * t;
            out[2] += 0.008 * s;
            // the -Y relief fades out over Y 0.00..0.04 (no step: a cut at 0.02 parted the strands over the
            // shoulder tops, owner 12-17)
            let fy = ((0.04 - p[1]) / 0.04).clamp(0.0, 1.0);
            out[1] -= 0.009 * s * fy * fy * (3.0 - 2.0 * fy);
        }
    }

    // Gentle waist / lower-ribcage taper (Z 0.00..0.24, torso |X| < 0.22) softens the boxy male ribcage
    // into a natural female waist curve identically across VB and strands.
    if p[2] > 0.00 && p[2] < 0.24 && p[0].abs() > 0.06 && p[0].abs() < 0.22 {
        let wz = ((p[2] - 0.12) / 0.12).clamp(-1.0, 1.0);
        let w = (1.0 - wz * wz).powi(2);
        let wx = ((0.22 - p[0].abs()) / 0.04).clamp(0.0, 1.0);
        let wx = wx * wx * (3.0 - 2.0 * wx);
        out[0] -= p[0] * 0.055 * w * wx;
    }

    // Briefs clearance: the front of the hips and crotch (Z -0.30..0.02, |X| < 0.20) sits UNDERWEAR_CLEAR further out so
    // underwear the title puts on under the suit stays inside it (owner 12-17).
    if p[2] > -0.30 && p[2] < 0.02 && p[0].abs() < 0.20 {
        let hz_lo = ((p[2] + 0.30) / 0.08).clamp(0.0, 1.0);
        let hz_hi = ((0.02 - p[2]) / 0.06).clamp(0.0, 1.0);
        let hx = ((0.20 - p[0].abs()) / 0.05).clamp(0.0, 1.0);
        let s = |t: f32| t * t * (3.0 - 2.0 * t);
        out[1] -= UNDERWEAR_CLEAR * s(hz_lo) * s(hz_hi) * s(hx) * front;
    }

    // Front belly fullness (-Y) when belly fat/roundness sliders are raised.
    let belly = m.belly.max(0.0);
    if belly > 0.01 {
        let bx = p[0] / 0.145;
        let bz = (p[2] - 0.015) / 0.125;
        let r2 = bx * bx + bz * bz;
        if r2 < 1.0 {
            let t = 1.0 - r2;
            out[1] -= belly * 0.036 * t * t.sqrt() * front;
        }
    }
    out
}

pub(crate) fn f16_to_f32(bits: u16) -> f32 {
    let sign = ((bits >> 15) as u32) << 31;
    let exp = ((bits >> 10) & 0x1F) as i32;
    let frac = (bits & 0x03FF) as u32;
    if exp == 0 {
        if frac == 0 {
            return f32::from_bits(sign);
        }
        let mut f = frac;
        let mut e = -14i32;
        while (f & 0x0400) == 0 {
            f <<= 1;
            e -= 1;
        }
        f &= 0x03FF;
        return f32::from_bits(sign | (((e + 127) as u32) << 23) | (f << 13));
    }
    if exp == 31 {
        return f32::from_bits(sign | (0xFF << 23) | (frac << 13));
    }
    f32::from_bits(sign | (((exp - 15 + 127) as u32) << 23) | (frac << 13))
}

fn f32_to_f16(v: f32) -> u16 {
    let b = v.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    let exp = ((b >> 23) & 0xFF) as i32 - 127 + 15;
    let frac = b & 0x007F_FFFF;
    if exp <= 0 {
        if exp < -10 {
            return sign;
        }
        let m = (frac | 0x0080_0000) >> (1 - exp);
        return sign | ((m + 0x1000) >> 13) as u16;
    }
    if exp >= 31 {
        return sign | 0x7BFF; // clamp to finite f16 max
    }
    let rounded = frac + 0x1000;
    if (rounded & 0x0080_0000) != 0 {
        sign | (((exp + 1).min(30) as u16) << 10)
    } else {
        sign | ((exp as u16) << 10) | ((rounded >> 13) as u16)
    }
}

/// The tail's upward/backward clearance at a bind-space point: the strands and the tail mesh under them both take
/// it, so no bare mesh shows between the strands (owner 12-17).
pub fn tail_clear(p: [f32; 3]) -> [f32; 3] {
    let ty = ((p[1] - 0.11) / 0.06).clamp(0.0, 1.0);
    let ty = ty * ty * (3.0 - 2.0 * ty);
    let tz = ((-0.06 - p[2]) / 0.06).clamp(0.0, 1.0);
    let tz = tz * tz * (3.0 - 2.0 * tz);
    let clear = ty * tz;
    [0.0, 0.016 * clear, 0.018 * clear]
}

/// Backward (+Y) pull of the tail mesh's body-facing side under its strands: along the hanging tail (Z below -0.15)
/// that side sat at Y 0.135 while the innermost strands start at 0.161 (measured on the fox tail
/// beltattachmentnovelty_mr1_000 + its strands), so bare mesh showed behind the fur (owner 12-18). Mesh only.
pub fn tail_inner_fill(p: [f32; 3]) -> f32 {
    const CENTRE: f32 = 0.178;
    if p[1] >= CENTRE || p[2] >= -0.12 {
        return 0.0;
    }
    let wz = ((-0.12 - p[2]) / 0.06).clamp(0.0, 1.0);
    let wz = wz * wz * (3.0 - 2.0 * wz);
    0.026 * ((CENTRE - p[1]) / 0.044).clamp(0.0, 1.0) * wz
}

/// The tail mesh (a VB payload) with `tail_clear` and `tail_inner_fill`, then moved by `shift`.
pub fn tail_vb_payload(payload: &[u8], n: u32, shift: [f32; 3]) -> Option<Vec<u8>> {
    let cleared = displace_vb_payload(payload, n, |p| {
        let mut d = tail_clear(p);
        d[1] += tail_inner_fill(p);
        d
    })?;
    if shift == [0.0; 3] {
        Some(cleared)
    } else {
        shift_vb_payload(&cleared, n, shift)
    }
}

/// Translates every point of a tail strand payload by `shift` plus smooth upward/backward clearance
/// along the entire top/back ridge of the tail (root to tip, no Z-cutoff seam).
pub fn shift_strand_payload(payload: &[u8], n: u32, shift: [f32; 3]) -> Vec<u8> {
    let mut out = payload.to_vec();
    let count = (n as usize).min(out.len() / 8);
    for i in 0..count {
        let o = i * 8;
        let x = f16_to_f32(u16::from_le_bytes([out[o], out[o + 1]]));
        let y = f16_to_f32(u16::from_le_bytes([out[o + 2], out[o + 3]]));
        let z = f16_to_f32(u16::from_le_bytes([out[o + 4], out[o + 5]]));
        let [_, dy_clear, dz_clear] = tail_clear([x, y, z]);
        out[o..o + 2].copy_from_slice(&f32_to_f16(x + shift[0]).to_le_bytes());
        out[o + 2..o + 4].copy_from_slice(&f32_to_f16(y + shift[1] + dy_clear).to_le_bytes());
        out[o + 4..o + 6].copy_from_slice(&f32_to_f16(z + shift[2] + dz_clear).to_le_bytes());
    }
    out
}

/// Translates every vertex of a VB payload by a constant bind-space offset `shift` (just shifts header `off`).
pub fn shift_vb_payload(payload: &[u8], n: u32, shift: [f32; 3]) -> Option<Vec<u8>> {
    if payload.len() != 0x20 + 8 * n as usize || n == 0 {
        return None;
    }
    let rd_f32 = |o: usize| f32::from_le_bytes([payload[o], payload[o + 1], payload[o + 2], payload[o + 3]]);
    let rot = u32_at(payload, 0x0C);
    if rot > 2 {
        return None;
    }
    let ds = match rot {
        0 => [shift[2], shift[1], -shift[0]],
        1 => [shift[2], shift[0], shift[1]],
        _ => shift,
    };
    let mut out = payload.to_vec();
    for j in 0..3 {
        let v = rd_f32(j * 4) + ds[j];
        out[j * 4..j * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    Some(out)
}

pub fn is_cat_fursuit_row(row: &Row) -> bool {
    row.rig == Rig::Fr1
        && (row.label.starts_with("fur_1a63cd8e") || row.label.starts_with("costumeanimal_mr1_005"))
}

/// Smooth horizontal slimming (X inward by up to 9%) for the female-fitted Cat suit (`fur_1a63cd8e`)
/// across torso/hips/upper thighs, tapering smoothly to 0 at shoulders/ankles so rig alignment stays exact.
pub fn cat_slim_dx(p: [f32; 3]) -> f32 {
    let z_lo = ((p[2] + 0.45) / 0.15).clamp(0.0, 1.0);
    let z_hi = ((0.42 - p[2]) / 0.12).clamp(0.0, 1.0);
    let wz = z_lo * z_lo * (3.0 - 2.0 * z_lo) * z_hi * z_hi * (3.0 - 2.0 * z_hi);
    -p[0] * 0.09 * wz
}

/// Extra forward (-Y) chest offset for Cat suit (zero: `breast_disp` already handles rounded bust contour +
/// upper-sternum/clavicle clearance identically to Fox suit; an extra sternum oval flattened the cleavage valley).
fn cat_chest_dy(_p: [f32; 3]) -> f32 {
    0.0
}

/// Mesh-only tuck at the neck front and the shoulder tops near the neck: there the stock suit mesh sits in front of
/// (front of the neck, Z 0.42-0.46, |X| < 0.08: up to 5.8 cm) and above (shoulder tops, |X| 0.08: up to 0.9 cm) the
/// nearest strands (measured on the Cat suit, costumeanimal_mr1_004 + fur_1a63cd8e), so bare mesh showed through the fur
/// at the collarbone (owner 12-18). Moves the mesh back (+Y) and down (-Z) under the strands; strands keep their place.
pub fn collar_tuck(p: [f32; 3]) -> [f32; 3] {
    let s = |t: f32| {
        let t = t.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let ax = p[0].abs();
    let mut d = [0.0; 3];
    if p[1] < 0.0 && ax < 0.14 && p[2] > 0.36 {
        d[1] = 0.014 * s((0.14 - ax) / 0.06) * s((p[2] - 0.36) / 0.05) * s(-p[1] / 0.03);
    }
    if ax > 0.03 && ax < 0.16 && p[1].abs() < 0.07 && p[2] > 0.38 {
        d[2] = -0.010 * s((ax - 0.03) / 0.03) * s((0.16 - ax) / 0.04) * s((0.07 - p[1].abs()) / 0.03) * s((p[2] - 0.38) / 0.04);
    }
    d
}

/// Backward (+Y) fill of the buttock cleft on female-fitted suits: the fr1 fit follows Lucia's cleft, 3.4-3.8 cm
/// below the cheeks at the centre line over Z -0.18..-0.30 (measured on the fox body, costumeanimal_mr1_005), and the
/// fur parted into a V there (owner 12-18 "triangular butt cheek separation"). Mesh and strands both take it.
pub fn glute_fill(p: [f32; 3]) -> f32 {
    let s = |t: f32| {
        let t = t.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    if p[1] <= 0.0 || p[0].abs() >= 0.065 || p[2] >= -0.10 || p[2] <= -0.42 {
        return 0.0;
    }
    let wx = s((0.065 - p[0].abs()) / 0.055);
    let wz = s((-0.10 - p[2]) / 0.08) * s((p[2] + 0.42) / 0.08);
    let wy = s(p[1] / 0.03);
    0.030 * wx * wz * wy
}

/// Applies `breast_disp` (and optional Cat slimming/chest clearance) to a strand payload (`n` x 8-byte `{f16 x, f16 y, f16 z, u16 w}`).
pub fn morph_strand_payload(payload: &[u8], n: u32, m: ChestMorph) -> Vec<u8> {
    morph_strand_payload_for(payload, n, m, false)
}

pub fn morph_strand_payload_for(payload: &[u8], n: u32, m: ChestMorph, cat_slim: bool) -> Vec<u8> {
    let mut out = payload.to_vec();
    let count = (n as usize).min(out.len() / 8);
    for i in 0..count {
        let o = i * 8;
        let x = f16_to_f32(u16::from_le_bytes([out[o], out[o + 1]]));
        let y = f16_to_f32(u16::from_le_bytes([out[o + 2], out[o + 3]]));
        let z = f16_to_f32(u16::from_le_bytes([out[o + 4], out[o + 5]]));
        let mut d = breast_disp([x, y, z], m);
        d[1] += glute_fill([x, y, z]);
        if cat_slim {
            d[1] += cat_chest_dy([x, y, z]);
        }
        // Extra +5 mm forward clearance on morphed chest strands so breathing never pokes mesh through fur.
        if d[1] < -0.002 {
            d[1] -= 0.005 * (d[1].abs() / 0.025).clamp(0.0, 1.0);
        }
        // Smooth radial outward + backward clearance across upper butt, lower back, and waist/hip sides
        // (gentle upper taper to z=+0.24 avoids any V-shadow shelf across the lower back while leaving upper back >=0.25 untouched; arms |x| >= 0.25 untouched).
        if y > -0.04 && z > -0.32 && z < 0.24 && x.abs() < 0.25 {
            let z_lo = ((z + 0.32) / 0.12).clamp(0.0, 1.0);
            let z_hi = ((0.24 - z) / 0.16).clamp(0.0, 1.0);
            let wz = z_lo * z_lo * (3.0 - 2.0 * z_lo) * z_hi * z_hi * (3.0 - 2.0 * z_hi);
            let wx_t = ((0.25 - x.abs()) / 0.04).clamp(0.0, 1.0);
            let wx = wx_t * wx_t * (3.0 - 2.0 * wx_t);
            let wy_t = ((y + 0.04) / 0.08).clamp(0.0, 1.0);
            let wy = wy_t * wy_t * (3.0 - 2.0 * wy_t);
            let w = wz * wx * wy;
            let yp = y.max(0.0);
            let r = (x * x + yp * yp).sqrt();
            if r > 0.04 {
                d[0] += (x / r) * 0.014 * w;
                d[1] += (yp / r) * 0.014 * w;
            }
            if y > 0.02 {
                let by = ((y - 0.02) / 0.06).clamp(0.0, 1.0);
                let by = by * by * (3.0 - 2.0 * by);
                d[1] += 0.008 * w * by;
            }
        }
        if d[0] == 0.0 && d[1] == 0.0 && d[2] == 0.0 {
            continue;
        }
        out[o..o + 2].copy_from_slice(&f32_to_f16(x + d[0]).to_le_bytes());
        out[o + 2..o + 4].copy_from_slice(&f32_to_f16(y + d[1]).to_le_bytes());
        out[o + 4..o + 6].copy_from_slice(&f32_to_f16(z + d[2]).to_le_bytes());
    }
    out
}

/// Applies `breast_disp` to a VB payload (32-byte header `+0x60..+0x80` + `n` x 8-byte quantized words).
/// Expands the VB box (`off`/`sc`) if any morphed vertex leaves the current box; axis mode (`+0x6C`) untouched.
pub fn morph_vb_payload(payload: &[u8], n: u32, m: ChestMorph) -> Option<Vec<u8>> {
    morph_vb_payload_for(payload, n, m, false)
}

pub fn morph_vb_payload_for(payload: &[u8], n: u32, m: ChestMorph, cat_slim: bool) -> Option<Vec<u8>> {
    displace_vb_payload(payload, n, |w| {
        let mut d = breast_disp(w, m);
        d[1] += glute_fill(w);
        let t = collar_tuck(w);
        d[1] += t[1];
        d[2] += t[2];
        if cat_slim {
            d[1] += cat_chest_dy(w);
        }
        d
    })
}

/// Moves every vertex of a VB payload by `disp` of its bind-space position, widening the quantisation box as needed.
fn displace_vb_payload(payload: &[u8], n: u32, disp: impl Fn([f32; 3]) -> [f32; 3]) -> Option<Vec<u8>> {
    let count = n as usize;
    if payload.len() != 0x20 + 8 * count || count == 0 {
        return None;
    }
    let rd_f32 = |o: usize| f32::from_le_bytes([payload[o], payload[o + 1], payload[o + 2], payload[o + 3]]);
    let off = [rd_f32(0) as f64, rd_f32(4) as f64, rd_f32(8) as f64];
    let rot = u32_at(payload, 0x0C);
    let sc = [rd_f32(0x10) as f64, rd_f32(0x14) as f64, rd_f32(0x18) as f64];
    if rot > 2 || sc.iter().any(|&v| !v.is_finite() || v <= 0.0) {
        return None;
    }
    let mut stored = Vec::with_capacity(count);
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for i in 0..count {
        let o = 0x20 + i * 8;
        let w0 = u16::from_le_bytes([payload[o], payload[o + 1]]) as u32;
        let w1 = u16::from_le_bytes([payload[o + 2], payload[o + 3]]) as u32;
        let w2 = u16::from_le_bytes([payload[o + 4], payload[o + 5]]) as u32;
        let w3 = u16::from_le_bytes([payload[o + 6], payload[o + 7]]) as u32;
        let c = [((w1 << 8) | (w0 >> 8)) as f64, ((w2 << 8) | (w0 & 255)) as f64, w3 as f64];
        let s = [c[0] * sc[0] + off[0], c[1] * sc[1] + off[1], c[2] * sc[2] + off[2]];
        let w = match rot {
            0 => [-s[2] as f32, s[1] as f32, s[0] as f32],
            1 => [s[1] as f32, s[2] as f32, s[0] as f32],
            _ => [s[0] as f32, s[1] as f32, s[2] as f32],
        };
        let d = disp(w);
        let nw = [w[0] as f64 + d[0] as f64, w[1] as f64 + d[1] as f64, w[2] as f64 + d[2] as f64];
        let ns = match rot {
            0 => [nw[2], nw[1], -nw[0]],
            1 => [nw[2], nw[0], nw[1]],
            _ => [nw[0], nw[1], nw[2]],
        };
        for j in 0..3 {
            lo[j] = lo[j].min(ns[j]);
            hi[j] = hi[j].max(ns[j]);
        }
        stored.push(ns);
    }
    let tops = [((1u32 << 24) - 1) as f64, ((1u32 << 24) - 1) as f64, ((1u32 << 16) - 1) as f64];
    let mut new_off = off;
    let mut new_sc = sc;
    for j in 0..3 {
        let cur_hi = off[j] + sc[j] * tops[j];
        if lo[j] < off[j] || hi[j] > cur_hi {
            let mn = lo[j].min(off[j]);
            let mx = hi[j].max(cur_hi);
            new_off[j] = mn;
            new_sc[j] = ((mx - mn) / tops[j]).max(1e-7);
        }
    }
    let mut out = payload.to_vec();
    for j in 0..3 {
        out[j * 4..j * 4 + 4].copy_from_slice(&(new_off[j] as f32).to_le_bytes());
        out[0x10 + j * 4..0x10 + j * 4 + 4].copy_from_slice(&(new_sc[j] as f32).to_le_bytes());
    }
    for (i, ns) in stored.iter().enumerate() {
        let o = 0x20 + i * 8;
        let mut c = [0u32; 3];
        for j in 0..3 {
            c[j] = ((ns[j] - new_off[j]) / new_sc[j]).round().clamp(0.0, tops[j]) as u32;
        }
        let w0 = (((c[0] & 255) << 8) | (c[1] & 255)) as u16;
        let w1 = (c[0] >> 8) as u16;
        let w2 = (c[1] >> 8) as u16;
        let w3 = c[2] as u16;
        out[o..o + 2].copy_from_slice(&w0.to_le_bytes());
        out[o + 2..o + 4].copy_from_slice(&w1.to_le_bytes());
        out[o + 4..o + 6].copy_from_slice(&w2.to_le_bytes());
        out[o + 6..o + 8].copy_from_slice(&w3.to_le_bytes());
    }
    Some(out)
}

/// A cheap signature of a ped's appearance list (the element array bytes): changes on every re-dress.
pub fn fnv64(data: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in data {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

// ------------------------------------------------------------------------------------------------ sha256 (FIPS 180-4)

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01,
    0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc,
    0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147,
    0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08,
    0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
    0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub struct Sha256 {
    h: [u32; 8],
    buf: [u8; 64],
    len: usize,
    total: u64,
}

impl Sha256 {
    pub fn new() -> Self {
        Sha256 {
            h: [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19],
            buf: [0; 64],
            len: 0,
            total: 0,
        }
    }
    fn block(&mut self, blk: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([blk[4 * i], blk[4 * i + 1], blk[4 * i + 2], blk[4 * i + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = h.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (x, y) in self.h.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *x = x.wrapping_add(y);
        }
    }
    /// Whole 64-byte blocks of `data` (a multiple of 64 bytes): the CPU's SHA extensions when it has them.
    fn blocks(&mut self, data: &[u8]) {
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("sha")
            && std::arch::is_x86_feature_detected!("sse2")
            && std::arch::is_x86_feature_detected!("ssse3")
            && std::arch::is_x86_feature_detected!("sse4.1")
        {
            // SAFETY: the features were just detected
            unsafe { blocks_shani(&mut self.h, data) };
            return;
        }
        for c in data.chunks_exact(64) {
            self.block(c.try_into().unwrap());
        }
    }
    pub fn update(&mut self, mut data: &[u8]) {
        self.total += data.len() as u64;
        if self.len > 0 {
            let k = (64 - self.len).min(data.len());
            self.buf[self.len..self.len + k].copy_from_slice(&data[..k]);
            self.len += k;
            data = &data[k..];
            if self.len < 64 {
                return;
            }
            let b = self.buf;
            self.block(&b);
            self.len = 0;
        }
        // whole blocks are hashed straight from the input: no copy through `buf` (key bodies run to hundreds of KB)
        let whole = data.len() & !63;
        self.blocks(&data[..whole]);
        let rest = &data[whole..];
        self.buf[..rest.len()].copy_from_slice(rest);
        self.len = rest.len();
    }
    pub fn finish(mut self) -> [u8; 32] {
        let bits = self.total.wrapping_mul(8);
        self.update(&[0x80]);
        while self.len != 56 {
            self.update(&[0]);
        }
        self.buf[56..].copy_from_slice(&bits.to_be_bytes());
        let b = self.buf;
        self.block(&b);
        let mut o = [0u8; 32];
        for (i, v) in self.h.iter().enumerate() {
            o[4 * i..4 * i + 4].copy_from_slice(&v.to_be_bytes());
        }
        o
    }
}

/// SHA-256 compression of whole blocks with the x86 SHA extensions (the Intel reference sequence). Same result as `Sha256::block`.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sha,sse2,ssse3,sse4.1")]
unsafe fn blocks_shani(h: &mut [u32; 8], data: &[u8]) {
    use std::arch::x86_64::*;
    let be = _mm_set_epi64x(0x0c0d_0e0f_0809_0a0b, 0x0405_0607_0001_0203);
    let tmp = _mm_shuffle_epi32(_mm_loadu_si128(h.as_ptr() as *const __m128i), 0xB1); // CDAB
    let mut s1 = _mm_shuffle_epi32(_mm_loadu_si128(h.as_ptr().add(4) as *const __m128i), 0x1B); // EFGH
    let mut s0 = _mm_alignr_epi8(tmp, s1, 8); // ABEF
    s1 = _mm_blend_epi16(s1, tmp, 0xF0); // CDGH
    for blk in data.chunks_exact(64) {
        let (save0, save1) = (s0, s1);
        let p = blk.as_ptr() as *const __m128i;
        let mut m = [
            _mm_shuffle_epi8(_mm_loadu_si128(p), be),
            _mm_shuffle_epi8(_mm_loadu_si128(p.add(1)), be),
            _mm_shuffle_epi8(_mm_loadu_si128(p.add(2)), be),
            _mm_shuffle_epi8(_mm_loadu_si128(p.add(3)), be),
        ];
        for i in 0..16 {
            if i >= 4 {
                let t = _mm_add_epi32(_mm_sha256msg1_epu32(m[i % 4], m[(i + 1) % 4]), _mm_alignr_epi8(m[(i + 3) % 4], m[(i + 2) % 4], 4));
                m[i % 4] = _mm_sha256msg2_epu32(t, m[(i + 3) % 4]);
            }
            let msg = _mm_add_epi32(m[i % 4], _mm_loadu_si128(K.as_ptr().add(4 * i) as *const __m128i));
            s1 = _mm_sha256rnds2_epu32(s1, s0, msg);
            s0 = _mm_sha256rnds2_epu32(s0, s1, _mm_shuffle_epi32(msg, 0x0E));
        }
        s0 = _mm_add_epi32(s0, save0);
        s1 = _mm_add_epi32(s1, save1);
    }
    let t = _mm_shuffle_epi32(s0, 0x1B); // FEBA
    let u = _mm_shuffle_epi32(s1, 0xB1); // DCHG
    _mm_storeu_si128(h.as_mut_ptr() as *mut __m128i, _mm_blend_epi16(t, u, 0xF0)); // DCBA
    _mm_storeu_si128(h.as_mut_ptr().add(4) as *mut __m128i, _mm_alignr_epi8(u, t, 8)); // HGFE
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut s = Sha256::new();
    s.update(data);
    s.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tail_mesh_follows_its_strands_clearance() {
        // one vertex at the tail root's top (y 0.20, z -0.15), stored unrotated (rot 2) with unit-ish scale
        let mut vb = vec![0u8; 0x28];
        for (j, v) in [0.0f32, 0.0, -1.0].iter().enumerate() {
            vb[j * 4..j * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        vb[0x0C..0x10].copy_from_slice(&2u32.to_le_bytes());
        for j in 0..3 {
            vb[0x10 + j * 4..0x14 + j * 4].copy_from_slice(&(if j < 2 { 1e-6f32 } else { 1e-4 }).to_le_bytes());
        }
        let (cy, cz) = ((0.20f64 / 1e-6) as u32, ((-0.15f64 + 1.0) / 1e-4) as u32);
        vb[0x20..0x22].copy_from_slice(&(cy as u16 & 255).to_le_bytes());
        vb[0x22..0x24].copy_from_slice(&0u16.to_le_bytes());
        vb[0x24..0x26].copy_from_slice(&((cy >> 8) as u16).to_le_bytes());
        vb[0x26..0x28].copy_from_slice(&(cz as u16).to_le_bytes());
        let out = tail_vb_payload(&vb, 1, [0.0; 3]).unwrap();
        let rd = |b: &[u8], o: usize| f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) as f64;
        let w = |b: &[u8], o: usize| u16::from_le_bytes([b[o], b[o + 1]]) as u32;
        let y = (((w(&out, 0x24) << 8) | (w(&out, 0x20) & 255)) as f64) * rd(&out, 0x14) + rd(&out, 4);
        let z = w(&out, 0x26) as f64 * rd(&out, 0x18) + rd(&out, 8);
        let c = tail_clear([0.0, 0.20, -0.15]);
        assert!((y - (0.20 + c[1] as f64)).abs() < 1e-3 && (z - (-0.15 + c[2] as f64)).abs() < 1e-3, "y {y} z {z}");
        assert!(c[1] > 0.01 && c[2] > 0.01);
    }

    #[test]
    fn shared_refusal_keeps_polling_after_fast_retries() {
        // quiet (no pass owed), shared refusal pending, clock reached: poll
        assert!(shared_poll_due(false, 5, 1000, 1000));
        assert!(!shared_poll_due(false, 5, 999, 1000), "not before the gap");
        assert!(!shared_poll_due(false, 0, 5000, 1000), "nothing refused: quiet");
        assert!(!shared_poll_due(true, 5, 5000, 1000), "a pass is already running");
        // the fast retries run dry long before a menu ped lets go
        let (mut run, mut left) = pass_due(7, 1, true, 0);
        let mut n = 0u32;
        while run {
            n += 1;
            (run, left) = pass_due(7, 7, true, left);
        }
        assert_eq!(left, 0);
        assert!(n as u64 * 33 < 2_000, "fast retries span under 2 s");
        assert!(shared_poll_due(run, SHARED_POLLS, 2_000, 1_000));
        assert!(SHARED_POLLS as u64 * SHARED_POLL_MS >= 30_000);
    }

    #[test]
    fn mesh_patch_pass_due_retries_after_redress() {
        // a re-dress: a pass now and RETRY_PASSES more, then quiet
        let (mut run, mut left) = pass_due(7, 1, true, 0);
        assert!(run);
        assert_eq!(left, RETRY_PASSES);
        let mut n = 0;
        loop {
            (run, left) = pass_due(7, 7, true, left);
            if !run {
                break;
            }
            n += 1;
        }
        assert_eq!(n, RETRY_PASSES as usize);
        assert_eq!(pass_due(7, 7, true, 0), (false, 0));
        // a lost patch always runs and does not spend a retry
        assert_eq!(pass_due(7, 7, false, 0), (true, 0));
        assert_eq!(pass_due(7, 7, false, 3), (true, 3));
        // a new re-dress during retries starts them again
        assert_eq!(pass_due(9, 7, true, 2), (true, RETRY_PASSES));
    }

    #[test]
    fn mesh_patch_sha256_hardware_path_matches_the_portable_one() {
        let data: Vec<u8> = (0..5000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
        for len in [0usize, 1, 55, 56, 63, 64, 65, 127, 128, 129, 1000, 4096, 5000] {
            let mut soft = Sha256::new();
            let whole = len & !63;
            for c in data[..whole].chunks_exact(64) {
                soft.block(c.try_into().unwrap());
            }
            soft.total = whole as u64;
            soft.update(&data[whole..len]);
            assert_eq!(soft.finish(), sha256(&data[..len]), "len {len}");
        }
    }

    #[test]
    fn mesh_patch_sha256_vectors() {
        assert_eq!(hex(&sha256(b"")), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(hex(&sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let long = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        assert_eq!(hex(&sha256(long)), "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");
        let big = vec![0x61u8; 1_000_000];
        assert_eq!(hex(&sha256(&big)), "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
        let mut s = Sha256::new();
        for c in long.chunks(7) {
            s.update(c);
        }
        assert_eq!(s.finish(), sha256(long));
    }

    #[test]
    fn mesh_patch_config() {
        assert_eq!(parse_config("").0, Config::default());
        assert!(!Config::default().strands);
        let (c, w) = parse_config("mesh_patch = off\nmesh_patch_header = off\nmesh_patch_clamp_mm = 12.5\nmesh_patch_strands = on");
        assert_eq!(c, Config { on: false, header: false, clamp_mm: 12.5, strands: true });
        assert!(w.is_empty());
        let (c, w) = parse_config("mesh_patch = maybe\nmesh_patch_clamp_mm = x\nmesh_patch_strands = bogus");
        assert_eq!(c, Config::default());
        assert_eq!(w.len(), 3);
    }

    fn vb_header(n: u32) -> Vec<u8> {
        let mut h = vec![0u8; HDR];
        h[0..4].copy_from_slice(&VB_MAGIC.to_le_bytes());
        // slot 2 (normals) right after the positions: offset/2 << 8 | type
        let off = 0x80 + 8 * n;
        h[8..12].copy_from_slice(&(((off / 2) << 8) | 0x43).to_le_bytes());
        h[0x6C..0x70].copy_from_slice(&1u32.to_le_bytes());
        h
    }

    #[test]
    fn mesh_patch_block_layouts() {
        assert_eq!(vb_count(&vb_header(1116)), Some(1116));
        let mut bad = vb_header(10);
        bad[0] = 0x43;
        assert_eq!(vb_count(&bad), None);
        assert_eq!(vb_count(&vec![0u8; HDR]), None);
        let mut s = vec![0u8; HDR];
        let (ns, npt) = (6u16, 30u32);
        let ps = 0x43Cu32;
        s[0x44..0x48].copy_from_slice(&ps.to_le_bytes());
        s[0x48..0x4C].copy_from_slice(&(ps + ns as u32 * npt * 8).to_le_bytes());
        s[0x58..0x5A].copy_from_slice(&ns.to_le_bytes());
        s[0x5C..0x60].copy_from_slice(&npt.to_le_bytes());
        assert_eq!(strand_layout(&s), Some((ps, 180)));
        assert_eq!(body_at(Kind::Strand, &s), Some((ps as usize, 180)));
        s[0x48] ^= 8;
        assert_eq!(strand_layout(&s), None);
    }

    fn row(kind: Kind, n: u32, box_changed: bool, clamp: f32, orig: [u8; 32], words: [u8; 32]) -> Row {
        Row {
            id: "x".into(),
            kind,
            rig: Rig::Fr1,
            label: "l".into(),
            entry: 1,
            block: 0,
            n,
            orig,
            words,
            payload_sha: [0; 32],
            payload_bytes: payload_len(kind, n),
            box_changed,
            clamped: 0,
            clamp_max_mm: clamp,
            box_sha: (kind == Kind::Vb).then_some([0; 32]),
        }
    }

    #[test]
    fn mesh_patch_key_and_lookup() {
        let h = vb_header(4);
        let words = vec![7u8; 32];
        let mut cat = h.clone();
        cat.extend_from_slice(&words);
        let k = key_hash(Kind::Vb, &h, &words);
        assert_eq!(k, sha256(&cat));
        let rows = vec![row(Kind::Vb, 4, false, 0.0, k, sha256(&words)), row(Kind::Vb, 5, false, 0.0, [1; 32], [2; 32])];
        let l = Lookup::new(&rows);
        assert!(l.has(Kind::Vb, 4) && !l.has(Kind::Strand, 4));
        // on an orig key hit, the words-hash closure must not be evaluated
        assert_eq!(l.find(&rows, Kind::Vb, 4, &k, || panic!("words hash called on orig hit")), Ok(0));
        // same words, other header: refused but told apart
        let mut h2 = h.clone();
        h2[0x60] = 1;
        assert_eq!(l.find(&rows, Kind::Vb, 4, &key_hash(Kind::Vb, &h2, &words), || sha256(&words)), Err(true));
        assert_eq!(l.find(&rows, Kind::Vb, 4, &[9; 32], || [9; 32]), Err(false));
        assert_eq!(l.find(&rows, Kind::Strand, 4, &[9; 32], || panic!("words hash called on empty bucket")), Err(false));
        // strand key: only +0x44..+0x4C and +0x58..+0x60 of the header count
        let mut sh = vec![0u8; HDR];
        sh[0x44] = 1;
        sh[0x58] = 2;
        let mut sh2 = sh.clone();
        sh2[0x10] = 9;
        assert_eq!(key_hash(Kind::Strand, &sh, &words), key_hash(Kind::Strand, &sh2, &words));
        sh2[0x5C] = 9;
        assert_ne!(key_hash(Kind::Strand, &sh, &words), key_hash(Kind::Strand, &sh2, &words));
    }

    #[test]
    fn mesh_patch_plan_modes() {
        let n = 2;
        let payload: Vec<u8> = (0..payload_len(Kind::Vb, n) as u8).collect();
        let boxp = vec![0xAAu8; 16];
        let on = Config::default();
        let off = Config { header: false, ..on };
        // box unchanged: words only, either mode
        let r = row(Kind::Vb, n, false, 0.0, [0; 32], [0; 32]);
        assert_eq!(plan(&r, &on, &payload, Some(&boxp), 0x80).unwrap(), (0x80, payload[0x20..].to_vec()));
        // box grown: header mode writes from +0x60 (header then words)
        let r = row(Kind::Vb, n, true, 40.0, [0; 32], [0; 32]);
        assert_eq!(plan(&r, &on, &payload, Some(&boxp), 0x80).unwrap(), (0x60, payload.clone()));
        // in-box mode: refused past the clamp limit, else the box words
        assert!(plan(&r, &off, &payload, Some(&boxp), 0x80).is_err());
        let r = row(Kind::Vb, n, true, 1.0, [0; 32], [0; 32]);
        assert_eq!(plan(&r, &off, &payload, Some(&boxp), 0x80).unwrap(), (0x80, boxp.clone()));
        let s = row(Kind::Strand, n, false, 0.0, [0; 32], [0; 32]);
        assert_eq!(plan(&s, &on, &boxp, None, 0x43C).unwrap(), (0x43C, boxp.clone()));
    }

    #[test]
    fn mesh_patch_shared_rule() {
        assert_eq!(may_patch(Rig::Fr1, &[User::Ours(Rig::Fr1)]), Ok(()));
        assert_eq!(may_patch(Rig::Fr1, &[User::Ours(Rig::Fr1), User::Ours(Rig::Fr1)]), Ok(()));
        assert_eq!(may_patch(Rig::Fr1, &[User::Ours(Rig::Fr1), User::Other]), Err("shared"));
        assert_eq!(may_patch(Rig::Fr1, &[User::Ours(Rig::Mr1)]), Err("rig"));
        assert_eq!(may_patch(Rig::Fr1, &[User::Ours(Rig::Mr1), User::Other]), Err("rig"));
        assert_eq!(may_patch(Rig::Fr1, &[User::Ours(Rig::Fr1), User::Ours(Rig::Mr1), User::Other]), Err("rig"));
        assert_eq!(may_patch(Rig::Fr1, &[User::OursUnknown]), Err("rig"));
        assert_eq!(may_patch(Rig::Fr1, &[User::OursUnknown, User::Other]), Err("rig"));
        assert_eq!(may_patch(Rig::Mr1, &[]), Err("unused"));
    }

    #[test]
    fn mesh_patch_index_parse() {
        let p = vec![1u8; payload_len(Kind::Vb, 3)];
        let b = vec![2u8; 24];
        let mut t = String::from("# c\n");
        t.push_str(&COLS.join("\t"));
        t.push('\n');
        let line = |id: &str, kind: &str, n: u32, bytes: usize, bsha: &str| {
            format!(
                "{id}\t{kind}\tfr1\tlab\t67519\t0\t0x0\t{n}\t{}\t{}\t{}\t{}\t{bytes}\t1\t3\t4.5\t4.5\t{bsha}\n",
                hex(&[1; 32]),
                hex(&[2; 32]),
                hex(&[3; 32]),
                hex(&sha256(&p))
            )
        };
        t.push_str(&line("a-fr1", "vb", 3, p.len(), &hex(&sha256(&b))));
        t.push_str(&line("b-fr1", "vb", 3, 99, &hex(&sha256(&b)))); // size disagrees with n
        t.push_str(&line("c-fr1", "strand", 3, 24, "-"));
        t.push_str(&line("d fr1", "vb", 3, p.len(), "-")); // bad id
        let (rows, w) = parse_index(&t);
        assert_eq!(rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["a-fr1", "c-fr1"]);
        assert_eq!(w.len(), 2);
        assert_eq!(rows[0].clamp_max_mm, 4.5);
        assert!(verify_payload(&rows[0], &p, Some(&b)).is_ok());
        assert!(verify_payload(&rows[0], &p, Some(&p[..24])).is_err());
        assert!(verify_payload(&rows[0], &p, None).is_err());
        assert!(parse_index("id\tkind\n").1.len() == 1);
    }

    #[test]
    fn mesh_patch_chest_morph_roundtrip() {
        let m = ChestMorph { size: 0.88, fat: 0.3, height: 0.3, spacing: 0.1, ..ChestMorph::default() };
        // Front chest point moves forward (-Y); back chest point stays untouched.
        let df = breast_disp([0.095, -0.11, 0.25], m);
        assert!(df[1] < -0.04, "expected forward -Y breast protrusion, got {df:?}");
        assert_eq!(breast_disp([0.095, 0.11, 0.25], m), [0.0, 0.0, 0.0]);
        // Strand payload round-trip keeps 4th u16 untouched.
        let mut sp = Vec::new();
        for (x, y, z, w) in [(0.095f32, -0.11f32, 0.25f32, 0xABCDu16), (0.0, 0.12, 0.25, 0x1234)] {
            sp.extend_from_slice(&f32_to_f16(x).to_le_bytes());
            sp.extend_from_slice(&f32_to_f16(y).to_le_bytes());
            sp.extend_from_slice(&f32_to_f16(z).to_le_bytes());
            sp.extend_from_slice(&w.to_le_bytes());
        }
        let sp2 = morph_strand_payload(&sp, 2, m);
        assert_eq!(&sp2[6..8], &0xABCDu16.to_le_bytes());
        assert_eq!(&sp2[14..16], &0x1234u16.to_le_bytes());
        let y_new = f16_to_f32(u16::from_le_bytes([sp2[2], sp2[3]]));
        assert!(y_new < -0.15, "strand y moved forward: {y_new}");
        assert_eq!(&sp2[8..16], &sp[8..16], "back point unchanged");
        // VB payload round-trip (rot = 1) expands box and keeps axis mode.
        let mut vp = vec![0u8; 0x20 + 8];
        vp[0..4].copy_from_slice(&(-0.5f32).to_le_bytes());
        vp[4..8].copy_from_slice(&(-0.5f32).to_le_bytes());
        vp[8..12].copy_from_slice(&(-0.2f32).to_le_bytes());
        vp[12..16].copy_from_slice(&1u32.to_le_bytes()); // rot = 1
        vp[16..20].copy_from_slice(&(1e-5f32).to_le_bytes());
        vp[20..24].copy_from_slice(&(1e-5f32).to_le_bytes());
        vp[24..28].copy_from_slice(&(5e-6f32).to_le_bytes());
        // encode stored=[z=0.25, x=0.095, y=-0.11]
        let c0 = ((0.25f64 - (-0.5)) / 1e-5) as u32;
        let c1 = ((0.095f64 - (-0.5)) / 1e-5) as u32;
        let c2 = ((-0.11f64 - (-0.2)) / 5e-6) as u32;
        vp[0x20..0x22].copy_from_slice(&((((c0 & 255) << 8) | (c1 & 255)) as u16).to_le_bytes());
        vp[0x22..0x24].copy_from_slice(&((c0 >> 8) as u16).to_le_bytes());
        vp[0x24..0x26].copy_from_slice(&((c1 >> 8) as u16).to_le_bytes());
        vp[0x26..0x28].copy_from_slice(&(c2 as u16).to_le_bytes());
        let vp2 = morph_vb_payload(&vp, 1, m).unwrap();
        assert_eq!(&vp2[12..16], &1u32.to_le_bytes());
        assert_ne!(&vp2[0x20..], &vp[0x20..]);
    }

    fn labelled(id: &str, label: &str) -> Row {
        let mut r = row(Kind::Strand, 1, false, 0.0, [0; 32], [0; 32]);
        r.id = id.into();
        r.label = label.into();
        r
    }

    #[test]
    fn fur_rows_merge_with_the_hair_pack_by_id() {
        assert!(is_hair_row(&labelled("a", "hair_cs_e102126_mr1")));
        assert!(is_hair_row(&labelled("a", "935c3e48-e115576_10d4280f0_10")));
        assert!(!is_hair_row(&labelled("a", "fur_408405aa_lod0")));
        assert!(!is_hair_row(&labelled("a", "masksnovelty_mr1_048_fc_un_full")));
        // an old full pack still has (older) fur rows: the fur folder replaces them all
        let base = vec![labelled("h1", "hair_x"), labelled("f0", "fur_old"), labelled("f1", "fur_a")];
        let fur = vec![labelled("f1", "fur_a"), labelled("f2", "fur_b")];
        let (rows, from_fur) = merge_rows(base.clone(), fur);
        let got: Vec<(&str, bool)> = rows.iter().map(|r| r.id.as_str()).zip(from_fur.iter().copied()).collect();
        assert_eq!(got, vec![("h1", false), ("f1", true), ("f2", true)]);
        // no fur folder: the old pack's fur rows stay
        let (rows, _) = merge_rows(base, Vec::new());
        assert_eq!(rows.len(), 3);
        // no hair pack at all: fur only
        let (rows, from_fur) = merge_rows(Vec::new(), vec![labelled("f1", "fur_a")]);
        assert_eq!((rows.len(), from_fur), (1, vec![true]));
    }

    #[test]
    fn first_pass_gets_a_larger_budget_and_restore_waits_for_a_complete_walk() {
        assert_eq!(walk_budget_us(true, 2_000), FIRST_PASS_BUDGET_US);
        assert_eq!(walk_budget_us(false, 2_000), 2_000);
        // worn and ours still there: kept
        assert!(!restore_now(true, true, true, false, false));
        // dropped from a partial walk or a cutscene swap: kept while it holds our bytes
        assert!(!restore_now(false, true, true, false, true));
        assert!(!restore_now(false, true, true, true, false));
        // dropped from a complete walk: original back
        assert!(restore_now(false, true, true, false, false));
        // a block we no longer hold is "restored" (forgotten) even on a partial walk
        assert!(restore_now(false, true, false, false, true));
    }

    #[test]
    fn the_suit_clears_the_bra_and_the_briefs_on_a_flat_chest() {
        let m = ChestMorph::default();
        let cup = breast_disp([0.096, -0.12, 0.20], m);
        assert!(cup[1] <= -(0.008 + UNDERWEAR_CLEAR) * 0.9, "bra cup: {cup:?}");
        let briefs = breast_disp([0.0, -0.12, -0.12], m);
        assert!(briefs[1] <= -UNDERWEAR_CLEAR * 0.9, "briefs: {briefs:?}");
        assert_eq!(breast_disp([0.0, 0.05, -0.12], m), [0.0; 3], "the back stays flush");
        assert!((glute_fill([0.0, 0.06, -0.24]) - 0.030).abs() < 1e-4, "the cleft fills at the centre line");
        assert!((tail_inner_fill([0.0, 0.134, -0.30]) - 0.026).abs() < 1e-4, "the tail's inner side moves under its strands");
        assert_eq!(tail_inner_fill([0.0, 0.20, -0.30]), 0.0, "the tail's outer side stays");
        assert_eq!(tail_inner_fill([0.0, 0.13, -0.08]), 0.0, "the tail root stays");
        assert_eq!(glute_fill([0.08, 0.11, -0.24]), 0.0, "the cheeks stay");
        assert_eq!(glute_fill([0.0, -0.05, -0.24]), 0.0, "the front stays");
        assert_eq!(glute_fill([0.0, 0.10, 0.0]), 0.0, "the lower back stays");
        assert!(collar_tuck([0.0, -0.06, 0.44])[1] > 0.013, "the neck front tucks under its strands");
        assert!(collar_tuck([0.08, 0.0, 0.46])[2] < -0.009, "the shoulder tops by the neck sink");
        assert_eq!(collar_tuck([0.0, -0.06, 0.20]), [0.0; 3], "the chest stays");
        assert_eq!(collar_tuck([0.24, 0.0, 0.46]), [0.0; 3], "the outer shoulders stay");
    }

    #[test]
    fn a_suit_that_leaves_the_worn_lists_for_a_preview_keeps_its_fit_until_the_grace_ends() {
        assert!(hold_missing(false, true, 1_000, 1_000), "first pass without the block: kept");
        assert!(hold_missing(false, true, 1_000, 1_000 + MISSING_GRACE_MS - 1));
        assert!(!hold_missing(false, true, 1_000, 1_000 + MISSING_GRACE_MS), "still gone after the grace: restored");
        assert!(!hold_missing(false, false, 1_000, 1_000), "our bytes are gone: nothing to hold");
        assert!(!hold_missing(true, true, 1_000, 1_000), "listed: restore_now decides");
    }

    #[test]
    fn each_fur_item_logs_one_done_or_gave_up_line() {
        let mut t = ItemTracker::new();
        t.applied("408405aa", 0x1000, 1_000);
        t.applied("408405aa", 0x2000, 1_450);
        t.applied("408405aa", 0x2000, 1_900); // same block again: not counted
        t.refused("408405aa", 0x3000, 1_500);
        t.refused("73597fb1", 0x4000, 1_200);
        assert!(t.settle(false).is_empty(), "passes still owed: not yet");
        let lines = t.settle(true);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], "mesh_patch_done item=408405aa ms=450 blocks=2 refused=1");
        assert!(lines[1].starts_with("mesh_patch_gave_up item=73597fb1 refused=1"));
        assert!(t.settle(true).is_empty(), "said once");
        // a refusal later written: the refusal is dropped from the count; a re-equip starts a new run
        t.refused("73597fb1", 0x4000, 5_000);
        t.applied("73597fb1", 0x4000, 5_300);
        assert_eq!(t.settle(true), vec!["mesh_patch_done item=73597fb1 ms=300 blocks=1 refused=0".to_string()]);
    }

    /// The fur folder built by `pack.py --fur-from` parses whole, has no hair row and every payload verifies, when present.
    #[test]
    fn mesh_patch_fur_folder() {
        let mut dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/meshpatch/out").join(FUR_DIR);
        if !dir.exists() {
            // the author's build tree
            dir = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("larp-test/cac-menu/tools/meshpatch/out").join(FUR_DIR);
        }
        let Ok(text) = std::fs::read_to_string(dir.join(INDEX)) else { return };
        let (rows, w) = parse_index(&text);
        assert!(w.is_empty(), "{w:?}");
        assert!(!rows.is_empty() && rows.iter().all(|r| !is_hair_row(r)));
        for r in &rows {
            let p = std::fs::read(dir.join(format!("{}.bin", r.id))).unwrap();
            let b = (r.kind == Kind::Vb).then(|| std::fs::read(dir.join(format!("{}.box.bin", r.id))).unwrap());
            verify_payload(r, &p, b.as_deref()).unwrap();
        }
    }

    /// The shipped index (tools/meshpatch/out) parses whole and every payload hashes to its row, when present.
    #[test]
    fn mesh_patch_shipped_index() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/meshpatch/out").join(DIR);
        let Ok(text) = std::fs::read_to_string(dir.join(INDEX)) else { return };
        let (rows, w) = parse_index(&text);
        assert!(w.is_empty(), "{w:?}");
        assert!(!rows.is_empty());
        for r in &rows {
            let p = std::fs::read(dir.join(format!("{}.bin", r.id))).unwrap();
            let b = (r.kind == Kind::Vb).then(|| std::fs::read(dir.join(format!("{}.box.bin", r.id))).unwrap());
            verify_payload(r, &p, b.as_deref()).unwrap();
        }
    }
}
