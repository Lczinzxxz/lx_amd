//! The probe experiments, pure part: the E0 stability rounds, the E1 hat machine, the hat journal, the save signals,
//! the ownership scan and the forced autosave (findings/BR-probe-build.md). Test-suite tooling only; the player build
//! keeps the takeover machinery in `probe_logic`.

use crate::probe_logic::*;
use cac_core::{Game, GameError, Piece};

// ------------------------------------------------------------------------------------------------ E1 gate

/// The gate inputs. `None` = unknown, which BLOCKS (fail closed, GATE-POLICY.md).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GateRead {
    pub present: Option<bool>,
    pub loading: Option<bool>,
    pub paused: Option<bool>,
    pub vehicle: Option<bool>,
    pub model_ok: Option<bool>,
    pub draw_ok: Option<bool>,
    pub meta_ok: Option<bool>,
}

/// `None` = clear; otherwise the first reason, in a fixed order.
pub fn gate_block(g: &GateRead) -> Option<&'static str> {
    let need = |v: Option<bool>, want: bool, bad: &'static str, unknown: &'static str| match v {
        Some(x) if x == want => None,
        Some(_) => Some(bad),
        None => Some(unknown),
    };
    need(g.present, true, "no_player", "player_unknown")
        .or_else(|| need(g.loading, false, "loading", "loading_unknown"))
        .or_else(|| need(g.paused, false, "paused", "pause_unknown"))
        .or_else(|| need(g.vehicle, false, "in_vehicle", "vehicle_unknown"))
        .or_else(|| need(g.model_ok, true, "model_not_expected", "model_unknown"))
        .or_else(|| need(g.draw_ok, true, "no_draw_proxy", "draw_unknown"))
        .or_else(|| need(g.meta_ok, true, "no_metaped", "metaped_unknown"))
}


// ------------------------------------------------------------------------------------------------ item list

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProbeItem {
    pub item: u32,
    /// 'F', 'M' or 'U' (anything else is 'U').
    pub gender: char,
}

pub const MAX_ITEMS: usize = 1000;

/// One item per line: `item_hex [gender] [anything]`; `#` lines and blank lines skipped; duplicates dropped.
pub fn parse_items(text: &str) -> (Vec<ProbeItem>, Vec<String>) {
    let (mut out, mut warn) = (Vec::new(), Vec::new());
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut f = line.split_whitespace();
        let Some(id) = f.next().and_then(parse_hex_u32).filter(|x| *x != 0) else {
            warn.push(format!("line {}: no hex item id", n + 1));
            continue;
        };
        let gender = match f.next().map(|g| g.to_ascii_uppercase()) {
            Some(g) if g == "F" => 'F',
            Some(g) if g == "M" => 'M',
            _ => 'U',
        };
        if out.iter().any(|p: &ProbeItem| p.item == id) {
            continue;
        }
        if out.len() >= MAX_ITEMS {
            warn.push(format!("more than {MAX_ITEMS} items; the rest ignored"));
            break;
        }
        out.push(ProbeItem { item: id, gender });
    }
    (out, warn)
}

/// The built-in E0 item list: the same ids and genders as `dll/probe-items-default.txt` (generated from
/// catalog-kerosene.tsv and catalog-menyoo.tsv; the file carries the names; probe-pure checks both agree). Used when no
/// `probe_e0_items` file is beside the DLL.
pub const DEFAULT_ITEMS: &[(u32, char)] = &[
    (0x6e2a9db7, 'F'), (0x00da247c, 'F'), (0x01e19206, 'F'), (0x02329f04, 'F'), (0x06ce9b27, 'F'), (0x03a335c5, 'F'),
    (0x39fc8baa, 'F'), (0x018d43c4, 'F'), (0x02693b83, 'F'), (0x008ef27d, 'F'), (0x5eb877b8, 'F'), (0x06ac526e, 'F'),
    (0x01392584, 'F'), (0x51a1206f, 'F'), (0x14a3ed98, 'F'), (0x1c9106fd, 'F'), (0x0b8eb58b, 'F'), (0x00eb36e5, 'F'),
    (0x006fcbca, 'F'), (0x31605944, 'F'), (0x07f6b766, 'F'), (0x058d22f6, 'F'), (0x008eb657, 'F'), (0x02d135cb, 'F'),
    (0x068c4c99, 'F'), (0x016e4f77, 'F'), (0x0099f1ef, 'F'), (0x00897030, 'F'), (0x00aa9854, 'F'), (0x12510f45, 'F'),
    (0x05aaf38d, 'F'), (0x002530c0, 'F'), (0x06cda1e6, 'F'), (0x063f7dd9, 'F'), (0x4f08b5c2, 'F'), (0x0366d6ea, 'F'),
    (0x2d366a6f, 'F'), (0x01338471, 'F'), (0x60740e83, 'F'), (0x07e3474a, 'F'), (0x00c510c1, 'F'), (0x011a40fe, 'F'),
    (0x001fb041, 'F'), (0x00a6056c, 'F'), (0x00aee4ee, 'F'), (0x00b5b40e, 'F'), (0x0108d9c1, 'F'), (0x0109f0ef, 'F'),
    (0x01193d8c, 'F'), (0x012de0b7, 'F'), (0x02b7f402, 'M'), (0x03800c02, 'M'), (0x04317fa0, 'M'), (0x06df1abc, 'M'),
    (0x08e5805d, 'M'), (0x44dbe88b, 'M'), (0x03fc7fc1, 'M'), (0x0cce72ab, 'M'), (0x2a8b7f69, 'M'), (0x6452d4d5, 'M'),
    (0x020ebcbf, 'M'), (0xd63d6549, 'M'), (0x052bb0d0, 'M'), (0x397e1933, 'M'), (0x0a8e76b0, 'M'), (0x033b8480, 'M'),
    (0x0008a1ae, 'M'), (0x0703d646, 'M'), (0x0eb4140c, 'M'), (0x0100faef, 'M'), (0x0dfb4885, 'M'), (0x252e869b, 'M'),
    (0x01054c8c, 'M'), (0x00a7773d, 'M'), (0x00ab5523, 'M'), (0x00663c84, 'M'), (0x00cf3d69, 'M'), (0x00233eb5, 'M'),
    (0x20603c91, 'M'), (0x0aad7ffb, 'M'), (0x569d8c0e, 'M'), (0x2a434c52, 'M'), (0x1312a1fa, 'M'), (0x7641dbfb, 'M'),
    (0xfe635241, 'M'), (0x0225c215, 'M'), (0x27daf62e, 'M'), (0x4389a18c, 'M'), (0x0f59a2b6, 'M'), (0x05bbf12e, 'M'),
    (0x016313ae, 'M'), (0x03544e01, 'M'), (0x003de2ae, 'M'), (0x005cc7ba, 'M'), (0x006b6e89, 'M'), (0x00960f4a, 'M'),
    (0x00bbb6b9, 'M'), (0x00be8414, 'M'), (0x00eaf759, 'M'), (0x010dc4ee, 'M'), (0x01c26b79, 'U'), (0x0e31cc9f, 'U'),
    (0x1a212810, 'U'), (0x1a6c4856, 'U'), (0x1cfb2342, 'U'),
];

/// The built-in list as `ProbeItem`s.
pub fn default_items() -> Vec<ProbeItem> {
    DEFAULT_ITEMS.iter().map(|(item, gender)| ProbeItem { item: *item, gender: *gender }).collect()
}


// ------------------------------------------------------------------------------------------------ journal

pub const JOURNAL_HEAD: &str = "villain-wear-probe-journal v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JState {
    /// Snapshot taken, nothing called yet.
    Snapshot,
    /// DirectEquipItem is about to be / was called; outcome not yet verified.
    Equipping,
    /// The hat is verified on the player.
    Applied,
    /// The hat is left on on purpose (`probe_hat_hold = forever`).
    Held,
    Restoring,
    /// Worn list verified equal to the snapshot after restore.
    Restored,
    /// Stopped before any equip call: nothing changed.
    AbortedNoChange,
    /// DirectEquipItem returned 0.
    Refused,
    /// A fault was caught; the game was not called again.
    Fault,
    RestoreFailed,
}

impl JState {
    pub fn name(self) -> &'static str {
        match self {
            JState::Snapshot => "snapshot",
            JState::Equipping => "equipping",
            JState::Applied => "applied",
            JState::Held => "held",
            JState::Restoring => "restoring",
            JState::Restored => "restored",
            JState::AbortedNoChange => "aborted_no_change",
            JState::Refused => "refused",
            JState::Fault => "fault",
            JState::RestoreFailed => "restore_failed",
        }
    }
    pub fn from_name(s: &str) -> Option<JState> {
        [
            JState::Snapshot,
            JState::Equipping,
            JState::Applied,
            JState::Held,
            JState::Restoring,
            JState::Restored,
            JState::AbortedNoChange,
            JState::Refused,
            JState::Fault,
            JState::RestoreFailed,
        ]
        .into_iter()
        .find(|j| j.name() == s)
    }
    /// The player is known to wear what the snapshot says: a new `probe_hat` run may start. Every other state blocks
    /// `probe_hat` until the lead removes the journal (after checking the player or restoring the save backup).
    pub fn clean(self) -> bool {
        matches!(self, JState::Restored | JState::AbortedNoChange)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Journal {
    pub state: JState,
    pub ped: u64,
    pub ent: u32,
    pub mtype: u8,
    pub model: u64,
    pub hat: u32,
    pub pack: u32,
    /// The worn list before any write: (item, category).
    pub snapshot: Vec<(u32, u32)>,
}

/// FNV-1a 64.
pub fn fnv64(b: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for x in b {
        h ^= u64::from(*x);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

impl Journal {
    pub fn to_text(&self) -> String {
        let mut s = format!(
            "{JOURNAL_HEAD}\nstate={}\nped=0x{:x}\nent=0x{:x}\ntype={}\nmodel=0x{:x}\nhat=0x{:08x}\npack=0x{:08x}\n",
            self.state.name(),
            self.ped,
            self.ent,
            self.mtype,
            self.model,
            self.hat,
            self.pack
        );
        for (i, c) in &self.snapshot {
            s.push_str(&format!("worn=0x{i:08x}:0x{c:08x}\n"));
        }
        let sum = fnv64(s.as_bytes());
        s.push_str(&format!("end checksum={sum:016x}\n"));
        s
    }

    /// Strict: header, every field once, checksum over everything before the `end` line.
    pub fn parse(text: &str) -> Result<Journal, String> {
        let end = text.rfind("end checksum=").ok_or("no end line (torn or not a journal)")?;
        let (body, tail) = text.split_at(end);
        let sum = tail.trim_end().strip_prefix("end checksum=").and_then(|h| u64::from_str_radix(h, 16).ok()).ok_or("bad checksum line")?;
        if fnv64(body.as_bytes()) != sum {
            return Err("checksum mismatch".into());
        }
        let mut lines = body.lines();
        if lines.next() != Some(JOURNAL_HEAD) {
            return Err("not a v1 journal".into());
        }
        let mut f = std::collections::BTreeMap::new();
        let mut snapshot = Vec::new();
        for l in lines {
            let (k, v) = l.split_once('=').ok_or_else(|| format!("bad line {l:?}"))?;
            if k == "worn" {
                let (a, b) = v.split_once(':').ok_or("bad worn line")?;
                snapshot.push((parse_hex_u32(a).ok_or("bad worn item")?, parse_hex_u32(b).ok_or("bad worn category")?));
            } else if f.insert(k.to_string(), v.to_string()).is_some() {
                return Err(format!("field {k} twice"));
            }
        }
        let get = |k: &str| f.get(k).cloned().ok_or_else(|| format!("field {k} missing"));
        Ok(Journal {
            state: JState::from_name(&get("state")?).ok_or("unknown state")?,
            ped: parse_hex_u64(&get("ped")?).ok_or("bad ped")?,
            ent: parse_hex_u32(&get("ent")?).ok_or("bad ent")?,
            mtype: get("type")?.parse().map_err(|_| "bad type")?,
            model: parse_hex_u64(&get("model")?).ok_or("bad model")?,
            hat: parse_hex_u32(&get("hat")?).ok_or("bad hat")?,
            pack: parse_hex_u32(&get("pack")?).ok_or("bad pack")?,
            snapshot,
        })
    }
}

/// What a journal found at start-up means for `probe_hat`.
pub fn journal_blocks(text: Option<&str>) -> Option<String> {
    let t = text?;
    match Journal::parse(t) {
        Ok(j) if j.state.clean() => None,
        Ok(j) => Some(format!("journal_left_state_{}", j.state.name())),
        Err(e) => Some(format!("journal_unreadable_{}", clean(&e))),
    }
}

// ------------------------------------------------------------------------------------------------ E0 stability

/// The facts of one E0 round that must not change while nothing is done to the player.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoundFacts {
    pub ped: usize,
    pub ent: Option<u32>,
    pub mtype: Option<u8>,
    pub model_key: Option<u64>,
    pub meta: Option<usize>,
    pub inv: Option<usize>,
    pub inv_head: Vec<u8>,
    pub worn: Vec<u32>,
    /// (item, fit type 0, fit type 1) from the game's own lookup.
    pub fits: Vec<(u32, Option<bool>, Option<bool>)>,
}

/// Names of the facts that differ between two rounds.
pub fn changed_facts(a: &RoundFacts, b: &RoundFacts) -> Vec<&'static str> {
    let mut v = Vec::new();
    if a.ped != b.ped {
        v.push("ped");
    }
    if a.ent != b.ent {
        v.push("ent");
    }
    if a.mtype != b.mtype {
        v.push("type");
    }
    if a.model_key != b.model_key {
        v.push("model");
    }
    if a.meta != b.meta {
        v.push("meta");
    }
    if a.inv != b.inv {
        v.push("inv");
    }
    if a.inv_head != b.inv_head {
        v.push("inv_head");
    }
    if a.worn != b.worn {
        v.push("worn");
    }
    if a.fits != b.fits {
        v.push("fits");
    }
    v
}

/// E0 verdict: PASS needs at least two rounds with a player, the type and worn list read, no change between rounds in
/// ped/ent/type/model/meta/worn/fits, the game's lookup and the memory replica agreeing for every item, and the hat
/// (if configured) fitting the player's type. Inventory changes are reported, not failed (no count field is located).
pub fn e0_verdict(rounds: u32, type_known: bool, worn_ok: bool, changed: &[&str], disagreements: u32, hat_fit: Option<bool>) -> (&'static str, String) {
    let mut why = Vec::new();
    if rounds < 2 {
        why.push("fewer_than_2_rounds".to_string());
    }
    if !type_known {
        why.push("type_unknown".into());
    }
    if !worn_ok {
        why.push("worn_unreadable".into());
    }
    for c in changed.iter().filter(|c| !matches!(**c, "inv" | "inv_head")) {
        why.push(format!("changed_{c}"));
    }
    if disagreements > 0 {
        why.push(format!("lookup_replica_disagree_{disagreements}"));
    }
    if hat_fit == Some(false) {
        why.push("hat_not_fit".into());
    }
    if why.is_empty() {
        ("PASS", "-".into())
    } else {
        ("FAIL", why.join(","))
    }
}

// ------------------------------------------------------------------------------------------------ E1 hat machine

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HatPlan {
    pub item: u32,
    pub pack: u32,
    pub settle_ms: u64,
    pub wait_ms: u64,
    pub resident_ms: u64,
    pub rerequest_ms: u64,
    pub verify_ms: u64,
    pub hold_ms: Option<u64>,
    pub grace_ms: u64,
    pub restore_wait_ms: u64,
}

impl HatPlan {
    pub fn piece(&self) -> Piece {
        Piece { item: self.item, pack: self.pack }
    }
    /// The pack the game will use (BuildItemKey replaces 0 with the default variation).
    pub fn effective_pack(&self) -> u32 {
        if self.pack == 0 { DEFAULT_PACK } else { self.pack }
    }
}

/// One observation, taken by the DLL with reads only, before each step.
#[derive(Clone, Debug, Default)]
pub struct Sense {
    pub now_ms: u64,
    /// `gate_block` of this sample (None = clear).
    pub gate: Option<&'static str>,
    pub ped: usize,
    pub ent: u32,
    pub mtype: Option<u8>,
    pub model: u64,
    pub worn: Option<Vec<WornSlot>>,
    /// The game's lookup (0x65FB0) of the hat for the player's type.
    pub fit: Option<bool>,
}

/// Everything the machine does besides the game calls.
pub trait HatEnv {
    fn game(&mut self) -> &mut dyn Game;
    fn write_journal(&mut self, j: &Journal) -> bool;
    fn log(&mut self, ev: &str, kv: &[(&str, String)]);
    /// Ownership evidence for `item` at a stage (`B0` before the equip, `B1` after it is verified). Reads only.
    fn ownership(&mut self, _stage: &str, _item: u32) {}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Remove(u32),
    Reequip(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Phase {
    Wait { started: Option<u64>, ok_since: Option<u64>, last_block: Option<&'static str> },
    Request { started: u64, last_req: u64 },
    Verify { started: u64, unreadable_since: Option<u64> },
    Hold { until: Option<u64>, pause_noted: bool, last_items: Vec<u32> },
    Restore { started: u64, ops: Vec<Op>, at: usize, sub: Option<(u64, u64)> },
    RestoreVerify { started: u64, matched_at: Option<u64> },
    Done,
}

/// The final verdict (logged as `ev=hat_done verdict=...`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Applied, verified (item, pack read back), held, restored, verified equal to the snapshot after the grace time.
    Pass,
    /// As Pass, but the expected pack was not among the hat slot's words (pack location unproven).
    PassPackUnseen,
    /// Left on on purpose (`forever`), item verified; `pack_seen` says whether the pack was read back.
    Held { pack_seen: bool },
    /// Restored and verified after an anomaly (reason).
    RestoredAfterAnomaly(String),
    /// Stopped before any equip call; nothing on the player changed.
    NoChange(String),
    /// DirectEquipItem returned 0.
    Refused,
    /// A fault was caught; no further game call.
    Fault(String),
    /// Restore not done or not verified (reason).
    Fail(String),
}

impl Verdict {
    pub fn word(&self) -> &'static str {
        match self {
            Verdict::Pass => "PASS",
            Verdict::PassPackUnseen => "PASS_PACK_UNSEEN",
            Verdict::Held { .. } => "HELD",
            Verdict::RestoredAfterAnomaly(_) => "RESTORED_AFTER_ANOMALY",
            Verdict::NoChange(_) => "NO_CHANGE",
            Verdict::Refused => "REFUSED",
            Verdict::Fault(_) => "FAULT",
            Verdict::Fail(_) => "FAIL",
        }
    }
    pub fn reason(&self) -> String {
        match self {
            Verdict::RestoredAfterAnomaly(r) | Verdict::NoChange(r) | Verdict::Fault(r) | Verdict::Fail(r) => r.clone(),
            Verdict::Held { pack_seen } => format!("pack_seen_{}", if *pack_seen { "yes" } else { "no" }),
            _ => "-".into(),
        }
    }
}

pub struct HatMachine {
    pub plan: HatPlan,
    phase: Phase,
    journal: Option<Journal>,
    anomaly: Option<String>,
    pack_seen: Option<bool>,
    verdict: Option<Verdict>,
    restore_tried: bool,
}

/// At most this many vanished snapshot items are put back during a restore; more is a FAIL without trying.
pub const MAX_REEQUIP: usize = 3;
/// At most this many extra pieces (added by the equip besides the hat) are removed during a restore.
pub const MAX_EXTRA_REMOVE: usize = 4;

fn present(worn: &[WornSlot], item: u32) -> bool {
    worn.iter().any(|w| w.item == item)
}

fn fault_text(e: &GameError) -> String {
    match e {
        GameError::Fault(s) | GameError::Refused(s) => clean(s),
        GameError::NotReady => "not_ready".into(),
        GameError::Unsupported => "unsupported".into(),
    }
}

impl HatMachine {
    pub fn new(plan: HatPlan) -> HatMachine {
        HatMachine {
            plan,
            phase: Phase::Wait { started: None, ok_since: None, last_block: Some("start") },
            journal: None,
            anomaly: None,
            pack_seen: None,
            verdict: None,
            restore_tried: false,
        }
    }

    pub fn verdict(&self) -> Option<&Verdict> {
        self.verdict.as_ref()
    }

    pub fn done(&self) -> bool {
        self.phase == Phase::Done
    }

    /// Kept on in a forever hold: the DLL then only watches (reads), less often.
    pub fn holding_forever(&self) -> bool {
        matches!(self.phase, Phase::Hold { until: None, .. })
    }

    pub fn phase_name(&self) -> &'static str {
        match self.phase {
            Phase::Wait { .. } => "wait",
            Phase::Request { .. } => "request",
            Phase::Verify { .. } => "verify",
            Phase::Hold { .. } => "hold",
            Phase::Restore { .. } => "restore",
            Phase::RestoreVerify { .. } => "restore_verify",
            Phase::Done => "done",
        }
    }

    fn set_state(&mut self, st: JState, env: &mut dyn HatEnv) -> bool {
        let Some(j) = self.journal.as_mut() else { return false };
        j.state = st;
        let ok = env.write_journal(j);
        env.log("hat_journal", &[("state", st.name().into()), ("written", if ok { "yes" } else { "no" }.into())]);
        ok
    }

    fn finish(&mut self, v: Verdict, env: &mut dyn HatEnv) {
        env.log("hat_done", &[("verdict", v.word().into()), ("reason", v.reason()), ("item", hex32(self.plan.item))]);
        self.verdict = Some(v);
        self.phase = Phase::Done;
    }

    fn snapshot_items(&self) -> Vec<u32> {
        let mut v: Vec<u32> = self.journal.as_ref().map(|j| j.snapshot.iter().map(|s| s.0).collect()).unwrap_or_default();
        v.sort_unstable();
        v
    }

    fn fault(&mut self, step: &str, e: &GameError, env: &mut dyn HatEnv) {
        let applied = !matches!(self.phase, Phase::Wait { .. } | Phase::Request { .. });
        env.log("hat_anomaly", &[("step", step.into()), ("reason", format!("fault_{}", fault_text(e))), ("restore", "skipped_after_fault".into())]);
        self.set_state(JState::Fault, env);
        let why = format!("{step}_{}{}", fault_text(e), if applied { "_hat_may_be_on" } else { "" });
        self.finish(Verdict::Fault(why), env);
    }

    /// Starts the one restore. `worn` is the latest list (the hat is removed only if it is in it).
    fn begin_restore(&mut self, reason: Option<String>, worn: Option<&[WornSlot]>, now: u64, env: &mut dyn HatEnv) {
        if self.restore_tried {
            self.finish(Verdict::Fail(format!("second_restore_refused_{}", reason.unwrap_or_default())), env);
            return;
        }
        self.restore_tried = true;
        if let Some(r) = &reason {
            env.log("hat_anomaly", &[("reason", clean(r)), ("restore", "once".into())]);
            self.anomaly = Some(r.clone());
        }
        let mut ops = Vec::new();
        // remove the hat when it is (or may be) on; a missing list means unknown, so remove anyway
        if worn.is_none_or(|w| present(w, self.plan.item)) {
            ops.push(Op::Remove(self.plan.item));
        }
        if let Some(w) = worn {
            let now_items = items_of(w);
            let (mut added, vanished) = diff_items(&self.snapshot_items(), &now_items);
            added.retain(|x| *x != self.plan.item);
            added.dedup();
            if vanished.len() > MAX_REEQUIP || added.len() > MAX_EXTRA_REMOVE {
                self.set_state(JState::RestoreFailed, env);
                self.finish(Verdict::Fail(format!("{}_vanished_{}_extra_too_many_to_restore", vanished.len(), added.len())), env);
                return;
            }
            // pieces the equip added besides the hat (e.g. a companion component) come off too
            ops.extend(added.into_iter().map(Op::Remove));
            ops.extend(vanished.into_iter().map(Op::Reequip));
        }
        let list: Vec<String> = ops.iter().map(|o| match o { Op::Remove(i) => format!("remove:{}", hex32(*i)), Op::Reequip(i) => format!("reequip:{}", hex32(*i)) }).collect();
        env.log("hat_step", &[("step", "restore_begin".into()), ("ops", if list.is_empty() { "-".into() } else { list.join(",") })]);
        self.set_state(JState::Restoring, env);
        self.phase = Phase::Restore { started: now, ops, at: 0, sub: None };
    }

    /// One step. Game calls happen only here, only through `env.game()`, only while the gate is clear.
    pub fn step(&mut self, s: &Sense, env: &mut dyn HatEnv) {
        let now = s.now_ms;
        let plan = self.plan.clone();
        match self.phase.clone() {
            Phase::Done => {}
            Phase::Wait { started, ok_since, last_block } => {
                let started = started.unwrap_or(now);
                if s.gate != last_block {
                    env.log("hat_gate", &[("ok", if s.gate.is_none() { "yes" } else { "no" }.into()), ("reason", s.gate.unwrap_or("-").into())]);
                }
                if now.saturating_sub(started) > plan.wait_ms {
                    self.finish(Verdict::NoChange(format!("gate_timeout_{}", s.gate.unwrap_or("not_settled"))), env);
                    return;
                }
                if s.gate.is_some() {
                    self.phase = Phase::Wait { started: Some(started), ok_since: None, last_block: s.gate };
                    return;
                }
                let since = ok_since.unwrap_or(now);
                if now.saturating_sub(since) < plan.settle_ms {
                    self.phase = Phase::Wait { started: Some(started), ok_since: Some(since), last_block: None };
                    return;
                }
                // settled: the pre-checks, then the snapshot, then the first call
                let refuse = |why: &str| Verdict::NoChange(why.to_string());
                let Some(worn) = s.worn.as_ref() else { return self.finish(refuse("worn_unreadable"), env) };
                let Some(mtype) = s.mtype else { return self.finish(refuse("type_unknown"), env) };
                match s.fit {
                    Some(true) => {}
                    Some(false) => return self.finish(refuse("hat_not_fit_for_type"), env),
                    None => return self.finish(refuse("fit_unknown"), env),
                }
                if present(worn, plan.item) {
                    return self.finish(refuse("hat_already_worn"), env);
                }
                let j = Journal {
                    state: JState::Snapshot,
                    ped: s.ped as u64,
                    ent: s.ent,
                    mtype,
                    model: s.model,
                    hat: plan.item,
                    pack: plan.pack,
                    snapshot: worn.iter().map(|w| (w.item, w.cat)).collect(),
                };
                env.log("hat_snapshot", &[("ped", hex64(s.ped as u64)), ("ent", hex32(s.ent)), ("type", mtype.to_string()), ("count", worn.len().to_string()), ("items", item_list(&items_of(worn)))]);
                let written = env.write_journal(&j);
                env.log("hat_journal", &[("state", JState::Snapshot.name().into()), ("written", if written { "yes" } else { "no" }.into())]);
                if !written {
                    return self.finish(refuse("journal_write_failed"), env);
                }
                self.journal = Some(j);
                env.ownership("B0", plan.item);
                match env.game().request(plan.piece()) {
                    Ok(()) => {
                        env.log("hat_step", &[("step", "request".into()), ("item", hex32(plan.item)), ("pack", hex32(plan.pack))]);
                        self.phase = Phase::Request { started: now, last_req: now };
                    }
                    Err(e @ GameError::Fault(_)) => self.fault("request", &e, env),
                    Err(e) => {
                        self.set_state(JState::AbortedNoChange, env);
                        self.finish(Verdict::NoChange(format!("request_{}", fault_text(&e))), env);
                    }
                }
            }
            Phase::Request { started, last_req } => {
                if let Some(b) = s.gate {
                    self.set_state(JState::AbortedNoChange, env);
                    return self.finish(Verdict::NoChange(format!("gate_lost_before_equip_{b}")), env);
                }
                match env.game().resident(plan.piece()) {
                    Ok(true) => {
                        env.log("hat_step", &[("step", "resident".into()), ("load_ms", now.saturating_sub(started).to_string())]);
                        // the worn list must still equal the snapshot right before the write
                        let same = s.worn.as_ref().map(|w| items_of(w) == self.snapshot_items());
                        if same != Some(true) {
                            self.set_state(JState::AbortedNoChange, env);
                            return self.finish(Verdict::NoChange("worn_changed_before_equip".into()), env);
                        }
                        if !self.set_state(JState::Equipping, env) {
                            return self.finish(Verdict::NoChange("journal_write_failed".into()), env);
                        }
                        match env.game().equip(plan.piece()) {
                            Ok(()) => {
                                env.log("hat_step", &[("step", "equip".into()), ("ret", "accepted".into()), ("mode", "1".into())]);
                                self.phase = Phase::Verify { started: now, unreadable_since: None };
                            }
                            Err(e @ GameError::Fault(_)) => self.fault("equip", &e, env),
                            Err(GameError::Refused(r)) => {
                                env.log("hat_step", &[("step", "equip".into()), ("ret", "refused".into()), ("why", clean(r))]);
                                self.set_state(JState::Refused, env);
                                // a refused equip should change nothing; the lead checks the next E0 round
                                self.finish(Verdict::Refused, env);
                            }
                            Err(e) => {
                                self.set_state(JState::AbortedNoChange, env);
                                self.finish(Verdict::NoChange(format!("equip_{}", fault_text(&e))), env);
                            }
                        }
                    }
                    Ok(false) => {
                        if now.saturating_sub(started) > plan.resident_ms {
                            self.set_state(JState::AbortedNoChange, env);
                            return self.finish(Verdict::NoChange("resident_timeout".into()), env);
                        }
                        if now.saturating_sub(last_req) >= plan.rerequest_ms {
                            match env.game().request(plan.piece()) {
                                Ok(()) => self.phase = Phase::Request { started, last_req: now },
                                Err(e @ GameError::Fault(_)) => self.fault("rerequest", &e, env),
                                Err(e) => {
                                    self.set_state(JState::AbortedNoChange, env);
                                    self.finish(Verdict::NoChange(format!("rerequest_{}", fault_text(&e))), env);
                                }
                            }
                        }
                    }
                    Err(e @ GameError::Fault(_)) => self.fault("resident", &e, env),
                    Err(e) => {
                        self.set_state(JState::AbortedNoChange, env);
                        self.finish(Verdict::NoChange(format!("resident_{}", fault_text(&e))), env);
                    }
                }
            }
            Phase::Verify { started, unreadable_since } => {
                if let Some(b) = s.gate.filter(|b| *b != "paused") {
                    return self.begin_restore(Some(format!("gate_{b}_during_verify")), s.worn.as_deref(), now, env);
                }
                let Some(worn) = s.worn.as_ref() else {
                    let since = unreadable_since.unwrap_or(now);
                    if now.saturating_sub(since) > 2000 || now.saturating_sub(started) > plan.verify_ms {
                        return self.begin_restore(Some("worn_unreadable_during_verify".into()), None, now, env);
                    }
                    self.phase = Phase::Verify { started, unreadable_since: Some(since) };
                    return;
                };
                if !present(worn, plan.item) {
                    if now.saturating_sub(started) > plan.verify_ms {
                        return self.begin_restore(Some("verify_timeout_hat_not_in_worn".into()), Some(worn), now, env);
                    }
                    self.phase = Phase::Verify { started, unreadable_since: None };
                    return;
                }
                let now_items = items_of(worn);
                let (added, vanished) = diff_items(&self.snapshot_items(), &now_items);
                let pack = plan.effective_pack();
                let slot = worn.iter().find(|w| w.item == plan.item);
                let pack_at = slot.and_then(|w| w.words.iter().position(|x| *x == pack));
                self.pack_seen = Some(pack_at.is_some());
                env.log(
                    "hat_verify",
                    &[
                        ("item", hex32(plan.item)),
                        ("present", "yes".into()),
                        ("pack", hex32(pack)),
                        ("pack_match", if pack_at.is_some() { "yes" } else { "no" }.into()),
                        ("pack_word", pack_at.map_or("-".into(), |k| format!("+0x{:x}", 8 + 4 * k))),
                        ("slot_words", slot.map_or("-".into(), |w| item_list(&w.words))),
                        ("cat", slot.map_or("-".into(), |w| hex32(w.cat))),
                        ("added", item_list(&added)),
                        ("vanished", item_list(&vanished)),
                        ("equip_to_worn_ms", now.saturating_sub(started).to_string()),
                    ],
                );
                env.ownership("B1", plan.item);
                if !vanished.is_empty() {
                    return self.begin_restore(Some("snapshot_item_vanished".into()), Some(worn), now, env);
                }
                if added.len() > 1 + MAX_EXTRA_REMOVE {
                    return self.begin_restore(Some("too_many_items_added".into()), Some(worn), now, env);
                }
                match plan.hold_ms {
                    Some(h) => {
                        self.set_state(JState::Applied, env);
                        env.log("hat_hold", &[("hold_ms", h.to_string())]);
                        self.phase = Phase::Hold { until: Some(now + h), pause_noted: false, last_items: now_items };
                    }
                    None => {
                        self.set_state(JState::Held, env);
                        env.log("hat_hold", &[("hold_ms", "forever".into())]);
                        let v = Verdict::Held { pack_seen: pack_at.is_some() };
                        env.log("hat_done", &[("verdict", v.word().into()), ("reason", v.reason()), ("item", hex32(plan.item))]);
                        self.verdict = Some(v);
                        self.phase = Phase::Hold { until: None, pause_noted: false, last_items: now_items };
                    }
                }
            }
            Phase::Hold { until, pause_noted, last_items } => {
                if until.is_none() {
                    // forever: reads and log lines only, never a game call
                    if s.gate == Some("paused") && !pause_noted {
                        env.log("hat_watch", &[("note", "paused".into())]);
                    }
                    if let Some(w) = s.worn.as_ref() {
                        let items = items_of(w);
                        if items != last_items {
                            let (added, removed) = diff_items(&last_items, &items);
                            env.log("hat_watch", &[("ped", hex64(s.ped as u64)), ("hat_present", if present(w, plan.item) { "yes" } else { "no" }.into()), ("added", item_list(&added)), ("removed", item_list(&removed))]);
                            self.phase = Phase::Hold { until, pause_noted: s.gate == Some("paused"), last_items: items };
                            return;
                        }
                    }
                    self.phase = Phase::Hold { until, pause_noted: pause_noted || s.gate == Some("paused"), last_items };
                    return;
                }
                if let Some(b) = s.gate {
                    if b == "paused" {
                        if until.is_some_and(|u| now >= u) {
                            // the hold is over: the restore waits for the pause to end (bounded by restore_wait)
                            env.log("hat_step", &[("step", "hold_over".into()), ("note", "paused".into())]);
                            return self.begin_restore(None, s.worn.as_deref(), now, env);
                        }
                        if !pause_noted {
                            env.log("hat_hold", &[("note", "paused_hold_continues".into())]);
                        }
                        self.phase = Phase::Hold { until, pause_noted: true, last_items };
                        return;
                    }
                    return self.begin_restore(Some(format!("gate_{b}_during_hold")), s.worn.as_deref(), now, env);
                }
                if let Some(w) = s.worn.as_ref() {
                    if !present(w, plan.item) {
                        return self.begin_restore(Some("hat_vanished_during_hold".into()), Some(w), now, env);
                    }
                }
                if until.is_some_and(|u| now >= u) {
                    env.log("hat_step", &[("step", "hold_over".into())]);
                    return self.begin_restore(None, s.worn.as_deref(), now, env);
                }
                self.phase = Phase::Hold { until, pause_noted, last_items };
            }
            Phase::Restore { started, ops, at, sub } => {
                let ped0 = self.journal.as_ref().map_or(0, |j| j.ped as usize);
                if s.ped != ped0 {
                    self.set_state(JState::RestoreFailed, env);
                    return self.finish(Verdict::Fail(format!("ped_replaced_before_restore_new_{}", hex64(s.ped as u64))), env);
                }
                if let Some(b) = s.gate {
                    if now.saturating_sub(started) > plan.restore_wait_ms {
                        self.set_state(JState::RestoreFailed, env);
                        return self.finish(Verdict::Fail(format!("restore_gate_timeout_{b}")), env);
                    }
                    return; // wait (paused, loading...) without calling the game
                }
                let Some(op) = ops.get(at).copied() else {
                    env.log("hat_step", &[("step", "restore_calls_done".into())]);
                    self.phase = Phase::RestoreVerify { started: now, matched_at: None };
                    return;
                };
                match op {
                    Op::Remove(item) => match env.game().unequip(item) {
                        Ok(()) => {
                            env.log("hat_step", &[("step", "remove".into()), ("item", hex32(item))]);
                            self.phase = Phase::Restore { started, ops, at: at + 1, sub: None };
                        }
                        Err(e @ GameError::Fault(_)) => self.fault("remove", &e, env),
                        Err(e) => {
                            self.set_state(JState::RestoreFailed, env);
                            self.finish(Verdict::Fail(format!("remove_{}", fault_text(&e))), env);
                        }
                    },
                    Op::Reequip(item) => {
                        let piece = Piece { item, pack: 0 };
                        let Some((sub_started, last_req)) = sub else {
                            match env.game().request(piece) {
                                Ok(()) => {
                                    env.log("hat_step", &[("step", "reequip_request".into()), ("item", hex32(item)), ("pack", "default".into())]);
                                    self.phase = Phase::Restore { started, ops, at, sub: Some((now, now)) };
                                }
                                Err(e @ GameError::Fault(_)) => self.fault("reequip_request", &e, env),
                                Err(e) => {
                                    self.set_state(JState::RestoreFailed, env);
                                    self.finish(Verdict::Fail(format!("reequip_request_{}", fault_text(&e))), env);
                                }
                            }
                            return;
                        };
                        match env.game().resident(piece) {
                            Ok(true) => match env.game().equip(piece) {
                                Ok(()) => {
                                    env.log("hat_step", &[("step", "reequip".into()), ("item", hex32(item))]);
                                    self.phase = Phase::Restore { started, ops, at: at + 1, sub: None };
                                }
                                Err(e @ GameError::Fault(_)) => self.fault("reequip", &e, env),
                                Err(e) => {
                                    self.set_state(JState::RestoreFailed, env);
                                    self.finish(Verdict::Fail(format!("reequip_{}", fault_text(&e))), env);
                                }
                            },
                            Ok(false) => {
                                if now.saturating_sub(sub_started) > plan.resident_ms {
                                    self.set_state(JState::RestoreFailed, env);
                                    return self.finish(Verdict::Fail(format!("reequip_resident_timeout_{}", hex32(item))), env);
                                }
                                let last = if now.saturating_sub(last_req) >= plan.rerequest_ms {
                                    if let Err(e) = env.game().request(piece) {
                                        if matches!(e, GameError::Fault(_)) {
                                            return self.fault("reequip_rerequest", &e, env);
                                        }
                                    }
                                    now
                                } else {
                                    last_req
                                };
                                self.phase = Phase::Restore { started, ops, at, sub: Some((sub_started, last)) };
                            }
                            Err(e @ GameError::Fault(_)) => self.fault("reequip_resident", &e, env),
                            Err(e) => {
                                self.set_state(JState::RestoreFailed, env);
                                self.finish(Verdict::Fail(format!("reequip_resident_{}", fault_text(&e))), env);
                            }
                        }
                    }
                }
            }
            Phase::RestoreVerify { started, matched_at } => {
                if now.saturating_sub(started) > plan.verify_ms + plan.grace_ms + 2000 {
                    self.set_state(JState::RestoreFailed, env);
                    let left = s.worn.as_ref().map(|w| {
                        let (added, removed) = diff_items(&self.snapshot_items(), &items_of(w));
                        format!("added_{}_missing_{}", item_list(&added), item_list(&removed))
                    });
                    return self.finish(Verdict::Fail(format!("restore_verify_timeout_{}", left.unwrap_or_else(|| "worn_unreadable".into()))), env);
                }
                let Some(w) = s.worn.as_ref() else { return };
                let equal = items_of(w) == self.snapshot_items();
                match (equal, matched_at) {
                    (true, None) => {
                        env.log("hat_restore_verify", &[("equal", "yes".into()), ("hat_present", "no".into()), ("ms", now.saturating_sub(started).to_string()), ("grace_ms", plan.grace_ms.to_string())]);
                        self.phase = Phase::RestoreVerify { started, matched_at: Some(now) };
                    }
                    (true, Some(t)) if now.saturating_sub(t) >= plan.grace_ms => {
                        self.set_state(JState::Restored, env);
                        let v = match (&self.anomaly, self.pack_seen) {
                            (Some(a), _) => Verdict::RestoredAfterAnomaly(a.clone()),
                            (None, Some(true)) => Verdict::Pass,
                            (None, _) => Verdict::PassPackUnseen,
                        };
                        self.finish(v, env);
                    }
                    (true, Some(_)) => {}
                    (false, Some(_)) => {
                        // a late landing changed the list again inside the grace time
                        let (added, removed) = diff_items(&self.snapshot_items(), &items_of(w));
                        env.log("hat_restore_verify", &[("equal", "no_late_change".into()), ("added", item_list(&added)), ("missing", item_list(&removed))]);
                        self.phase = Phase::RestoreVerify { started, matched_at: None };
                    }
                    (false, None) => {}
                }
            }
        }
    }
}

// ------------------------------------------------------------------------------------------------ save signals (BP s2, s3)

/// One read of the save signals. `None` = unreadable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SaveSig {
    pub state: Option<u32>,
    pub in_progress: Option<u32>,
    pub slot: Option<u32>,
    pub autosave: Option<u8>,
    pub load: Option<u8>,
    pub busy2: Option<u32>,
    pub blocked: Option<u8>,
}

impl SaveSig {
    pub fn read(m: &dyn Mem, base: usize) -> SaveSig {
        SaveSig {
            state: m.u32(base + SIG_SAVE_STATE),
            in_progress: m.u32(base + SIG_IN_PROGRESS),
            slot: m.u32(base + SIG_SLOT),
            autosave: m.u8(base + SIG_AUTOSAVE),
            load: m.u8(base + SIG_LOAD),
            busy2: m.u32(base + SIG_BUSY2),
            blocked: m.u8(base + SIG_BLOCKED),
        }
    }

    /// The forced autosave may be asked for: state, second busy word, load byte and blocked byte all read as 0.
    pub fn ready_for_force(&self) -> bool {
        self.state == Some(0) && self.busy2 == Some(0) && self.load == Some(0) && self.blocked == Some(0)
    }

    /// Key/value pairs for `ev=save_sig` (`?` = unreadable).
    pub fn fields(&self) -> Vec<(&'static str, String)> {
        let n = |v: Option<u32>| v.map_or("?".to_string(), |x| x.to_string());
        let b = |v: Option<u8>| v.map_or("?".to_string(), |x| x.to_string());
        vec![
            ("state", n(self.state)),
            ("in_progress", n(self.in_progress)),
            ("slot", n(self.slot)),
            ("autosave", b(self.autosave)),
            ("load", b(self.load)),
            ("busy2", n(self.busy2)),
            ("blocked", b(self.blocked)),
        ]
    }
}

// ------------------------------------------------------------------------------------------------ ownership evidence

/// A read-only search for item ids in the player's inventory memory. There is NO located layout for CPedInventory, so
/// this is evidence, not an ownership test: the inventory object's first `ROOT_BYTES` are searched for each id as an
/// aligned u32, and so is the first `BLOCK_BYTES` of every plausible pointer found in that root (at most `MAX_BLOCKS`,
/// one level deep). The worn items, which are owned wardrobe pieces in a vanilla save (INFERRED), calibrate it.
pub const ROOT_BYTES: usize = 0x800;
pub const BLOCK_BYTES: usize = 0x1000;
pub const MAX_BLOCKS: usize = 128;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InvScan {
    /// Hits per searched id, same order as the input.
    pub hits: Vec<u32>,
    /// Blocks read (root included) and blocks that were unreadable.
    pub blocks: u32,
    pub unreadable: u32,
}

pub fn scan_ids(m: &dyn Mem, inv: usize, ids: &[u32]) -> InvScan {
    let mut out = InvScan { hits: vec![0; ids.len()], blocks: 0, unreadable: 0 };
    let mut root = vec![0u8; ROOT_BYTES];
    if !m.bytes(inv, &mut root) {
        out.unreadable += 1;
        return out;
    }
    out.blocks += 1;
    let count = |buf: &[u8], hits: &mut Vec<u32>| {
        for c in buf.chunks_exact(4) {
            let v = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            for (k, id) in ids.iter().enumerate() {
                if v == *id {
                    hits[k] += 1;
                }
            }
        }
    };
    count(&root, &mut out.hits);
    let mut seen: Vec<usize> = Vec::new();
    for c in root.chunks_exact(8) {
        if seen.len() >= MAX_BLOCKS {
            break;
        }
        let v = u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]);
        let Some(p) = plausible(v).filter(|p| p % 8 == 0 && *p != inv) else { continue };
        if seen.contains(&p) {
            continue;
        }
        seen.push(p);
        let mut block = vec![0u8; BLOCK_BYTES];
        if m.bytes(p, &mut block) {
            out.blocks += 1;
            count(&block, &mut out.hits);
        } else {
            out.unreadable += 1;
        }
    }
    out
}

/// What the scan suggests about one id. The answer to "owned" stays `unknown` (no proven layout); this is the guess
/// that goes beside it: `likely_yes` / `likely_no` only when at least 3 worn items were searched and at least 80% of
/// them were found (the search can see owned items), else `none`.
pub fn owned_guess(item_hits: u32, worn_found: usize, worn_total: usize) -> &'static str {
    if worn_total < 3 || worn_found * 5 < worn_total * 4 {
        return "none";
    }
    if item_hits > 0 { "likely_yes" } else { "likely_no" }
}

// ------------------------------------------------------------------------------------------------ forced autosave

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForceAction {
    Nothing,
    /// Call lock enter, 0x44817F0, lock leave now (frame thread, guarded).
    Call,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FPhase {
    /// Waiting for the hat to be held and the signals to be clear; `since` = first frame the hat was held.
    Waiting { since: Option<u64> },
    /// Asked; `asked` = time, `seen_busy` = the state word left 0 since.
    Watching { asked: u64, seen_busy: bool },
    Done,
}

/// The one forced autosave of a launch (`probe_force_save = on`). Pure: the DLL feeds time, the hat state, the gate,
/// the lock word and the save signals; it calls the game only when `step` answers `Call`, and reports the result.
pub struct ForceSave {
    phase: FPhase,
    pub delay_ms: u64,
    pub wait_ms: u64,
    pub timeout_ms: u64,
    called: bool,
    /// Try-enters that found the lock taken (no call made).
    pub busy_tries: u32,
    /// First time the hat was seen held (start of the wait bound).
    since: Option<u64>,
}

/// What the attempt on the frame thread came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForceCall {
    /// The lock was taken, 0x44817F0 returned this, the lock was left.
    Ret(u8),
    /// The try-enter found the lock word not free (this word); nothing was called. Retried on a later frame.
    LockBusy(u64),
    /// The fault guard caught a fault.
    Fault,
}

/// What `step` wants logged (the DLL writes it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForceEvent {
    None,
    /// `ev=save_done result=<..>` with the slot and autosave flag of the last read.
    Done(&'static str),
}

impl ForceSave {
    pub fn new(delay_ms: u64, wait_ms: u64, timeout_ms: u64) -> ForceSave {
        ForceSave { phase: FPhase::Waiting { since: None }, delay_ms, wait_ms, timeout_ms, called: false, busy_tries: 0, since: None }
    }

    pub fn done(&self) -> bool {
        self.phase == FPhase::Done
    }

    pub fn called(&self) -> bool {
        self.called
    }

    /// Called and not yet finished: the save is being watched.
    pub fn watching(&self) -> bool {
        matches!(self.phase, FPhase::Watching { .. })
    }

    /// One frame. `held` = the hat is verified on and kept; `gate_clear` = the E1 gate; `lock_free` = the save lock word reads 0.
    pub fn step(&mut self, now: u64, held: bool, gate_clear: bool, lock_free: bool, sig: &SaveSig) -> (ForceAction, ForceEvent) {
        match self.phase {
            FPhase::Done => (ForceAction::Nothing, ForceEvent::None),
            FPhase::Waiting { since } => {
                if !held {
                    return (ForceAction::Nothing, ForceEvent::None);
                }
                let since = since.unwrap_or(now);
                self.phase = FPhase::Waiting { since: Some(since) };
                self.since = Some(since);
                if now.saturating_sub(since) > self.delay_ms + self.wait_ms {
                    self.phase = FPhase::Done;
                    return (ForceAction::Nothing, ForceEvent::Done(if self.busy_tries > 0 { "not_asked_lock_busy" } else { "not_asked_conditions_never_clear" }));
                }
                if now.saturating_sub(since) < self.delay_ms || !gate_clear || !lock_free || !sig.ready_for_force() {
                    return (ForceAction::Nothing, ForceEvent::None);
                }
                self.called = true;
                self.phase = FPhase::Watching { asked: now, seen_busy: false };
                (ForceAction::Call, ForceEvent::None)
            }
            FPhase::Watching { asked, seen_busy } => {
                let busy = sig.state.is_some_and(|s| s != 0);
                if seen_busy && sig.state == Some(0) {
                    self.phase = FPhase::Done;
                    return (ForceAction::Nothing, ForceEvent::Done("saved"));
                }
                if now.saturating_sub(asked) > self.timeout_ms {
                    self.phase = FPhase::Done;
                    return (ForceAction::Nothing, ForceEvent::Done(if seen_busy { "timeout_state_never_returned_to_0" } else { "timeout_state_never_left_0" }));
                }
                self.phase = FPhase::Watching { asked, seen_busy: seen_busy || busy };
                (ForceAction::Nothing, ForceEvent::None)
            }
        }
    }

    /// The call's result: 0x44817F0 returned 0 (refused) ends it; a fault ends it.
    /// A busy lock puts it back to waiting (same start, so the wait bound still holds) and does not count as the call.
    pub fn called_result(&mut self, ret: ForceCall) -> ForceEvent {
        match ret {
            ForceCall::Ret(0) => {
                self.phase = FPhase::Done;
                ForceEvent::Done("refused_by_game")
            }
            ForceCall::Ret(_) => ForceEvent::None,
            ForceCall::LockBusy(_) => {
                self.called = false;
                self.busy_tries += 1;
                self.phase = FPhase::Waiting { since: self.since };
                ForceEvent::None
            }
            ForceCall::Fault => {
                self.phase = FPhase::Done;
                ForceEvent::Done("fault")
            }
        }
    }
}


pub fn plan(cfg: &ProbeConfig) -> Option<HatPlan> {
    Some(HatPlan {
        item: cfg.hat_item?,
        pack: cfg.hat_pack,
        settle_ms: u64::from(cfg.settle_s) * 1000,
        wait_ms: u64::from(cfg.wait_s) * 1000,
        resident_ms: u64::from(cfg.resident_s) * 1000,
        rerequest_ms: 1000,
        verify_ms: u64::from(cfg.verify_s) * 1000,
        hold_ms: cfg.hold_s.map(|s| u64::from(s) * 1000),
        grace_ms: u64::from(cfg.grace_s) * 1000,
        restore_wait_ms: u64::from(cfg.restore_wait_s) * 1000,
    })
}
