//! The probe experiments' frame side: the E0 rounds, the E1 hat machine, the forced autosave, the save signals and the
//! frame pictures (`probe_capture`). Test-suite tooling only; `probe_live` calls into it behind the `testkit` feature.

use std::sync::atomic::Ordering::Relaxed;

use cac_core::{decode_position, Game, RawSignals};

use crate::live::{LiveGame, ProcMem};
use crate::probe_live::*;
use crate::probe_logic::*;
use crate::testkit::probe_exp_logic::*;
use crate::{guard, mem};

pub(crate) const JOURNAL_FILE: &str = "villain-wear-probe-journal.txt";
const MAX_ITEMS_BYTES: u64 = 256 * 1024;
/// E0: lookups per frame (spreads a round over frames: no frame does more than this many lookups).
const LOOKUPS_PER_FRAME: usize = 8;
/// The hat machine steps every this many frames (forever hold: every `WATCH_EVERY`).
pub(crate) const HAT_EVERY: u64 = 4;
pub(crate) const WATCH_EVERY: u64 = 30;

/// What the experiments keep between frames (`Probe::exp`).
pub(crate) struct Exp {
    pub(crate) items: Vec<ProbeItem>,
    pub(crate) e0: Option<E0>,
    pub(crate) hat: Option<HatMachine>,
    pub(crate) journal_ok: bool,
    /// The hat to report in E0 rounds: the configured one, or the one a left journal names (E-SAVE after a restart).
    pub(crate) watch_item: Option<u32>,
    pub(crate) logged_key: Option<[u8; 12]>,
    pub(crate) hat_beat_ms: u64,
    pub(crate) hat_done_logged: bool,
    /// Frame pictures (probe_capture): capture folder (`probe_capture_dir`), when the hold began, shots taken in it.
    pub(crate) cap_dir: Option<std::path::PathBuf>,
    pub(crate) cap_hold_at: Option<u64>,
    pub(crate) cap_hold_shots: usize,
    /// Last save signals logged.
    pub(crate) sig: Option<SaveSig>,
    /// When the last `save_sig` line went out (ms since start), for the heartbeat.
    pub(crate) sig_logged_ms: u64,
    /// The forced autosave (probe_force_save), and its last logged wait reason.
    pub(crate) force: Option<ForceSave>,
    pub(crate) force_wait: Option<String>,
    /// The E1 gate as of the last hat step (None = clear).
    pub(crate) last_gate: Option<&'static str>,
    /// Ownership stage label for E0 rounds: "B2" when a left `held` journal names the hat, else "round".
    pub(crate) round_stage: &'static str,
    /// A takeover picture is due on the next tick.
    pub(crate) cap_takeover_due: bool,
}

impl Exp {
    pub(crate) fn hat_armed(&self) -> bool {
        self.hat.is_some()
    }
    /// Nothing of the experiments is left to run.
    pub(crate) fn idle(&self, cfg: &ProbeConfig) -> bool {
        !cfg.e0 && self.hat.is_none()
    }
}

/// Mod load: arms the experiments the config asks for (the item list, the journal a previous run left, the hat machine,
/// the forced autosave, the E0 rounds), each refused with a logged reason when its prerequisites are not there.
pub(crate) fn arm(cfg: &ProbeConfig, bad: &[&'static str], bad_force: &[&'static str]) -> Exp {
    // the item list
    let (mut items, iw, source) = match crate::read_beside(&cfg.items_file, MAX_ITEMS_BYTES) {
        Some(Ok(t)) => {
            let (i, w) = parse_items(&t);
            (i, w, cfg.items_file.clone())
        }
        Some(Err(e)) => {
            emit("items_file", &[("file", cfg.items_file.clone()), ("used", "builtin".into()), ("why", e)]);
            (default_items(), Vec::new(), "builtin".to_string())
        }
        None => (default_items(), Vec::new(), "builtin".to_string()),
    };
    if let Some(h) = cfg.hat_item.filter(|h| !items.iter().any(|i| i.item == *h)) {
        items.insert(0, ProbeItem { item: h, gender: 'U' });
    }
    emit("items", &[("source", source), ("count", items.len().to_string()), ("warnings", iw.len().to_string())]);

    // the journal a previous run left
    let journal_ok = crate::beside(JOURNAL_FILE).is_some();
    let left = match crate::read_beside(JOURNAL_FILE, 1024 * 1024) {
        Some(Ok(t)) => Some(t),
        Some(Err(e)) => Some(format!("unreadable: {e}")),
        None => None,
    };
    let left_journal = left.as_deref().and_then(|t| Journal::parse(t).ok());
    if let Some(t) = left.as_deref() {
        match Journal::parse(t) {
            Ok(j) => emit("journal_found", &[("state", j.state.name().into()), ("hat", hex32(j.hat)), ("ped", hex64(j.ped)), ("snapshot_items", j.snapshot.len().to_string())]),
            Err(e) => emit("journal_found", &[("state", "unreadable".into()), ("why", e)]),
        }
    }

    let mut hat = None;
    if cfg.hat {
        let refuse = if cfg.hat_item.is_none() {
            Some("no_probe_hat_item".into())
        } else if !bad.is_empty() {
            Some("prologue_mismatch".into())
        } else if !journal_ok {
            Some("no_journal_path".into())
        } else {
            journal_blocks(left.as_deref())
        };
        match (refuse, plan(cfg)) {
            (None, Some(plan)) => {
                emit("hat_armed", &[("item", hex32(plan.item)), ("pack", hex32(plan.pack)), ("effective_pack", hex32(plan.effective_pack()))]);
                hat = Some(HatMachine::new(plan));
            }
            (r, _) => emit("refuse", &[("what", "hat".into()), ("reason", r.unwrap_or_else(|| "no_plan".into()))]),
        }
    }
    let mut force = None;
    if cfg.force_save {
        if hat.is_none() {
            emit("refuse", &[("what", "force_save".into()), ("reason", "hat_not_armed".into())]);
        } else if bad_force.len() > bad.len() {
            emit("refuse", &[("what", "force_save".into()), ("reason", "prologue_mismatch".into())]);
        } else {
            emit("force_save_armed", &[("delay_s", cfg.force_delay_s.to_string()), ("wait_s", cfg.force_wait_s.to_string()), ("timeout_s", cfg.force_timeout_s.to_string())]);
            force = Some(ForceSave::new(u64::from(cfg.force_delay_s) * 1000, u64::from(cfg.force_wait_s) * 1000, u64::from(cfg.force_timeout_s) * 1000));
        }
    }
    let round_stage = if cfg.hat_item.is_none() && left_journal.as_ref().is_some_and(|j| j.state == JState::Held) { "B2" } else { "round" };
    let watch_item = cfg.hat_item.or(left_journal.map(|j| j.hat));
    let e0 = cfg.e0.then(|| E0 {
        next_frame: 1,
        rounds: 0,
        cur: None,
        prev: None,
        changed: Vec::new(),
        with_player: 0,
        disagree: 0,
        type_known: true,
        worn_ok: true,
        hat_fit: None,
        last_skip: None,
        done: false,
    });
    Exp {
        items,
        e0,
        hat,
        journal_ok,
        watch_item,
        logged_key: None,
        hat_beat_ms: 0,
        hat_done_logged: false,
        cap_dir: None,
        cap_hold_at: None,
        cap_hold_shots: 0,
        sig: None,
        sig_logged_ms: 0,
        force,
        force_wait: None,
        last_gate: Some("not_sampled"),
        round_stage,
        cap_takeover_due: false,
    }
}

/// The experiments' step of one frame (frame hook thread), before the scene watcher and the takeover.
pub(crate) fn frame(p: &mut Probe) {
    if p.exp.e0.as_ref().is_some_and(|e| !e.done) {
        e0_frame(p);
    }
    if p.exp.hat.is_some() || p.exp.round_stage == "B2" || p.scene_on() {
        save_sig_frame(p, "change");
    }
    if p.exp.force.as_ref().is_some_and(|f| !f.done()) {
        force_frame(p);
    }
    let every = match p.exp.hat.as_ref() {
        Some(h) if h.done() => 0,
        Some(h) if h.holding_forever() => WATCH_EVERY,
        Some(_) => HAT_EVERY,
        None => 0,
    };
    if every != 0 && p.frame % every == 0 {
        hat_frame(p);
    }
}

/// Whether the E0 rounds, the hat machine and the forced autosave are all done.
pub(crate) fn over(p: &Probe) -> bool {
    let e0_over = p.exp.e0.as_ref().is_none_or(|e| e.done);
    let hat_over = p.exp.hat.as_ref().is_none_or(|h| h.done()) && p.exp.force.as_ref().is_none_or(|f| f.done());
    e0_over && hat_over
}

pub(crate) struct Round {
    n: u32,
    facts: RoundFacts,
    at: usize,
    disagree: u32,
    fit_yes: [u32; 2],
    watch_present: Option<bool>,
}

pub(crate) struct E0 {
    next_frame: u64,
    rounds: u32,
    cur: Option<Round>,
    prev: Option<RoundFacts>,
    changed: Vec<&'static str>,
    with_player: u32,
    disagree: u32,
    type_known: bool,
    worn_ok: bool,
    hat_fit: Option<bool>,
    last_skip: Option<&'static str>,
    done: bool,
}

// ------------------------------------------------------------------------------------------------ E0

fn e0_frame(p: &mut Probe) {
    let base = p.base;
    let frame = p.frame;
    let every = u64::from(p.cfg.e0_every);
    let rounds_max = p.cfg.e0_rounds;
    let watch = p.exp.watch_item;
    let Some(e) = p.exp.e0.as_mut() else { return };
    if e.cur.is_none() {
        if frame < e.next_frame {
            return;
        }
        let pr = read_player(&ProcMem, base);
        if pr.ped == 0 {
            let why = pr.error.unwrap_or("no_player");
            if e.last_skip != Some(why) {
                emit("e0_skip", &[("reason", why.into())]);
                e.last_skip = Some(why);
            }
            e.next_frame = frame + every.min(120);
            return;
        }
        // E0 run 02 (2026-12-10): the first round read the loading screen's stand-in ped (model 0xb7b4fc806678d5d2,
        // 1 worn item) and the verdict counted the switch to the protagonist as instability; rounds start only once
        // the player is a protagonist (Lucia, Jason, or the configured hat models)
        let protagonist = pr.model_key.is_some_and(|k| {
            k == LUCIA_KEY || k == JASON_KEY || k == p.cfg.hat_model || Some(k) == p.cfg.hat_alt_model
        });
        if !protagonist {
            let why = "not_protagonist";
            if e.last_skip != Some(why) {
                emit("e0_skip", &[("reason", why.into()), ("model", opt_hex(pr.model_key))]);
                e.last_skip = Some(why);
            }
            e.next_frame = frame + every.min(120);
            return;
        }
        e.last_skip = None;
        let n = e.rounds + 1;
        let (worn, skipped, worn_err) = match pr.meta.map(|m| read_worn(&ProcMem, m)) {
            Some(Ok((w, s))) => (Some(w), s, "-"),
            Some(Err(er)) => (None, 0, er),
            None => (None, 0, "no_metaped"),
        };
        let mut inv_head = vec![0u8; 0x40];
        let inv_ok = pr.inv.is_some_and(|i| mem::bytes(i, &mut inv_head));
        if !inv_ok {
            inv_head.clear();
        }
        let watch_present = watch.and_then(|h| worn.as_ref().map(|w| w.iter().any(|s| s.item == h)));
        let pause = mem::u8(base + GAME_PAUSED_BYTE);
        let vehicle = mem::u64(base + VEHICLE_PTR);
        emit(
            "e0_round",
            &[
                ("round", n.to_string()),
                ("ped", hex64(pr.ped as u64)),
                ("ent", pr.ent.map_or("unreadable".into(), hex32)),
                ("draw", opt_hex(pr.draw)),
                ("record", opt_hex(pr.record.map(|r| r as u64))),
                ("model", opt_hex(pr.model_key)),
                ("marker", pr.marker.map_or("unreadable".into(), hex32)),
                ("type", pr.mtype.map_or("unknown".into(), |t| t.to_string())),
                ("meta", opt_hex(pr.meta.map(|m| m as u64))),
                ("worn_count", worn.as_ref().map_or("unreadable".into(), |w| w.len().to_string())),
                ("worn_skipped", skipped.to_string()),
                ("worn_error", worn_err.into()),
                ("inv", opt_hex(pr.inv.map(|i| i as u64))),
                ("inv_count", "unavailable".into()),
                ("inv_count_why", "no_count_field_located_A-wardrobe_s3".into()),
                ("inv_head", if inv_ok { inv_head.iter().map(|b| format!("{b:02x}")).collect() } else { "unreadable".into() }),
                ("pause", pause.map_or("unreadable".into(), |b| b.to_string())),
                ("vehicle", opt_hex(vehicle)),
                ("watch_item", watch.map_or("-".into(), hex32)),
                ("watch_present", watch_present.map_or("-".into(), yn)),
                ("error", pr.error.unwrap_or("-").into()),
            ],
        );
        let items = worn.as_ref().map(|w| items_of(w)).unwrap_or_default();
        let sig = SaveSig::read(&ProcMem, base);
        emit("save_sig", &[vec![("reason", "round".to_string()), ("round", n.to_string())], sig.fields()].concat());
        if let (Some(h), Some(inv)) = (watch, pr.inv) {
            ownership_line(inv, &items, p.exp.round_stage, h, Some(n), watch_present);
        }
        let worn_changed = e.prev.as_ref().is_none_or(|pv| pv.worn != items);
        if let (Some(w), true) = (worn.as_ref(), worn_changed) {
            for s in w {
                emit("e0_worn", &[("round", n.to_string()), ("i", s.index.to_string()), ("item", hex32(s.item)), ("cat", hex32(s.cat)), ("words", item_list(&s.words))]);
            }
        }
        e.type_known &= pr.mtype.is_some();
        e.worn_ok &= worn.is_some();
        let facts = RoundFacts { ped: pr.ped, ent: pr.ent, mtype: pr.mtype, model_key: pr.model_key, meta: pr.meta, inv: pr.inv, inv_head, worn: items, fits: Vec::new() };
        e.cur = Some(Round { n, facts, at: 0, disagree: 0, fit_yes: [0, 0], watch_present });
        return;
    }
    // lookups, a few per frame
    let first_round = e.prev.is_none();
    let prev_fits = e.prev.as_ref().map(|pv| pv.fits.clone()).unwrap_or_default();
    let Some(r) = e.cur.as_mut() else { return };
    let end = (r.at + LOOKUPS_PER_FRAME).min(p.exp.items.len());
    for it in &p.exp.items[r.at..end] {
        let mut fits = [None, None];
        let mut detail = [String::new(), String::new()];
        for t in 0..2u8 {
            let replica = metaped_lookup(&ProcMem, base, t, it.item);
            let called = if p.lookup_ok && replica.is_ok() {
                match lookup_call(base, t, it.item) {
                    Ok(v) => Some(v),
                    Err(f) => {
                        p.lookup_ok = false;
                        emit("e0_fault", &[("call", "metaped_lookup_item".into()), ("code", hex32(f.code)), ("at", hex64(f.address as u64)), ("data", hex64(f.data as u64)), ("calls", "stopped".into())]);
                        None
                    }
                }
            } else {
                None
            };
            let rep_ptr = match replica {
                Ok(Lookup::Found(x)) => Some(x as u64),
                Ok(_) => Some(0),
                Err(_) => None,
            };
            if let (Some(c), Some(rp)) = (called, rep_ptr) {
                if c != rp {
                    r.disagree += 1;
                }
            }
            fits[t as usize] = called.map(|c| c > 0x1_0000);
            if fits[t as usize] == Some(true) {
                r.fit_yes[t as usize] += 1;
            }
            detail[t as usize] = format!(
                "{}/{}",
                called.map_or("nocall".into(), |c| if c == 0 { "0".into() } else { hex64(c) }),
                match replica {
                    Ok(Lookup::Found(x)) => hex64(x as u64),
                    Ok(Lookup::Absent) => "0".into(),
                    Ok(Lookup::NotBuilt) => "notbuilt".into(),
                    Err(er) => er.to_string(),
                }
            );
        }
        let entry = (it.item, fits[0], fits[1]);
        let changed = !first_round && prev_fits.iter().find(|f| f.0 == it.item) != Some(&entry);
        if first_round || changed {
            emit(
                "e0_fit",
                &[
                    ("round", r.n.to_string()),
                    ("item", hex32(it.item)),
                    ("gender", it.gender.to_string()),
                    ("fit0", fit_text(fits[0])),
                    ("fit1", fit_text(fits[1])),
                    ("call_replica0", detail[0].clone()),
                    ("call_replica1", detail[1].clone()),
                    ("changed", yn(changed)),
                ],
            );
        }
        r.facts.fits.push(entry);
    }
    r.at = end;
    if r.at < p.exp.items.len() {
        return;
    }
    // round complete
    let Some(r) = e.cur.take() else { return };
    let changed = e.prev.as_ref().map(|pv| changed_facts(pv, &r.facts)).unwrap_or_default();
    for c in &changed {
        if !e.changed.contains(c) {
            e.changed.push(c);
        }
    }
    e.with_player += 1;
    e.disagree += r.disagree;
    if let (Some(h), Some(t)) = (p.cfg.hat_item, r.facts.mtype) {
        let f = r.facts.fits.iter().find(|f| f.0 == h).and_then(|f| if t == 0 { f.1 } else { f.2 });
        if f.is_some() {
            e.hat_fit = f;
        }
    }
    emit(
        "e0_stable",
        &[
            ("round", r.n.to_string()),
            ("compared_with_previous", yn(e.prev.is_some())),
            ("changed", if changed.is_empty() { "-".into() } else { changed.join(",") }),
            ("fit_yes_type0", r.fit_yes[0].to_string()),
            ("fit_yes_type1", r.fit_yes[1].to_string()),
            ("items", p.exp.items.len().to_string()),
            ("call_replica_disagree", r.disagree.to_string()),
            ("watch_present", r.watch_present.map_or("-".into(), yn)),
        ],
    );
    e.prev = Some(r.facts);
    e.rounds = r.n;
    e.next_frame = frame + every;
    if rounds_max != 0 && e.rounds >= rounds_max {
        let (v, why) = e0_verdict(e.with_player, e.type_known, e.worn_ok, &e.changed, e.disagree, e.hat_fit);
        emit(
            "e0_done",
            &[
                ("verdict", v.into()),
                ("why", why),
                ("rounds", e.rounds.to_string()),
                ("changed_any", if e.changed.is_empty() { "-".into() } else { e.changed.join(",") }),
                ("lookup_calls", yn(p.lookup_ok)),
                ("hat_fit", fit_text(e.hat_fit)),
            ],
        );
        e.done = true;
    }
}

// ------------------------------------------------------------------------------------------------ E1

struct DllEnv<'a> {
    game: &'a mut LiveGame,
    journal_ok: bool,
    base: usize,
}

impl HatEnv for DllEnv<'_> {
    fn game(&mut self) -> &mut dyn Game {
        self.game
    }
    fn write_journal(&mut self, j: &Journal) -> bool {
        self.journal_ok && crate::write_beside_atomic(JOURNAL_FILE, &j.to_text())
    }
    fn log(&mut self, ev: &str, kv: &[(&str, String)]) {
        emit(ev, kv);
    }
    fn ownership(&mut self, stage: &str, item: u32) {
        let pr = read_player(&ProcMem, self.base);
        let worn = pr.meta.and_then(|m| read_worn(&ProcMem, m).ok()).map(|(w, _)| items_of(&w)).unwrap_or_default();
        match pr.inv {
            Some(inv) => ownership_line(inv, &worn, stage, item, None, None),
            None => emit("owned", &[("stage", stage.into()), ("item", hex32(item)), ("owned", "unknown".into()), ("owned_guess", "none".into()), ("why", "inventory_unreadable".into())]),
        }
    }
}

/// `ev=owned`: the answer is always `owned=unknown` (no proven inventory layout, BR s4); the bounded memory search
/// (`probe_logic::scan_ids`) and its calibration on the worn items go beside it.
fn ownership_line(inv: usize, worn: &[u32], stage: &str, item: u32, round: Option<u32>, watch_present: Option<bool>) {
    let mut ids = vec![item];
    for w in worn {
        if *w != item && !ids.contains(w) && ids.len() < 65 {
            ids.push(*w);
        }
    }
    let scan = scan_ids(&ProcMem, inv, &ids);
    let worn_total = ids.len() - 1;
    let worn_found = scan.hits.iter().skip(1).filter(|h| **h > 0).count();
    let item_hits = scan.hits.first().copied().unwrap_or(0);
    emit(
        "owned",
        &[
            ("stage", stage.into()),
            ("round", round.map_or("-".into(), |r| r.to_string())),
            ("item", hex32(item)),
            ("owned", "unknown".into()),
            ("owned_guess", owned_guess(item_hits, worn_found, worn_total).into()),
            ("item_hits", item_hits.to_string()),
            ("calib_worn_found", format!("{worn_found}/{worn_total}")),
            ("blocks", scan.blocks.to_string()),
            ("unreadable", scan.unreadable.to_string()),
            ("inv", hex64(inv as u64)),
            ("watch_present", watch_present.map_or("-".into(), yn)),
        ],
    );
}

/// Logs the save signals when they changed since the last line (`reason` = change).
fn save_sig_frame(p: &mut Probe, reason: &str) {
    let sig = SaveSig::read(&ProcMem, p.base);
    let now = now_ms();
    // a save in progress (state != 0) or a forced save being watched: a line at least every SIG_HEARTBEAT_MS
    let live = sig.state.is_some_and(|s| s != 0) || p.exp.force.as_ref().is_some_and(|f| f.watching());
    let reason = if p.exp.sig != Some(sig) {
        Some(reason)
    } else if live && now.saturating_sub(p.exp.sig_logged_ms) >= SIG_HEARTBEAT_MS {
        Some("heartbeat")
    } else {
        None
    };
    if let Some(reason) = reason {
        emit("save_sig", &[vec![("reason", reason.to_string())], sig.fields()].concat());
        p.exp.sig = Some(sig);
        p.exp.sig_logged_ms = now;
    }
}

/// Where 0x4B40's `[gs:0x58]` load points in the thread's TLS array: 0 if the load is the original instruction, the
/// host thunk's `index * 8` if the larp host rewrote it as `call thunk; nop4`; None if neither form is recognised.
fn game_tls_disp(base: usize) -> Option<usize> {
    let mut b = [0u8; 9];
    if !ProcMem.bytes(base + TID_READ_RVA, &mut b) {
        return None;
    }
    if b == TLS_LOAD_RAX {
        return Some(0);
    }
    if b[0] != 0xe8 || b[5..9] != NOP4 {
        return None;
    }
    let rel = i32::from_le_bytes([b[1], b[2], b[3], b[4]]) as i64;
    let target = (base + TID_READ_RVA + 5) as i64 + rel;
    let mut t = [0u8; 17];
    if target <= 0 || !ProcMem.bytes(target as usize, &mut t) {
        return None;
    }
    host_tls_thunk_disp(&t).map(|d| d as usize)
}

/// This thread's game thread id as 0x4B40 reads it ([[gs:0x58][0] + 0x1454]), through the safe readers; None if
/// unreadable or not yet assigned (0xFFFFFFFF; the probe does not assign one).
fn game_thread_id(base: usize) -> Option<u32> {
    let tls = crate::frame::teb(0x58);
    let block = mem::u64(tls as usize + game_tls_disp(base)?)?;
    match mem::u32(block as usize + GAME_TID_OFFSET)? {
        NO_GAME_TID => None,
        t => Some(t),
    }
}


/// The one forced autosave: waits for the held hat, the gate, a free lock and clear signals, calls once, then watches.
fn force_frame(p: &mut Probe) {
    let base = p.base;
    let sig = SaveSig::read(&ProcMem, base);
    let held = p.exp.hat.as_ref().is_some_and(|h| h.holding_forever() && matches!(h.verdict(), Some(Verdict::Held { .. })));
    // the hat machine's gate (sampled every 30 frames in the hold) plus fresh pause and vehicle reads
    let fresh = mem::u8(base + GAME_PAUSED_BYTE) == Some(0) && mem::u64(base + VEHICLE_PTR) == Some(0);
    let gate_clear = p.exp.last_gate.is_none() && fresh;
    let lock = mem::u64(base + SAVE_LOCK);
    let tid = game_thread_id(base);
    let lock_free = lock == Some(LOCK_FREE) && tid.is_some();
    let Some(f) = p.exp.force.as_mut() else { return };
    if !f.called() {
        let why = if !held {
            "hat_not_held".to_string()
        } else if !gate_clear {
            format!("gate_{}", p.exp.last_gate.unwrap_or(if fresh { "-" } else { "paused_or_vehicle" }))
        } else if lock != Some(LOCK_FREE) {
            format!("lock_word_{}", opt_hex(lock))
        } else if tid.is_none() {
            "no_game_thread_id".to_string()
        } else if !sig.ready_for_force() {
            "save_signals_not_clear".to_string()
        } else {
            "-".to_string()
        };
        if p.exp.force_wait.as_deref() != Some(why.as_str()) {
            emit("force_wait", &[("reason", why.clone())]);
            p.exp.force_wait = Some(why);
        }
    }
    let (action, ev) = f.step(now_ms(), held, gate_clear, lock_free, &sig);
    let mut ev = ev;
    if action == ForceAction::Call {
        let tid = tid.unwrap_or(NO_GAME_TID);
        emit("force_save", &[vec![("step", "call".to_string()), ("lock", opt_hex(lock)), ("tid", hex32(tid))], sig.fields()].concat());
        let r = match guard::guarded(|| self::probe_calls::force_autosave(base, tid)) {
            Ok(c) => c,
            Err(fault) => {
                emit("force_save", &[("step", "fault".into()), ("code", hex32(fault.code)), ("at", hex64(fault.address as u64)), ("data", hex64(fault.data as u64)), ("note", "lock_may_be_held_no_further_calls".into())]);
                ForceCall::Fault
            }
        };
        match r {
            ForceCall::Ret(v) => emit("force_save", &[("step", "returned".into()), ("ret", v.to_string())]),
            ForceCall::LockBusy(w) => {
                emit("force_save", &[("step", "lock_busy".into()), ("lock", hex64(w)), ("note", "nothing_called_retry_later".into())]);
                p.exp.force_wait = None;
            }
            ForceCall::Fault => {}
        }
        ev = f.called_result(r);
        if r == ForceCall::Fault {
            // a fault inside the lock: stop every probe call for the session
            p.lookup_ok = false;
            ON.store(false, Relaxed);
        }
    }
    if let ForceEvent::Done(result) = ev {
        emit(
            "save_done",
            &[
                ("result", result.into()),
                ("slot", sig.slot.map_or("?".into(), |x| x.to_string())),
                ("autosave", sig.autosave.map_or("?".into(), |x| x.to_string())),
                ("state", sig.state.map_or("?".into(), |x| x.to_string())),
            ],
        );
        if result == "saved" {
            if let (Some(h), Some(inv)) = (p.exp.watch_item, read_player(&ProcMem, base).inv) {
                let pr = read_player(&ProcMem, base);
                let worn = pr.meta.and_then(|m| read_worn(&ProcMem, m).ok()).map(|(w, _)| items_of(&w)).unwrap_or_default();
                ownership_line(inv, &worn, "after_save", h, None, Some(worn.contains(&h)));
            }
        }
    }
}

fn hat_frame(p: &mut Probe) {
    let base = p.base;
    let pr = read_player(&ProcMem, base);
    let ped_raw = mem::u64(base + PLAYER_PED_PTR).map(|x| if x < 0x1_0000 { 0 } else { x });
    let position = match ped_raw {
        Some(x) if x != 0 => {
            let mut b = [0u8; 16];
            if mem::bytes(x as usize + 0x70, &mut b) { decode_position(&b) } else { None }
        }
        _ => None,
    };
    let raw = RawSignals { pause_byte: mem::u8(base + GAME_PAUSED_BYTE), vehicle_ptr: mem::u64(base + VEHICLE_PTR), ped_ptr: ped_raw, position };
    let obs = p.signals.observe(raw);
    let has_ped = pr.ped != 0;
    // owner 2026-12-10: the protagonist that loads varies; while the machine still waits (before its first game call
    // that changes anything), switch to the alternate hat when the player is the alternate model
    if let (Some(ai), Some(am), Some(k)) = (p.cfg.hat_alt_item, p.cfg.hat_alt_model, pr.model_key) {
        if let Some(h) = p.exp.hat.as_mut() {
            if k == am && h.phase_name() == "wait" && h.plan.item != ai {
                let was = h.plan.item;
                h.plan.item = ai;
                emit("hat_alt", &[("model", hex64(am)), ("item", hex32(ai)), ("was", hex32(was))]);
            }
        }
    }
    let want_model = match (p.cfg.hat_alt_item, p.cfg.hat_alt_model, p.exp.hat.as_ref()) {
        (Some(ai), Some(am), Some(h)) if h.plan.item == ai => am,
        _ => p.cfg.hat_model,
    };
    let g = GateRead {
        present: obs.gate.player_present,
        loading: obs.gate.loading,
        paused: obs.gate.paused,
        vehicle: obs.gate.in_vehicle,
        model_ok: if has_ped { pr.model_key.map(|k| k == want_model) } else { None },
        draw_ok: if has_ped { pr.draw.map(|d| d != 0) } else { None },
        meta_ok: if has_ped { Some(pr.meta.is_some()) } else { None },
    };
    let worn = pr.meta.and_then(|m| read_worn(&ProcMem, m).ok()).map(|(w, _)| w);
    let Some(h) = p.exp.hat.as_mut() else { return };
    let item = h.plan.item;
    let fit = match (pr.mtype, p.lookup_ok) {
        // the game's own lookup, only while the machine still decides (before the first call)
        (Some(t), true) if h.phase_name() == "wait" => match lookup_call(base, t, item) {
            Ok(v) => Some(v > 0x1_0000),
            Err(f) => {
                p.lookup_ok = false;
                emit("hat_fault", &[("call", "metaped_lookup_item".into()), ("code", hex32(f.code)), ("at", hex64(f.address as u64))]);
                None
            }
        },
        (Some(_), true) => Some(true),
        _ => None,
    };
    p.exp.last_gate = gate_block(&g);
    let sense = Sense {
        now_ms: now_ms(),
        gate: p.exp.last_gate,
        ped: pr.ped,
        ent: pr.ent.unwrap_or(0),
        mtype: pr.mtype,
        model: pr.model_key.unwrap_or(0),
        worn,
        fit,
    };
    p.game.retarget(pr.ped, sense.ent, pr.mtype.unwrap_or(0));
    // E1 run 08 (2026-12-10): the machine logged nothing for 34 s after its gate cleared; a heartbeat every ~5 s
    // while it waits shows what it sees
    if h.phase_name() == "wait" && now_ms().saturating_sub(p.exp.hat_beat_ms) >= 5_000 {
        p.exp.hat_beat_ms = now_ms();
        emit("hat_wait", &[
            ("gate", sense.gate.unwrap_or("-").into()),
            ("fit", sense.fit.map_or("unknown".into(), |f| if f { "yes" } else { "no" }.into())),
            ("mtype", sense.mtype.map_or("unknown".into(), |t| t.to_string())),
            ("worn", sense.worn.as_ref().map_or("unreadable".into(), |w| w.len().to_string())),
            ("item", hex32(h.plan.item)),
            ("lookup_ok", if p.lookup_ok { "yes" } else { "no" }.into()),
            ("now_ms", sense.now_ms.to_string()),
        ]);
    }
    let before = h.phase_name();
    {
        let mut env = DllEnv { game: &mut p.game, journal_ok: p.exp.journal_ok, base };
        h.step(&sense, &mut env);
    }
    if p.game.last_key != p.exp.logged_key {
        if let Some(k) = p.game.last_key {
            emit("hat_key", &[("item", hex32(item)), ("key", k.iter().map(|b| format!("{b:02x}")).collect()), ("type", pr.mtype.map_or("unknown".into(), |t| t.to_string()))]);
        }
        p.exp.logged_key = p.game.last_key;
    }
    let after = h.phase_name();
    if after != before {
        emit("hat_phase", &[("from", before.into()), ("to", after.into())]);
    }
    if !p.exp.hat_done_logged {
        if let Some(what) = fault_seen(h) {
            let (code, at, data) = crate::live::last_fault();
            emit("hat_fault_detail", &[("what", what), ("code", hex32(code)), ("at", hex64(at as u64)), ("data", hex64(data as u64))]);
            p.exp.hat_done_logged = true;
        }
    }
    if p.cfg.capture {
        capture_frame_hooks(p, before, after);
    }
}

/// The `cap ... no_capture_folder` line was written (once per session).
static CAP_NO_FOLDER_SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Hold-phase picture times after the hat showed (ms): streaming and the camera both move, so several.
const CAP_HOLD_MS: [u64; 6] = [300, 1_000, 2_500, 5_000, 10_000, 20_000];

/// probe_capture: asks the larp host for a picture of the frame two presents ahead by creating `now` in its capture
/// folder (larp-gpu capture.rs `listed`; the host removes the file and saves `frame-<n>.png` at half size). Never
/// waits; a `now` not yet taken by the host is left as it is (the next picture is skipped and logged).
pub(crate) fn capture_now(p: &mut Probe, tag: &str) {
    if p.exp.cap_dir.is_none() {
        match p.cfg.capture_dir.as_deref() {
            Some(d) => p.exp.cap_dir = Some(std::path::PathBuf::from(d)),
            None => {
                // said once per session: it was 12,348 of the 111,936 probe lines 12-10/11, eating the 20,000-line
                // budget (findings/DB-audit.md)
                if !CAP_NO_FOLDER_SAID.swap(true, Relaxed) {
                    emit("cap", &[("tag", tag.into()), ("result", "no_capture_folder".into()), ("further", "not_logged".into())]);
                }
                return;
            }
        }
    }
    let Some(dir) = p.exp.cap_dir.as_ref() else { return };
    let f = dir.join("now");
    let result = if f.exists() {
        "busy_previous_not_taken"
    } else {
        match std::fs::write(&f, b"") {
            Ok(()) => "asked",
            Err(_) => "write_failed",
        }
    };
    emit("cap", &[("tag", tag.into()), ("result", result.into()), ("now_ms", now_ms().to_string())]);
}

/// The picture schedule around the hat: `pre` as the item is requested (not shown yet), `hold_<ms>` after it shows,
/// `post` once the restore is verified.
fn capture_frame_hooks(p: &mut Probe, before: &str, after: &str) {
    if before == "wait" && after == "request" {
        capture_now(p, "pre");
    }
    if before == "verify" && after == "hold" {
        p.exp.cap_hold_at = Some(now_ms());
        p.exp.cap_hold_shots = 0;
    }
    if after == "done" && before != "done" {
        capture_now(p, "post");
        p.exp.cap_hold_at = None;
    }
    if let Some(at) = p.exp.cap_hold_at {
        if after == "hold" {
            if let Some(&due) = CAP_HOLD_MS.get(p.exp.cap_hold_shots) {
                if now_ms().saturating_sub(at) >= due {
                    p.exp.cap_hold_shots += 1;
                    capture_now(p, &format!("hold_{due}"));
                }
            }
        } else {
            p.exp.cap_hold_at = None;
        }
    }
}

/// The fault reason of a finished machine (for the detail line), once.
fn fault_seen(h: &HatMachine) -> Option<String> {
    match h.verdict() {
        Some(Verdict::Fault(r)) => Some(r.clone()),
        _ => None,
    }
}


/// The game routines only the probe experiments call (the other wears calls are `wears::probe_calls`).
pub(crate) mod probe_calls {
    use crate::probe_logic::{lock_taken, FN_AUTOSAVE, FN_LOCK_LEAVE, LOCK_COUNT_OFFSET, LOCK_FREE, SAVE_LOCK};
    use crate::testkit::probe_exp_logic::ForceCall;

    /// The autosave native's own sequence (handler 0x4461180, findings/BP s3) with a bounded lock enter: take lock
    /// 0xAAD44E0 by one `lock cmpxchg` from LOCK_FREE to (tid << 32) | 1 and set its count to 1 (what 0x4B40 does on a
    /// free lock, findings/BR s9), or give up at once with the word found; never 0x4B40 itself, which can block. Then
    /// 0x44817F0() -> bool (starts the autosave task or refuses), then the game's own leave 0x4D9DAB0(0xAAD44E0).
    /// `tid` = this thread's game thread id; the caller checked the lock is 8-aligned and readable.
    pub fn force_autosave(base: usize, tid: u32) -> ForceCall {
        use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::{Acquire, Relaxed}};
        let lock = base + SAVE_LOCK;
        // SAFETY: see the module contract; the lock object is the game's global the native passes, 8-aligned.
        unsafe {
            let word = AtomicU64::from_ptr(lock as *mut u64);
            if let Err(found) = word.compare_exchange(LOCK_FREE, lock_taken(tid), Acquire, Relaxed) {
                return ForceCall::LockBusy(found);
            }
            AtomicU32::from_ptr((lock + LOCK_COUNT_OFFSET) as *mut u32).store(1, Relaxed);
            let request: unsafe extern "win64" fn() -> u8 = std::mem::transmute(base + FN_AUTOSAVE);
            let leave: unsafe extern "win64" fn(usize) = std::mem::transmute(base + FN_LOCK_LEAVE);
            let r = request();
            leave(lock);
            ForceCall::Ret(r)
        }
    }
}
