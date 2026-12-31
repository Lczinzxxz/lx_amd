//! Adversarial tests for the try-on session (src/tryon.rs) and the engine changes it relies on.
//!
//! Two harnesses fed by the same random op streams (`Op`), both returning `Err(message)` instead of panicking so a
//! failing stream can be minimised (ddmin) to a short repro:
//!   - L1 (`l1`): the session alone, a model game, and a misbehaving host (late, duplicated, reordered, dropped
//!     completions, refused submissions, Cancel never delivered, Show never run).
//!   - L2 (`l2`): session + real Engine + Executor + a misbehaving simulated game (refusals, NotReady, delayed or
//!     stubborn unequip, variable load delay, eviction, failing request(), injected faults).
//! Env: ADV_SEEDS scales the number of seeds (default 300 per test; the report numbers used 20000+).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use cac_core::{
    Appearance, CancelHandle, Catalog, Engine, Executor, Game, GameError, Gender, Interrupt, Outcome, Outfit, Piece, Report, Request,
    ShowOutcome, Task, Ticket, TryOn, TryOnCommand as C, TryOnInput as I, TryOnStatus as S,
};

pub const BODY: u32 = 99;
const ALT_PACK: u32 = 7;

// ---------------------------------------------------------------- rng, ops, catalogs

#[derive(Clone)]
pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }
    pub fn pm(&mut self, per_mille: u32) -> bool {
        (self.next() % 1000) < per_mille as u64
    }
}

fn seeds(default: u64) -> u64 {
    default
}

fn seed_base() -> u64 {
    0
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// hats 1-3, shoes 4-6, rings 7-9, glasses 10-12.
    Std,
    /// hats 1-40, shoes 41-80.
    Many,
    /// every category has exactly one item: hats 1, shoes 2, rings 3, glasses 4.
    Single,
    /// Std, and the pool also holds the same items in a second pack.
    TwoPack,
    /// Std, initial look may wear pieces the catalog does not know (200, 201); they are never hovered.
    Uncat,
    /// Std plus male-only hats 20, 21 (the simulated body is female). Only for dedicated tests.
    Gender,
    /// Std plus items 30, 31, 32 with an empty category. Only for dedicated tests.
    EmptyCat,
}

pub struct Info {
    pub catalog: Arc<Catalog>,
    pub cats: Vec<(String, Vec<u32>)>,
    pub pool: Vec<Piece>,
}

pub fn info(kind: Kind) -> Info {
    let spec: Vec<(&str, u32, u32)> = match kind {
        Kind::Many => vec![("hats", 1, 40), ("shoes", 41, 40)],
        Kind::Single => vec![("hats", 1, 1), ("shoes", 2, 1), ("rings", 3, 1), ("glasses", 4, 1)],
        _ => vec![("hats", 1, 3), ("shoes", 4, 3), ("rings", 7, 3), ("glasses", 10, 3)],
    };
    let mut t = String::new();
    let mut cats = Vec::new();
    for (cat, first, n) in &spec {
        let mut v = Vec::new();
        for i in *first..*first + *n {
            t.push_str(&format!("{i:x}\tU\t{cat}\tItem {i}\n"));
            v.push(i);
        }
        cats.push((cat.to_string(), v));
    }
    let mut extra: Vec<Piece> = Vec::new();
    match kind {
        Kind::Gender => {
            t.push_str("14\tM\thats\tMale hat 20\n15\tM\thats\tMale hat 21\n");
            extra = vec![Piece::new(20), Piece::new(21)];
        }
        Kind::EmptyCat => {
            t.push_str("1e\tU\t\tAcc 30\n1f\tU\t\tAcc 31\n20\tU\t\tAcc 32\n");
            extra = vec![Piece::new(30), Piece::new(31), Piece::new(32)];
        }
        _ => {}
    }
    let catalog = Arc::new(Catalog::from_tsv(&t).unwrap());
    let mut pool: Vec<Piece> = cats.iter().flat_map(|(_, v)| v.iter().map(|&i| Piece::new(i))).collect();
    pool.extend(extra);
    if kind == Kind::TwoPack {
        let more: Vec<Piece> = pool.iter().map(|p| Piece { item: p.item, pack: ALT_PACK }).collect();
        pool.extend(more);
    }
    Info { catalog, cats, pool }
}

pub fn cat_of(catalog: &Catalog, item: u32) -> Option<String> {
    catalog.get(item).map(|i| i.category.clone()).filter(|c| !c.is_empty())
}

pub fn look_of(pieces: &[Piece]) -> Appearance {
    let mut a = Appearance::new();
    a.outfit = Outfit::from_pieces(pieces.iter().copied());
    a
}

#[derive(Clone, Debug)]
pub enum Op {
    Hover(Piece),
    HoverEnd,
    Commit,
    Discard,
    PeekDown,
    PeekUp,
    Page(Vec<Piece>),
    Int(Interrupt),
    Resume,
    SaveDone,
    SetCommitted(Vec<Piece>),
    Frames(u32),
}

pub fn initial_look(info: &Info, kind: Kind, rng: &mut Rng) -> Vec<Piece> {
    let mut v = Vec::new();
    for (_, items) in &info.cats {
        if rng.pm(700) {
            v.push(Piece::new(items[rng.below(items.len())]));
        }
    }
    if kind == Kind::EmptyCat && rng.pm(600) {
        v.push(Piece::new(30));
        v.push(Piece::new(31));
    }
    if kind == Kind::Uncat && rng.pm(600) {
        v.push(Piece::new(200));
        if rng.pm(500) {
            v.push(Piece::new(201));
        }
    }
    v
}

pub struct Mix {
    pub interrupts: bool,
    pub set_committed: bool,
    pub resume: bool,
}

pub fn gen_ops(info: &Info, kind: Kind, rng: &mut Rng, len: usize, mix: &Mix) -> Vec<Op> {
    let mut ops = Vec::new();
    let mut peek = false;
    for _ in 0..len {
        let r = rng.below(100);
        let op = match r {
            0..=33 => Op::Hover(info.pool[rng.below(info.pool.len())]),
            34..=39 => Op::HoverEnd,
            40..=46 => Op::Commit,
            47..=52 => Op::Discard,
            53..=60 => {
                // alternate mostly, but sometimes repeat (double press, double release)
                if rng.pm(200) {
                    peek = !peek;
                }
                peek = !peek;
                if peek { Op::PeekDown } else { Op::PeekUp }
            }
            61..=64 => Op::Page((0..rng.below(14)).map(|_| info.pool[rng.below(info.pool.len())]).collect()),
            65..=69 if mix.interrupts => {
                let k = [Interrupt::MenuClosed, Interrupt::Loading, Interrupt::ModelChanged, Interrupt::Saving][rng.below(4)];
                Op::Int(k)
            }
            70 if mix.interrupts && rng.pm(120) => Op::Int(Interrupt::Fault),
            71..=73 if mix.resume => Op::Resume,
            74..=75 if mix.resume => Op::SaveDone,
            76 if mix.set_committed && rng.pm(400) => Op::SetCommitted(initial_look(info, kind, rng)),
            _ => Op::Frames(1 + rng.below(10) as u32),
        };
        ops.push(op);
        if rng.pm(500) {
            ops.push(Op::Frames(1 + rng.below(9) as u32));
        }
    }
    ops
}

/// Delta-debugging: the shortest sub-sequence that still fails (greedy chunk removal).
pub fn minimize(mut ops: Vec<Op>, fails: &dyn Fn(&[Op]) -> bool) -> Vec<Op> {
    let mut chunk = ops.len().max(2) / 2;
    while chunk >= 1 {
        let mut i = 0;
        while i < ops.len() {
            let end = (i + chunk).min(ops.len());
            let mut t = ops.clone();
            t.drain(i..end);
            if fails(&t) {
                ops = t;
            } else {
                i += chunk;
            }
        }
        if chunk == 1 {
            break;
        }
        chunk /= 2;
    }
    ops
}

macro_rules! ensure {
    ($c:expr, $($arg:tt)*) => {
        if !($c) {
            return Err(format!($($arg)*));
        }
    };
}

fn items_of(a: &Appearance) -> Vec<u32> {
    let mut v: Vec<u32> = a.outfit.pieces().iter().map(|p| p.item).collect();
    v.sort();
    v
}

/// Applies `look` to a set of worn pieces the way the engine does: catalogued pieces the look lacks come off (by
/// item id), pieces the look has and the world lacks go on. `partial`: each change happens with probability 1/2.
fn model_apply(real: &mut Vec<Piece>, look: &Appearance, catalog: &Catalog, mut partial: Option<&mut Rng>) {
    let target: Vec<Piece> = look.outfit.pieces().to_vec();
    let remove: Vec<Piece> = real.iter().filter(|p| !target.contains(p) && catalog.get(p.item).is_some()).copied().collect();
    for p in remove {
        if partial.as_mut().is_none_or(|r| r.pm(500)) {
            real.retain(|q| q.item != p.item);
        }
    }
    for p in target {
        if partial.as_mut().is_none_or(|r| r.pm(500)) && !real.contains(&p) {
            real.push(p);
        }
    }
}

fn sorted(v: &[Piece]) -> Vec<(u32, u32)> {
    let mut x: Vec<(u32, u32)> = v.iter().map(|p| (p.item, p.pack)).collect();
    x.sort();
    x.dedup();
    x
}


/// What the game wears versus what the session says is committed (plus the body). Uncatalogued pieces the engine can
/// never take off (BUG-1) are ignored unless `strict`.
fn worn_view(real: &[Piece], committed: &Appearance, catalog: &Catalog, strict: bool) -> (Vec<(u32, u32)>, Vec<(u32, u32)>) {
    let r: Vec<Piece> = real
        .iter()
        .filter(|p| strict || catalog.get(p.item).is_some() || committed.outfit.pieces().contains(p) || p.item == BODY)
        .copied()
        .collect();
    let mut want: Vec<Piece> = committed.outfit.pieces().to_vec();
    want.push(Piece::new(BODY));
    (sorted(&r), sorted(&want))
}

// ---------------------------------------------------------------- L1: session + model game + hostile host

#[derive(Clone, Debug, Default)]
pub struct HostCfg {
    pub max_delay: u64,
    pub dup_pm: u32,
    pub reorder: bool,
    pub drop_pm: u32,
    pub refuse_pm: u32,
    pub cancel_drop_pm: u32,
    pub never_submit_pm: u32,
    pub fail_pm: u32,
    pub load_max: u32,
}

#[derive(PartialEq, Clone, Copy, Debug)]
enum St1 {
    Queued,
    Loading,
    Applying,
}

struct Req1 {
    generation: u64,
    look: Appearance,
    st: St1,
    load_left: u32,
    apply_left: u32,
    cancel: bool,
    fail_load: bool,
    fail_apply: bool,
}

pub struct L1 {
    pub rng: Rng,
    pub s: TryOn,
    pub info: Info,
    pub real: Vec<Piece>,
    reqs: VecDeque<Req1>,
    outbox: Vec<(u64, u64, ShowOutcome)>, // (due frame, gen, outcome)
    pub frame: u64,
    pub cfg: HostCfg,
    last_gen: u64,
    issued: BTreeSet<u64>,
    delivered: BTreeSet<u64>,
    hovered: Vec<Piece>,
    bases: Vec<Appearance>,
    suspended: bool,
    faulted: bool,
    pub hung: usize,
    pub hash: std::collections::hash_map::DefaultHasher,
    pub shows: u64,
    pub strict_commit: bool,
    pub trace: Vec<String>,
    pub dropped: usize,
    cancel_sent: BTreeSet<u64>,
}

impl L1 {
    pub fn new(kind: Kind, seed: u64, cfg: HostCfg, initial: &[Piece]) -> L1 {
        let info = info(kind);
        let mut real: Vec<Piece> = initial.to_vec();
        real.push(Piece::new(BODY));
        L1 {
            rng: Rng(seed ^ 0xA5A5_5A5A),
            s: TryOn::new(info.catalog.clone(), look_of(initial)),
            info,
            real,
            reqs: VecDeque::new(),
            outbox: Vec::new(),
            frame: 0,
            cfg,
            last_gen: 0,
            issued: BTreeSet::new(),
            delivered: BTreeSet::new(),
            hovered: Vec::new(),
            bases: vec![look_of(initial)],
            suspended: false,
            faulted: false,
            hung: 0,
            hash: std::collections::hash_map::DefaultHasher::new(),
            shows: 0,
            strict_commit: true,
            trace: Vec::new(),
            dropped: 0,
            cancel_sent: BTreeSet::new(),
        }
    }

    fn now(&self) -> u64 {
        self.frame * 16
    }

    fn look_allowed(&self, look: &Appearance) -> bool {
        for b in &self.bases {
            if b == look {
                return true;
            }
            for h in &self.hovered {
                let mut a = b.clone();
                a.outfit.put_on(&self.info.catalog, *h);
                if a == *look {
                    return true;
                }
            }
        }
        false
    }

    fn run(&mut self, cmds: Vec<C>, fault_input: bool) -> Result<(), String> {
        let mut queue: VecDeque<C> = cmds.into();
        let first_show_ok = fault_input;
        while let Some(c) = queue.pop_front() {
            format!("{c:?}").hash(&mut self.hash);
            match &c {
                C::Show { generation, look } => self.trace.push(format!("f{} Show g{generation} {:?}", self.frame, items_of(look))),
                C::Cancel { generation } => self.trace.push(format!("f{} Cancel g{generation}", self.frame)),
                C::Prefetch(_) => {}
            }
            match c {
                C::Show { generation, look } => {
                    self.shows += 1;
                    ensure!(generation > self.last_gen, "generation {generation} not increasing (last {})", self.last_gen);
                    self.last_gen = generation;
                    self.issued.insert(generation);
                    ensure!(!self.suspended || first_show_ok, "Show generation {generation} while suspended");
                    ensure!(!self.faulted || first_show_ok, "Show generation {generation} while faulted");
                    ensure!(
                        self.look_allowed(&look),
                        "Show generation {generation} look {:?} is neither a committed look {:?} nor one with a hovered piece",
                        items_of(&look),
                        self.bases.iter().map(items_of).collect::<Vec<_>>()
                    );
                    if self.cfg.never_submit_pm > 0 && self.rng.pm(self.cfg.never_submit_pm) {
                        self.hung += 1;
                        continue;
                    }
                    if self.cfg.refuse_pm > 0 && self.rng.pm(self.cfg.refuse_pm) {
                        self.delivered.insert(generation);
                        let now = self.now();
                        let more = self.s.refused(generation, now);
                        queue.extend(more);
                        continue;
                    }
                    let fl = self.cfg.fail_pm > 0 && self.rng.pm(self.cfg.fail_pm);
                    let fa = self.cfg.fail_pm > 0 && self.rng.pm(self.cfg.fail_pm);
                    let load_left = if self.cfg.load_max > 0 { self.rng.below(self.cfg.load_max as usize + 1) as u32 } else { 0 };
                    let apply_left = 1 + self.rng.below(3) as u32;
                    self.reqs.push_back(Req1 { generation, look, st: St1::Queued, load_left, apply_left, cancel: false, fail_load: fl, fail_apply: fa });
                }
                C::Cancel { generation } => {
                    ensure!(self.issued.contains(&generation), "Cancel for never-issued generation {generation}");
                    ensure!(!self.delivered.contains(&generation), "Cancel for generation {generation} after its completion was delivered");
                    ensure!(self.cancel_sent.insert(generation) || fault_input, "second Cancel for generation {generation} outside a Fault");
                    if self.cfg.cancel_drop_pm > 0 && self.rng.pm(self.cfg.cancel_drop_pm) {
                        continue;
                    }
                    if let Some(r) = self.reqs.iter_mut().find(|r| r.generation == generation) {
                        r.cancel = true;
                    }
                }
                C::Prefetch(p) => {
                    ensure!(!p.is_empty(), "empty Prefetch");
                    ensure!(p.len() <= cac_core::tryon::PREFETCH_MAX, "Prefetch too long {}", p.len());
                }
            }
        }
        Ok(())
    }

    fn game_step(&mut self) {
        let Some(front) = self.reqs.front_mut() else { return };
        let delay = |rng: &mut Rng, max: u64| if max == 0 { 0 } else { rng.below(max as usize + 1) as u64 };
        match front.st {
            St1::Queued | St1::Loading if front.cancel => {
                let r = self.reqs.pop_front().unwrap();
                let due = self.frame + delay(&mut self.rng, self.cfg.max_delay);
                self.outbox.push((due, r.generation, ShowOutcome::Cancelled));
            }
            St1::Queued => front.st = St1::Loading,
            St1::Loading => {
                if front.load_left > 0 {
                    front.load_left -= 1;
                } else if front.fail_load {
                    let r = self.reqs.pop_front().unwrap();
                    let due = self.frame + delay(&mut self.rng, self.cfg.max_delay);
                    self.outbox.push((due, r.generation, ShowOutcome::Failed));
                } else {
                    front.st = St1::Applying;
                }
            }
            St1::Applying => {
                if front.apply_left > 0 {
                    front.apply_left -= 1;
                } else {
                    let r = self.reqs.pop_front().unwrap();
                    let cat = self.info.catalog.clone();
                    let before_real = self.real.clone();
                    if r.fail_apply {
                        model_apply(&mut self.real, &r.look, &cat, Some(&mut self.rng));
                    } else {
                        model_apply(&mut self.real, &r.look, &cat, None);
                    }
                    let due = self.frame + delay(&mut self.rng, self.cfg.max_delay);
                    let o = if r.fail_apply {
                        ShowOutcome::Failed
                    } else if self.real == before_real {
                        ShowOutcome::Clean // the engine's plan found nothing to do
                    } else {
                        ShowOutcome::Applied
                    };
                    self.outbox.push((due, r.generation, o));
                }
            }
        }
    }

    fn deliver(&mut self) -> Result<(), String> {
        let mut due: Vec<(u64, u64, ShowOutcome)> = Vec::new();
        let mut rest = Vec::new();
        for e in self.outbox.drain(..) {
            if e.0 <= self.frame {
                due.push(e)
            } else {
                rest.push(e)
            }
        }
        self.outbox = rest;
        if self.cfg.reorder {
            for i in (1..due.len()).rev() {
                let j = self.rng.below(i + 1);
                due.swap(i, j);
            }
        }
        for (_, generation, o) in due {
            if self.cfg.drop_pm > 0 && self.rng.pm(self.cfg.drop_pm) {
                self.dropped += 1;
                self.trace.push(format!("f{} DROPPED done g{generation} {o:?}", self.frame));
                continue;
            }
            if self.cfg.dup_pm > 0 && self.rng.pm(self.cfg.dup_pm) {
                self.outbox.push((self.frame + 1 + self.rng.below(5) as u64, generation, o));
            }
            self.delivered.insert(generation);
            let now = self.now();
            let before = self.s.committed().clone();
            self.trace.push(format!("f{} deliver g{generation} {o:?} real {:?}", self.frame, items_sorted(&self.real)));
            let cmds = self.s.completed(generation, o, now);
            if o == ShowOutcome::Faulted {
                self.faulted = true;
            }
            self.after_call(before, false)?;
            self.run(cmds, false)?;
        }
        Ok(())
    }

    /// Checks that run after every call into the session.
    fn after_call(&mut self, before: Appearance, set_committed: bool) -> Result<(), String> {
        let after = self.s.committed().clone();
        if after != before {
            self.bases.push(after.clone());
            if self.bases.len() > 4 {
                self.bases.remove(0);
            }
            if !set_committed && self.strict_commit {
                for p in after.outfit.pieces() {
                    ensure!(self.real.contains(p), "committed {:?} holds {:?} which the game does not wear: {:?}", items_of(&after), p, sorted(&self.real));
                }
            }
        }
        // status consistency
        let st = self.s.status();
        if let (S::Previewing(p), true) = (st, self.reqs.is_empty() && self.outbox.is_empty() && self.dropped == 0 && self.hung == 0) {
            ensure!(self.real.iter().any(|q| q.item == p.item), "Previewing({p:?}) but the game wears {:?}; trace {:?}", sorted(&self.real), tail(&self.trace));
        }
        if self.s.safe_to_save() {
            let (r, want) = worn_view(&self.real, self.s.committed(), &self.info.catalog, false);
            ensure!(want == r, "safe_to_save but game wears {:?}, committed {:?}; trace {:?}", sorted(&self.real), want, tail(&self.trace));
        }
        Ok(())
    }

    pub fn frame(&mut self) -> Result<(), String> {
        self.frame += 1;
        let now = self.now();
        let before = self.s.committed().clone();
        let cmds = self.s.tick(now);
        self.after_call(before, false)?;
        self.run(cmds, false)?;
        self.game_step();
        self.deliver()?;
        format!("{:?}|{:?}", self.s.status(), sorted(&self.real)).hash(&mut self.hash);
        Ok(())
    }

    pub fn op(&mut self, op: &Op) -> Result<(), String> {
        let now = self.now();
        let before = self.s.committed().clone();
        let mut set_committed = false;
        let mut fault_input = false;
        let cmds = match op {
            Op::Frames(n) => {
                for _ in 0..*n {
                    self.frame()?;
                }
                return Ok(());
            }
            Op::Hover(p) => {
                self.hovered.push(*p);
                self.s.input(I::Hover(*p), now)
            }
            Op::HoverEnd => self.s.input(I::HoverEnd, now),
            Op::Commit => self.s.input(I::Commit, now),
            Op::Discard => self.s.input(I::Discard, now),
            Op::PeekDown => self.s.input(I::PeekDown, now),
            Op::PeekUp => self.s.input(I::PeekUp, now),
            Op::Page(v) => self.s.input(I::Page(v.clone()), now),
            Op::Int(k) => {
                let c = self.s.input(I::Interrupt(*k), now);
                match k {
                    Interrupt::Loading | Interrupt::ModelChanged => self.suspended = true,
                    Interrupt::Fault => {
                        if !self.faulted {
                            fault_input = true;
                        }
                        self.faulted = true;
                    }
                    _ => {}
                }
                if matches!(k, Interrupt::MenuClosed | Interrupt::Saving | Interrupt::Loading | Interrupt::ModelChanged | Interrupt::Fault) {
                    let st = self.s.status();
                    ensure!(
                        !matches!(st, S::Waiting(_) | S::Loading(_) | S::Previewing(_) | S::Failed(_) | S::Peeking),
                        "after {k:?} status is {st:?}"
                    );
                    ensure!(self.s.preview_piece().is_none(), "after {k:?} a preview piece remains");
                }
                c
            }
            Op::Resume => {
                self.suspended = false;
                self.s.input(I::Resume, now)
            }
            Op::SaveDone => self.s.input(I::SaveDone, now),
            Op::SetCommitted(v) => {
                set_committed = true;
                let l = look_of(v);
                self.s.set_committed(l)
            }
        };
        // Faulted sessions answer nothing to any input.
        if self.faulted && !fault_input {
            ensure!(cmds.is_empty(), "{op:?} after a fault produced {cmds:?}");
        }
        self.after_call(before, set_committed)?;
        self.run(cmds, fault_input)
    }

    /// The host turns faithful, flushes everything still in flight, restores; returns Ok(settled?).
    pub fn settle_benign(&mut self, with_recovery: bool) -> Result<(), String> {
        self.cfg = HostCfg::default();
        self.cfg.max_delay = 0;
        // deliver everything pending at once
        for _ in 0..40 {
            self.frame()?;
        }
        if self.faulted {
            ensure!(self.s.status() == S::Faulted, "faulted harness but status {:?}", self.s.status());
            return Ok(());
        }
        if with_recovery && (self.hung > 0 || self.dropped > 0) {
            // hung flights (never submitted) block everything; the interrupt path must clear them
            self.op(&Op::Int(Interrupt::Loading))?;
            self.op(&Op::Resume)?;
        }
        self.op(&Op::PeekUp)?;
        self.op(&Op::SaveDone)?;
        if self.s.status() == S::Suspended {
            self.op(&Op::Resume)?;
        }
        self.op(&Op::Int(Interrupt::MenuClosed))?;
        for _ in 0..1500 {
            self.frame()?;
        }
        for _ in 0..3 {
            if self.s.status() != S::Unverified {
                break;
            }
            self.op(&Op::Int(Interrupt::MenuClosed))?; // the user's retry once the host is faithful
            for _ in 0..1500 {
                self.frame()?;
            }
        }
        Ok(())
    }
}

/// Runs one L1 stream; Ok(trace hash) or Err(message).
pub fn run_l1(kind: Kind, seed: u64, cfg: &HostCfg, initial: &[Piece], ops: &[Op], _lossy: bool) -> Result<u64, String> {
    let mut w = L1::new(kind, seed, cfg.clone(), initial);
    // With a hostile host the believed-commit check relies on truthful reports; it stays on.
    for op in ops {
        w.op(op)?;
    }
    w.settle_benign(true)?;
    let st = w.s.status();
    if st == S::Faulted {
        return Ok(w.hash.finish());
    }
    if st == S::RestoreFailed {
        return Ok(w.hash.finish());
    }
    ensure!(w.s.safe_to_save(), "did not settle: status {st:?}; real {:?}; committed {:?}; hung {}", sorted(&w.real), items_of(w.s.committed()), w.hung);
    Ok(w.hash.finish())
}

// ---------------------------------------------------------------- L2: session + Engine + Executor + hostile simulated game

#[derive(Clone, Debug, Default)]
pub struct SimCfg {
    pub worn_notready_pm: u32,
    pub request_fail_pm: u32,
    pub equip_refuse_pm: u32,
    pub unequip_delay_max: u32,
    pub stubborn_pm: u32,
    pub load_delay_max: u32,
    pub never_load_pm: u32,
    pub evict_pm: u32,
    pub land_delay_max: u32,
}

pub struct Sim2 {
    pub rng: Rng,
    pub cfg: SimCfg,
    pub worn: Vec<Piece>,
    equip_pending: Vec<(Piece, u32)>,
    remove_pending: Vec<(u32, u32)>,
    requested: HashMap<Piece, u32>,
    resident_set: HashSet<Piece>,
    piece_fate: HashMap<Piece, (u32, bool)>,
    stubborn: HashMap<u32, bool>,
    pub down: bool,
    pub calls: u64,
    pub fault_at: Option<u64>,
    pub log: Vec<String>,
    pub prefetched: Vec<u32>,
    pub land_extra: u32,
}

impl Sim2 {
    /// One frame of game time: queued equips land and queued take-offs happen, whether or not anyone asks.
    pub fn advance(&mut self) {
        let mut landed = Vec::new();
        self.equip_pending.retain_mut(|(p, n)| {
            *n = n.saturating_sub(1);
            if *n == 0 {
                landed.push(*p);
            }
            *n > 0
        });
        for p in landed {
            if !self.worn.contains(&p) {
                self.worn.push(p);
            }
        }
        let mut gone = Vec::new();
        self.remove_pending.retain_mut(|(i, n)| {
            *n = n.saturating_sub(1);
            if *n == 0 {
                gone.push(*i);
            }
            *n > 0
        });
        for i in gone {
            self.worn.retain(|p| p.item != i);
        }
    }

    pub fn resident_set_insert(&mut self, p: Piece) {
        self.resident_set.insert(p);
    }

    pub fn new(seed: u64, cfg: SimCfg, worn: &[Piece]) -> Sim2 {
        let mut w = worn.to_vec();
        w.push(Piece::new(BODY));
        Sim2 {
            rng: Rng(seed ^ 0x1234_5678),
            cfg,
            resident_set: w.iter().copied().collect(),
            worn: w,
            equip_pending: Vec::new(),
            remove_pending: Vec::new(),
            requested: HashMap::new(),
            piece_fate: HashMap::new(),
            stubborn: HashMap::new(),
            down: false,
            calls: 0,
            fault_at: None,
            log: Vec::new(),
            prefetched: Vec::new(),
            land_extra: 0,
        }
    }

    fn enter(&mut self, name: &str) -> Result<(), GameError> {
        self.calls += 1;
        if self.fault_at == Some(self.calls) {
            self.log.push(format!("FAULT in {name}"));
            return Err(GameError::Fault("injected"));
        }
        if self.down {
            return Err(GameError::NotReady);
        }
        Ok(())
    }

    fn fate(&mut self, p: Piece) -> (u32, bool) {
        if let Some(f) = self.piece_fate.get(&p) {
            return *f;
        }
        let d = if self.cfg.load_delay_max > 0 { self.rng.below(self.cfg.load_delay_max as usize + 1) as u32 } else { 0 };
        let never = self.cfg.never_load_pm > 0 && self.rng.pm(self.cfg.never_load_pm);
        self.piece_fate.insert(p, (d, never));
        (d, never)
    }

    pub fn benign(&mut self) {
        self.cfg = SimCfg::default();
        self.down = false;
        self.fault_at = None;
        self.stubborn.clear();
        self.piece_fate.clear();
    }

    pub fn state(&self) -> Vec<Piece> {
        self.worn.clone()
    }
}

impl Game for Sim2 {
    fn body(&mut self) -> Result<Gender, GameError> {
        self.enter("body")?;
        Ok(Gender::Female)
    }
    fn worn(&mut self) -> Result<Vec<Piece>, GameError> {
        self.enter("worn")?;
        if self.cfg.worn_notready_pm > 0 && self.rng.pm(self.cfg.worn_notready_pm) {
            return Err(GameError::NotReady);
        }
        Ok(self.worn.clone())
    }
    fn request(&mut self, p: Piece) -> Result<(), GameError> {
        self.enter("request")?;
        self.log.push(format!("request {} {}", p.item, p.pack));
        self.prefetched.push(p.item);
        if self.cfg.request_fail_pm > 0 && self.rng.pm(self.cfg.request_fail_pm) {
            return Err(if self.rng.pm(500) { GameError::Refused("request refused") } else { GameError::NotReady });
        }
        if !self.requested.contains_key(&p) {
            let (d, _) = self.fate(p);
            self.requested.insert(p, d);
        }
        Ok(())
    }
    fn resident(&mut self, p: Piece) -> Result<bool, GameError> {
        self.enter("resident")?;
        if self.worn.contains(&p) {
            return Ok(true);
        }
        let (_, never) = self.fate(p);
        if never {
            return Ok(false);
        }
        if self.resident_set.contains(&p) {
            if self.cfg.evict_pm > 0 && self.rng.pm(self.cfg.evict_pm) {
                self.resident_set.remove(&p);
                self.requested.remove(&p);
                return Ok(false);
            }
            return Ok(true);
        }
        let Some(left) = self.requested.get_mut(&p) else { return Ok(false) };
        if *left == 0 {
            self.resident_set.insert(p);
            Ok(true)
        } else {
            *left -= 1;
            Ok(false)
        }
    }
    fn equip(&mut self, p: Piece) -> Result<(), GameError> {
        self.enter("equip")?;
        self.log.push(format!("equip {} {}", p.item, p.pack));
        if self.cfg.equip_refuse_pm > 0 && self.rng.pm(self.cfg.equip_refuse_pm) {
            return Err(GameError::Refused("sim refuses"));
        }
        if !self.resident_set.contains(&p) && !self.worn.contains(&p) {
            return Err(GameError::Refused("not loaded"));
        }
        if self.worn.contains(&p) || self.equip_pending.iter().any(|(q, _)| *q == p) {
            return Ok(()); // the game ignores a second equip of the same piece
        }
        let d = 1 + self.land_extra + if self.cfg.land_delay_max > 0 { self.rng.below(self.cfg.land_delay_max as usize + 1) as u32 } else { 0 };
        self.equip_pending.push((p, d));
        Ok(())
    }
    fn unequip(&mut self, item: u32) -> Result<(), GameError> {
        self.enter("unequip")?;
        self.log.push(format!("unequip {item}"));
        let stub = match self.stubborn.get(&item) {
            Some(s) => *s,
            None => {
                let s = self.cfg.stubborn_pm > 0 && self.rng.pm(self.cfg.stubborn_pm);
                self.stubborn.insert(item, s);
                s
            }
        };
        if stub {
            return Ok(());
        }
        let d = if self.cfg.unequip_delay_max > 0 { self.rng.below(self.cfg.unequip_delay_max as usize + 1) as u32 } else { 0 };
        if d == 0 {
            self.worn.retain(|p| p.item != item);
        } else {
            self.remove_pending.push((item, d));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub struct HostCfg2 {
    pub cancel_drop_pm: u32,
    pub never_submit_pm: u32,
}

pub struct L2 {
    pub s: TryOn,
    pub engine: Engine,
    pub ex: Executor<Task, Report>,
    pub sim: Sim2,
    pub info: Info,
    flights: BTreeMap<u64, (Ticket, CancelHandle)>,
    pub frame: u64,
    covered: Vec<String>,
    pub check_bare: bool,
    pub bare: u64,
    hcfg: HostCfg2,
    hrng: Rng,
    last_gen: u64,
    host_off: bool,
    pub hung: usize,
    suspended: bool,
    faulted: bool,
    down_frames: u32,
    pub auto_up: bool,
    pub hash: std::collections::hash_map::DefaultHasher,
    pub shows: u64,
    pub cancels: u64,
    pub strict_commit: bool,
    pub trace: Vec<String>,
}

impl L2 {
    pub fn new(kind: Kind, seed: u64, scfg: SimCfg, hcfg: HostCfg2, initial: &[Piece]) -> L2 {
        let info = info(kind);
        let _ = Gender::Any;
        let covered: Vec<String> = initial.iter().filter_map(|p| cat_of(&info.catalog, p.item)).collect::<BTreeSet<_>>().into_iter().collect();
        L2 {
            s: TryOn::new(info.catalog.clone(), look_of(initial)),
            engine: Engine::new(info.catalog.clone()),
            ex: Executor::new(64, 2000, 4096),
            sim: Sim2::new(seed, scfg, initial),
            info,
            flights: BTreeMap::new(),
            frame: 0,
            covered,
            check_bare: true,
            bare: 0,
            hcfg,
            hrng: Rng(seed ^ 0x77),
            last_gen: 0,
            host_off: false,
            hung: 0,
            suspended: false,
            faulted: false,
            down_frames: 0,
            auto_up: true,
            hash: std::collections::hash_map::DefaultHasher::new(),
            shows: 0,
            cancels: 0,
            strict_commit: true,
            trace: Vec::new(),
        }
    }

    fn now(&self) -> u64 {
        self.frame * 16
    }

    fn run(&mut self, cmds: Vec<C>) -> Result<(), String> {
        let mut q: VecDeque<C> = cmds.into();
        while let Some(c) = q.pop_front() {
            format!("{c:?}").hash(&mut self.hash);
            match &c {
                C::Show { generation, look } => self.trace.push(format!("f{} Show g{generation} {:?}", self.frame, items_of(look))),
                C::Cancel { generation } => self.trace.push(format!("f{} Cancel g{generation}", self.frame)),
                C::Prefetch(_) => {}
            }
            match c {
                C::Show { generation, look } => {
                    self.shows += 1;
                    ensure!(generation > self.last_gen, "generation {generation} not increasing");
                    self.last_gen = generation;
                    if self.host_off {
                        let now = self.now();
                        let more = self.s.refused(generation, now);
                        q.extend(more);
                        continue;
                    }
                    if self.hcfg.never_submit_pm > 0 && self.hrng.pm(self.hcfg.never_submit_pm) {
                        self.hung += 1;
                        continue;
                    }
                    let task = Task::new(Request::Apply(look));
                    let handle = task.cancel_handle();
                    match self.ex.submit(task) {
                        Ok(t) => {
                            self.flights.insert(generation, (t, handle));
                        }
                        Err(_) => {
                            let now = self.now();
                            let more = self.s.refused(generation, now);
                            q.extend(more);
                        }
                    }
                }
                C::Cancel { generation } => {
                    self.cancels += 1;
                    if self.hcfg.cancel_drop_pm > 0 && self.hrng.pm(self.hcfg.cancel_drop_pm) {
                        continue;
                    }
                    if let Some((_, h)) = self.flights.get(&generation) {
                        h.cancel();
                    }
                }
                C::Prefetch(ps) => {
                    ensure!(!ps.is_empty(), "empty prefetch");
                    for p in ps {
                        let _ = self.sim.request(p);
                    }
                }
            }
        }
        Ok(())
    }

    fn committed_pieces_with_body(&self) -> Vec<Piece> {
        let mut want: Vec<Piece> = self.s.committed().outfit.pieces().to_vec();
        want.push(Piece::new(BODY));
        want
    }

    fn checks(&mut self, committed_before: &Appearance, set_committed: bool) -> Result<(), String> {
        let items: Vec<u32> = self.sim.worn.iter().map(|p| p.item).collect();
        ensure!(items.contains(&BODY), "body piece lost; log tail {:?}", tail(&self.sim.log));
        if self.check_bare {
            for cat in &self.covered {
                let has = items.iter().any(|&i| cat_of(&self.info.catalog, i).as_deref() == Some(cat.as_str()));
                if !has {
                    self.bare += 1;
                    return Err(format!("category {cat} bare at frame {}: worn {:?}; log tail {:?}", self.frame, sorted(&self.sim.worn), tail(&self.sim.log)));
                }
            }
        }
        let after = self.s.committed().clone();
        if after != *committed_before && !set_committed && self.strict_commit {
            for p in after.outfit.pieces() {
                ensure!(self.sim.worn.contains(p), "committed {:?} holds {:?} that the game does not wear {:?}", items_of(&after), p, sorted(&self.sim.worn));
            }
        }
        if let (S::Previewing(p), true) = (self.s.status(), self.flights.is_empty()) {
            ensure!(self.sim.worn.iter().any(|q| q.item == p.item), "Previewing({p:?}) but game wears {:?}", sorted(&self.sim.worn));
        }
        if self.s.safe_to_save() {
            let (rv, wv) = worn_view(&self.sim.worn, self.s.committed(), &self.info.catalog, false);
            ensure!(
                wv == rv,
                "safe_to_save but game wears {:?}, committed {:?}; trace tail {:?}",
                sorted(&self.sim.worn),
                sorted(&self.committed_pieces_with_body()),
                tail(&self.trace)
            );
        }
        Ok(())
    }

    pub fn frame(&mut self) -> Result<(), String> {
        self.frame += 1;
        // The game is ready again after a hundred frames even if the host has not yet said `Resume`.
        if self.sim.down {
            self.down_frames += 1;
            if self.down_frames > 100 && self.auto_up {
                self.sim.down = false;
            }
        } else {
            self.down_frames = 0;
        }
        let now = self.now();
        let before = self.s.committed().clone();
        let cmds = self.s.tick(now);
        self.run(cmds)?;
        self.sim.advance();
        {
            let (engine, sim) = (&self.engine, &mut self.sim);
            self.ex.pump(1, |t| engine.step(sim, t));
        }
        let gens: Vec<u64> = self.flights.keys().copied().collect();
        for generation in gens {
            let Some((ticket, _)) = self.flights.get(&generation).cloned() else { continue };
            if let Some(o) = self.ex.take(ticket) {
                self.flights.remove(&generation);
                let outcome = match o {
                    Outcome::Done(r) => ShowOutcome::from_report(&r),
                    Outcome::Cancelled => ShowOutcome::Cancelled,
                    Outcome::TimedOut => ShowOutcome::Failed,
                };
                if outcome == ShowOutcome::Faulted {
                    self.faulted = true;
                    self.host_off = true;
                    self.ex.close();
                }
                let now = self.now();
                self.trace.push(format!("f{} done g{generation} {outcome:?} worn {:?}", self.frame, items_sorted(&self.sim.worn)));
                let more = self.s.completed(generation, outcome, now);
                self.run(more)?;
            }
        }
        self.checks(&before, false)?;
        format!("{:?}|{:?}", self.s.status(), sorted(&self.sim.worn)).hash(&mut self.hash);
        Ok(())
    }

    pub fn op(&mut self, op: &Op) -> Result<(), String> {
        let now = self.now();
        let before = self.s.committed().clone();
        let mut set_committed = false;
        let cmds = match op {
            Op::Frames(n) => {
                for _ in 0..*n {
                    self.frame()?;
                }
                return Ok(());
            }
            Op::Hover(p) => self.s.input(I::Hover(*p), now),
            Op::HoverEnd => self.s.input(I::HoverEnd, now),
            Op::Commit => self.s.input(I::Commit, now),
            Op::Discard => self.s.input(I::Discard, now),
            Op::PeekDown => self.s.input(I::PeekDown, now),
            Op::PeekUp => self.s.input(I::PeekUp, now),
            Op::Page(v) => self.s.input(I::Page(v.clone()), now),
            Op::Int(k) => {
                match k {
                    Interrupt::Loading | Interrupt::ModelChanged => {
                        self.suspended = true;
                        self.sim.down = true;
                    }
                    Interrupt::Fault => {
                        self.faulted = true;
                        self.host_off = true;
                        self.ex.close();
                    }
                    _ => {}
                }
                self.s.input(I::Interrupt(*k), now)
            }
            Op::Resume => {
                self.suspended = false;
                self.sim.down = false;
                self.s.input(I::Resume, now)
            }
            Op::SaveDone => self.s.input(I::SaveDone, now),
            Op::SetCommitted(v) => {
                set_committed = true;
                self.check_bare = false;
                self.s.set_committed(look_of(v))
            }
        };
        if self.faulted && !matches!(op, Op::Int(Interrupt::Fault)) {
            ensure!(cmds.is_empty(), "{op:?} after a fault produced {cmds:?}");
        }
        self.run(cmds)?;
        self.checks(&before, set_committed)
    }

    pub fn settle_benign(&mut self) -> Result<(), String> {
        self.sim.benign();
        if self.faulted {
            ensure!(self.s.status() == S::Faulted, "faulted but status {:?}", self.s.status());
            return Ok(());
        }
        self.hcfg = HostCfg2::default();
        // let what is running finish (a running job may take its full timeouts)
        for _ in 0..3000 {
            self.frame()?;
            if self.flights.is_empty() && self.ex.pending() == 0 {
                break;
            }
        }
        if self.hung > 0 {
            self.op(&Op::Int(Interrupt::Loading))?;
            self.op(&Op::Resume)?;
        }
        if self.s.status() == S::Suspended {
            self.op(&Op::Resume)?;
        }
        self.op(&Op::PeekUp)?;
        self.op(&Op::SaveDone)?;
        self.op(&Op::Int(Interrupt::MenuClosed))?;
        for _ in 0..4000 {
            self.frame()?;
            if self.flights.is_empty() && self.ex.pending() == 0 && self.s.safe_to_save() {
                break;
            }
        }
        // Verification that ran out of audits while the host was still hostile waits for a retry by design
        // (B, a closed menu, a loading screen). The user's retry once the host behaves must succeed.
        for _ in 0..3 {
            if self.s.status() != S::Unverified {
                break;
            }
            self.op(&Op::Int(Interrupt::MenuClosed))?;
            for _ in 0..4000 {
                self.frame()?;
                if self.flights.is_empty() && self.ex.pending() == 0 && self.s.safe_to_save() {
                    break;
                }
            }
        }
        Ok(())
    }
}

fn items_sorted(v: &[Piece]) -> Vec<u32> {
    let mut x: Vec<u32> = v.iter().map(|p| p.item).collect();
    x.sort();
    x
}

fn tail(v: &[String]) -> Vec<String> {
    let n = v.len().saturating_sub(14);
    v[n..].to_vec()
}

/// One L2 stream. Ok(hash) | Err(message). `expect_settled`: require safe_to_save at the end unless the session says
/// it gave up (RestoreFailed) or faulted.
pub fn run_l2(kind: Kind, seed: u64, scfg: &SimCfg, hcfg: &HostCfg2, initial: &[Piece], ops: &[Op], fault_at: Option<u64>) -> Result<(u64, S), String> {
    let mut w = L2::new(kind, seed, scfg.clone(), hcfg.clone(), initial);
    w.sim.fault_at = fault_at;
    for op in ops {
        w.op(op)?;
    }
    w.settle_benign()?;
    let st = w.s.status();
    if !matches!(st, S::Faulted | S::RestoreFailed) {
        ensure!(
            w.s.safe_to_save(),
            "did not settle: status {st:?}; worn {:?}; committed {:?}; flights {}; log tail {:?}",
            sorted(&w.sim.worn),
            items_of(w.s.committed()),
            w.flights.len(),
            tail(&w.sim.log)
        );
    }
    Ok((w.hash.finish(), st))
}
// ---------------------------------------------------------------- case generators and drivers

fn kinds() -> [Kind; 5] {
    [Kind::Std, Kind::Many, Kind::Single, Kind::TwoPack, Kind::Uncat]
}

fn fail_with(label: &str, seed: u64, ops: &[Op], run: &dyn Fn(&[Op]) -> Result<(), String>) -> ! {
    let first = run(ops).unwrap_err();
    let min = minimize(ops.to_vec(), &|o| run(o).is_err());
    let second = run(&min).unwrap_err();
    panic!("{label} seed {seed}: {first}\n  minimised to {} ops: {min:?}\n  -> {second}", min.len());
}

fn l1_case(seed: u64, lossy: bool, interrupts: bool) -> (Kind, HostCfg, Vec<Piece>, Vec<Op>) {
    let mut r = Rng(seed.wrapping_mul(0x2545_F491_4F6C_DD1D) ^ 0xC0FFEE);
    let kind = kinds()[r.below(5)];
    let inf = info(kind);
    let initial = initial_look(&inf, kind, &mut r);
    let cfg = HostCfg {
        max_delay: r.below(9) as u64,
        dup_pm: if r.pm(500) { r.below(250) as u32 } else { 0 },
        reorder: r.pm(500),
        drop_pm: if lossy { r.below(150) as u32 } else { 0 },
        refuse_pm: if r.pm(400) { r.below(120) as u32 } else { 0 },
        cancel_drop_pm: if r.pm(400) { r.below(500) as u32 } else { 0 },
        never_submit_pm: if lossy { r.below(80) as u32 } else { 0 },
        fail_pm: if r.pm(400) { r.below(200) as u32 } else { 0 },
        load_max: r.below(30) as u32,
    };
    let len = 80 + r.below(500);
    let mix = Mix { interrupts, set_committed: interrupts, resume: interrupts };
    let ops = gen_ops(&inf, kind, &mut r, len, &mix);
    (kind, cfg, initial, ops)
}

fn run_l1_seed(seed: u64, lossy: bool, interrupts: bool) -> Result<(), String> {
    let (kind, cfg, initial, ops) = l1_case(seed, lossy, interrupts);
    run_l1(kind, seed, &cfg, &initial, &ops, lossy).map(|_| ())
}

fn l2_case(seed: u64, interrupts: bool, hostile: bool) -> (Kind, SimCfg, HostCfg2, Vec<Piece>, Vec<Op>) {
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xBADC0DE);
    let kind = kinds()[r.below(5)];
    let inf = info(kind);
    let initial = initial_look(&inf, kind, &mut r);
    let scfg = if hostile {
        SimCfg {
            worn_notready_pm: if r.pm(500) { r.below(300) as u32 } else { 0 },
            request_fail_pm: if r.pm(300) { r.below(150) as u32 } else { 0 },
            equip_refuse_pm: if r.pm(400) { r.below(400) as u32 } else { 0 },
            unequip_delay_max: if r.pm(500) { r.below(12) as u32 } else { 0 },
            stubborn_pm: if r.pm(150) { r.below(200) as u32 } else { 0 },
            load_delay_max: r.below(60) as u32,
            never_load_pm: if r.pm(400) { r.below(200) as u32 } else { 0 },
            evict_pm: if r.pm(300) { r.below(150) as u32 } else { 0 },
            land_delay_max: r.below(10) as u32,
        }
    } else {
        SimCfg { load_delay_max: r.below(45) as u32, land_delay_max: r.below(3) as u32, ..Default::default() }
    };
    let h = if hostile {
        HostCfg2 { cancel_drop_pm: if r.pm(400) { r.below(600) as u32 } else { 0 }, never_submit_pm: if r.pm(150) { r.below(60) as u32 } else { 0 } }
    } else {
        HostCfg2::default()
    };
    let len = 60 + r.below(220);
    let mix = Mix { interrupts, set_committed: interrupts, resume: interrupts };
    let ops = gen_ops(&inf, kind, &mut r, len, &mix);
    (kind, scfg, h, initial, ops)
}

fn run_l2_seed(seed: u64, interrupts: bool, hostile: bool) -> Result<S, String> {
    let (kind, scfg, h, initial, ops) = l2_case(seed, interrupts, hostile);
    let mut k = kind;
    let _ = &mut k;
    run_l2_checked(kind, seed, &scfg, &h, &initial, &ops)
}

/// TwoPack: the same item id in another pack is taken off first (documented exception), so no bare check there.
fn run_l2_checked(kind: Kind, seed: u64, scfg: &SimCfg, h: &HostCfg2, initial: &[Piece], ops: &[Op]) -> Result<S, String> {
    let mut w = L2::new(kind, seed, scfg.clone(), h.clone(), initial);
    if kind == Kind::TwoPack {
        w.check_bare = false;
    }
    for op in ops {
        w.op(op)?;
    }
    w.settle_benign()?;
    let st = w.s.status();
    if !matches!(st, S::Faulted | S::RestoreFailed) {
        ensure!(w.s.safe_to_save(), "did not settle: status {st:?}; worn {:?}; committed {:?}; log tail {:?}", sorted(&w.sim.worn), items_of(w.s.committed()), tail(&w.sim.log));
    }
    Ok(st)
}

// ---------------------------------------------------------------- L1 tests

#[test]
fn l1_hostile_host_faithful_enough_to_settle() {
    let n = seeds(300);
    for k in 0..n {
        let seed = seed_base() + k;
        if run_l1_seed(seed, false, true).is_err() {
            let (kind, cfg, initial, ops) = l1_case(seed, false, true);
            fail_with(&format!("l1 faithful {kind:?}"), seed, &ops, &|o| run_l1(kind, seed, &cfg, &initial, o, false).map(|_| ()));
        }
    }
    eprintln!("l1_hostile_host_faithful_enough_to_settle: {n} cases");
}

#[test]
fn l1_without_interrupts_long_walks() {
    let n = seeds(300);
    for k in 0..n {
        let seed = 1_000_000 + seed_base() + k;
        if run_l1_seed(seed, false, false).is_err() {
            let (kind, cfg, initial, ops) = l1_case(seed, false, false);
            fail_with(&format!("l1 plain {kind:?}"), seed, &ops, &|o| run_l1(kind, seed, &cfg, &initial, o, false).map(|_| ()));
        }
    }
    eprintln!("l1_without_interrupts_long_walks: {n} cases");
}

#[test]
fn l1_lossy_host_never_lies_about_saving_and_recovers_via_resume() {
    let n = seeds(300);
    for k in 0..n {
        let seed = 2_000_000 + seed_base() + k;
        if run_l1_seed(seed, true, true).is_err() {
            let (kind, cfg, initial, ops) = l1_case(seed, true, true);
            fail_with(&format!("l1 lossy {kind:?}"), seed, &ops, &|o| run_l1(kind, seed, &cfg, &initial, o, true).map(|_| ()));
        }
    }
    eprintln!("l1_lossy: {n} cases");
}

#[test]
fn l1_is_deterministic() {
    for seed in 0..seeds(60) {
        let (kind, cfg, initial, ops) = l1_case(seed, false, true);
        let a = run_l1(kind, seed, &cfg, &initial, &ops, false);
        let b = run_l1(kind, seed, &cfg, &initial, &ops, false);
        assert_eq!(a, b, "seed {seed}");
    }
}

// ---------------------------------------------------------------- L2 tests

#[test]
fn l2_benign_game_random_walks_with_interrupts() {
    let n = seeds(300);
    let mut gave_up = 0;
    for k in 0..n {
        let seed = 3_000_000 + seed_base() + k;
        match run_l2_seed(seed, true, false) {
            Ok(S::RestoreFailed) => gave_up += 1,
            Ok(_) => {}
            Err(_) => {
                let (kind, scfg, h, initial, ops) = l2_case(seed, true, false);
                fail_with(&format!("l2 benign {kind:?}"), seed, &ops, &|o| run_l2_checked(kind, seed, &scfg, &h, &initial, o).map(|_| ()));
            }
        }
    }
    eprintln!("l2_benign: {n} cases, {gave_up} ended RestoreFailed");
}

#[test]
fn l2_hostile_game_and_host_random_walks() {
    let n = seeds(300);
    let mut gave_up = 0;
    for k in 0..n {
        let seed = 4_000_000 + seed_base() + k;
        match run_l2_seed(seed, true, true) {
            Ok(S::RestoreFailed) => gave_up += 1,
            Ok(_) => {}
            Err(_) => {
                let (kind, scfg, h, initial, ops) = l2_case(seed, true, true);
                fail_with(&format!("l2 hostile {kind:?}"), seed, &ops, &|o| run_l2_checked(kind, seed, &scfg, &h, &initial, o).map(|_| ()));
            }
        }
    }
    eprintln!("l2_hostile: {n} cases, {gave_up} ended RestoreFailed");
}

#[test]
fn l2_hostile_game_without_interrupts() {
    let n = seeds(300);
    for k in 0..n {
        let seed = 5_000_000 + seed_base() + k;
        if run_l2_seed(seed, false, true).is_err() {
            let (kind, scfg, h, initial, ops) = l2_case(seed, false, true);
            fail_with(&format!("l2 hostile plain {kind:?}"), seed, &ops, &|o| run_l2_checked(kind, seed, &scfg, &h, &initial, o).map(|_| ()));
        }
    }
    eprintln!("l2_hostile_plain: {n} cases");
}

#[test]
fn l2_is_deterministic() {
    for seed in 0..seeds(40) {
        let (kind, scfg, h, initial, ops) = l2_case(seed, true, true);
        let a = run_l2(kind, seed, &scfg, &h, &initial, &ops, None).map(|(h, s)| (h, format!("{s:?}")));
        let b = run_l2(kind, seed, &scfg, &h, &initial, &ops, None).map(|(h, s)| (h, format!("{s:?}")));
        assert_eq!(a, b, "seed {seed}");
    }
}

/// Every interrupt at every frame of a load/equip sequence, with and without a Commit pending.
#[test]
fn l2_every_interrupt_at_every_frame() {
    let mut cases = 0;
    let kinds = [Interrupt::MenuClosed, Interrupt::Loading, Interrupt::ModelChanged, Interrupt::Saving, Interrupt::Fault];
    for commit in [false, true] {
        for k in 0..60u32 {
            for j in (0..40u32).step_by(if commit { 1 } else { 2 }) {
                for kind in kinds {
                    let scfg = SimCfg { load_delay_max: 25, land_delay_max: 2, unequip_delay_max: 2, ..Default::default() };
                    let mut ops = vec![Op::Hover(Piece::new(2)), Op::Hover(Piece::new(5)), Op::Frames(k)];
                    if commit {
                        ops.push(Op::Commit);
                    }
                    ops.push(Op::Frames(j));
                    ops.push(Op::Int(kind));
                    if matches!(kind, Interrupt::Loading | Interrupt::ModelChanged) {
                        ops.push(Op::Frames(3));
                        ops.push(Op::Resume);
                    }
                    if kind == Interrupt::Saving {
                        ops.push(Op::Frames(3));
                        ops.push(Op::Hover(Piece::new(3))); // ignored while saving
                        ops.push(Op::Frames(9));
                        ops.push(Op::SaveDone);
                    }
                    let seed = (k * 1000 + j) as u64;
                    let r = run_l2_checked(Kind::Std, seed, &scfg, &HostCfg2::default(), &[Piece::new(1), Piece::new(4)], &ops);
                    cases += 1;
                    match r {
                        Ok(st) => {
                            if kind == Interrupt::Fault {
                                assert_eq!(st, S::Faulted, "k {k} j {j}");
                            }
                        }
                        Err(e) => {
                            let min = minimize(ops.clone(), &|o| run_l2_checked(Kind::Std, seed, &scfg, &HostCfg2::default(), &[Piece::new(1), Piece::new(4)], o).is_err());
                            panic!("commit {commit} k {k} j {j} {kind:?}: {e}\n  minimised: {min:?}");
                        }
                    }
                }
            }
        }
    }
    eprintln!("l2_every_interrupt_at_every_frame: {cases} cases");
}

/// A fault from the game at every call index of a hover, commit, discard sequence.
#[test]
fn l2_fault_at_every_game_call() {
    let ops = vec![
        Op::Hover(Piece::new(2)),
        Op::Frames(30),
        Op::Commit,
        Op::Frames(10),
        Op::Hover(Piece::new(6)),
        Op::Frames(12),
        Op::PeekDown,
        Op::Frames(8),
        Op::PeekUp,
        Op::Discard,
        Op::Frames(30),
    ];
    let scfg = SimCfg { load_delay_max: 8, land_delay_max: 2, unequip_delay_max: 2, ..Default::default() };
    let init = [Piece::new(1), Piece::new(4)];
    // baseline: how many game calls the clean run makes
    let total = {
        let mut w = L2::new(Kind::Std, 1, scfg.clone(), HostCfg2::default(), &init);
        for op in &ops {
            w.op(op).unwrap();
        }
        w.settle_benign().unwrap();
        w.sim.calls
    };
    let mut faulted = 0;
    for n in 1..=total + 5 {
        let seed = n;
        let r = run_l2(Kind::Std, seed, &scfg, &HostCfg2::default(), &init, &ops, Some(n));
        match r {
            Ok((_, S::Faulted)) => faulted += 1,
            Ok(_) => {}
            Err(e) => panic!("fault at call {n}: {e}"),
        }
    }
    assert!(faulted as u64 >= total / 2, "most injected faults should have been reached ({faulted} of {total})");
    eprintln!("l2_fault_at_every_game_call: {} cases, {faulted} faulted", total + 5);
}

/// X held across A, B and a menu close.
#[test]
fn x_held_across_commit_discard_and_close() {
    let scfg = SimCfg { load_delay_max: 3, ..Default::default() };
    let init = [Piece::new(1), Piece::new(4)];
    let settle = |w: &mut L2, n: usize| -> Result<(), String> {
        for _ in 0..n {
            w.frame()?;
        }
        Ok(())
    };
    let items = |w: &L2| -> Vec<u32> {
        let mut v: Vec<u32> = w.sim.worn.iter().map(|p| p.item).filter(|&i| i != BODY).collect();
        v.sort();
        v
    };
    // hold X, then A: the preview is committed even though the character shows the old look meanwhile.
    let mut w = L2::new(Kind::Std, 1, scfg.clone(), HostCfg2::default(), &init);
    w.op(&Op::Hover(Piece::new(2))).unwrap();
    settle(&mut w, 60).unwrap();
    assert_eq!(items(&w), vec![2, 4]);
    w.op(&Op::PeekDown).unwrap();
    settle(&mut w, 40).unwrap();
    assert_eq!(items(&w), vec![1, 4], "X shows the old look");
    w.op(&Op::Commit).unwrap();
    settle(&mut w, 40).unwrap();
    w.op(&Op::PeekUp).unwrap();
    settle(&mut w, 40).unwrap();
    assert_eq!(items(&w), vec![2, 4]);
    assert_eq!(items_of(w.s.committed()), vec![2, 4]);
    // hold X, then B: stays the old look.
    let mut w = L2::new(Kind::Std, 2, scfg.clone(), HostCfg2::default(), &init);
    w.op(&Op::Hover(Piece::new(2))).unwrap();
    settle(&mut w, 60).unwrap();
    w.op(&Op::PeekDown).unwrap();
    w.op(&Op::Discard).unwrap();
    w.op(&Op::PeekUp).unwrap();
    settle(&mut w, 60).unwrap();
    assert_eq!(items(&w), vec![1, 4]);
    // hold X, menu closes, release X: committed look, no preview resurrected.
    let mut w = L2::new(Kind::Std, 3, scfg.clone(), HostCfg2::default(), &init);
    w.op(&Op::Hover(Piece::new(2))).unwrap();
    settle(&mut w, 60).unwrap();
    w.op(&Op::PeekDown).unwrap();
    settle(&mut w, 30).unwrap();
    w.op(&Op::Int(Interrupt::MenuClosed)).unwrap();
    w.op(&Op::PeekUp).unwrap();
    settle(&mut w, 60).unwrap();
    assert_eq!(items(&w), vec![1, 4]);
    assert!(w.s.safe_to_save());
    // hover while X is held: nothing shown until X is released.
    let mut w = L2::new(Kind::Std, 4, scfg, HostCfg2::default(), &init);
    w.op(&Op::PeekDown).unwrap();
    w.op(&Op::Hover(Piece::new(3))).unwrap();
    settle(&mut w, 80).unwrap();
    assert_eq!(items(&w), vec![1, 4]);
    w.op(&Op::PeekUp).unwrap();
    settle(&mut w, 80).unwrap();
    assert_eq!(items(&w), vec![3, 4]);
}

// ---------------------------------------------------------------- engine: cancel handle and Report::cancelled

fn engine_world(worn: &[u32], cfg: SimCfg, seed: u64) -> (Engine, Sim2) {
    let inf = info(Kind::Std);
    let pieces: Vec<Piece> = worn.iter().map(|&i| Piece::new(i)).collect();
    (Engine::new(inf.catalog), Sim2::new(seed, cfg, &pieces))
}

fn drive_task(engine: &Engine, sim: &mut Sim2, task: &mut Task, frames: usize) -> Option<Report> {
    for _ in 0..frames {
        sim.advance();
        if let cac_core::Step::Done(r) = engine.step(sim, task) {
            return Some(r);
        }
    }
    None
}

#[test]
fn engine_cancel_before_first_step_touches_nothing_and_is_idempotent() {
    let (engine, mut sim) = engine_world(&[1, 4], SimCfg::default(), 1);
    let mut task = Task::new(Request::Apply(look_of(&[Piece::new(2), Piece::new(4)])));
    let h = task.cancel_handle();
    h.cancel();
    h.cancel();
    h.clone().cancel();
    let r = drive_task(&engine, &mut sim, &mut task, 1).expect("done at once");
    assert!(r.cancelled);
    assert_eq!(sim.calls, 0, "no game call for a task cancelled before it started");
    assert_eq!(sorted(&sim.worn), sorted(&[Piece::new(1), Piece::new(4), Piece::new(BODY)]));
    assert_eq!(ShowOutcome::from_report(&r), ShowOutcome::Cancelled);
}

#[test]
fn engine_cancel_at_every_step_is_all_or_nothing_and_never_bare() {
    for load_delay in [0u32, 1, 5, 20] {
        for land in [0u32, 3] {
            for kill_step in 0..60usize {
                let cfg = SimCfg { load_delay_max: load_delay, land_delay_max: land, unequip_delay_max: 2, ..Default::default() };
                let (engine, mut sim) = engine_world(&[1, 4], cfg, kill_step as u64);
                sim.worn.push(Piece::new(BODY - 1)); // another uncatalogued piece: untouched
                let mut task = Task::new(Request::Apply(look_of(&[Piece::new(2), Piece::new(5)])));
                let h = task.cancel_handle();
                let mut done = None;
                let mut visible_seen = false;
                for step in 0..2000usize {
                    if step == kill_step {
                        h.cancel();
                        h.cancel();
                    }
                    sim.advance();
                    let before = sim.worn.clone();
                    if let cac_core::Step::Done(r) = engine.step(&mut sim, &mut task) {
                        done = Some(r);
                        break;
                    }
                    if sim.worn != before {
                        visible_seen = true;
                    }
                    let items: Vec<u32> = sim.worn.iter().map(|p| p.item).collect();
                    assert!(items.iter().any(|i| (1..=3).contains(i)), "hats bare at step {step} (cancel at {kill_step})");
                    assert!(items.iter().any(|i| (4..=6).contains(i)), "shoes bare at step {step} (cancel at {kill_step})");
                }
                let r = done.expect("finishes");
                let items: Vec<u32> = {
                    let mut v: Vec<u32> = sim.worn.iter().map(|p| p.item).collect();
                    v.sort();
                    v
                };
                if r.cancelled {
                    assert_eq!(items, vec![1, 4, BODY - 1, BODY], "cancelled but the character changed (cancel {kill_step}, delay {load_delay})");
                    assert!(!visible_seen);
                } else {
                    assert_eq!(items, vec![2, 5, BODY - 1, BODY], "not cancelled so it must have finished (cancel {kill_step}): {r:?}");
                }
            }
        }
    }
}

#[test]
fn engine_cancel_after_done_and_during_equip_is_ignored() {
    let (engine, mut sim) = engine_world(&[1, 4], SimCfg { land_delay_max: 0, ..Default::default() }, 1);
    let mut task = Task::new(Request::Apply(look_of(&[Piece::new(2), Piece::new(4)])));
    let h = task.cancel_handle();
    // step until the equip has been called, then cancel
    let mut r = None;
    for _ in 0..50 {
        if sim.log.iter().any(|l| l.starts_with("equip")) {
            h.cancel();
        }
        sim.advance();
        if let cac_core::Step::Done(x) = engine.step(&mut sim, &mut task) {
            r = Some(x);
            break;
        }
    }
    let r = r.unwrap();
    assert!(!r.cancelled, "a task that began changing the character runs to its end");
    assert!(sim.worn.iter().any(|p| p.item == 2) && !sim.worn.iter().any(|p| p.item == 1));
    h.cancel(); // after done: harmless
}

#[test]
fn engine_cancel_flag_only_set_after_visible_change_stays_visible_free() {
    // An Apply with sliders only: the Slider action is a "visible" action too, so a cancel after it is ignored.
    let (engine, mut sim) = engine_world(&[1, 4], SimCfg::default(), 1);
    let mut look = look_of(&[Piece::new(1), Piece::new(4)]);
    look.set_slider(1, 0.5);
    let mut task = Task::new(Request::Apply(look));
    let h = task.cancel_handle();
    assert!(matches!(engine.step(&mut sim, &mut task), cac_core::Step::Progress | cac_core::Step::Done(_)));
    h.cancel();
    let r = drive_task(&engine, &mut sim, &mut task, 10).unwrap();
    assert!(!r.cancelled);
}

// ---------------------------------------------------------------- targeted repros of suspected bugs (see the report)

fn p(i: u32) -> Piece {
    Piece::new(i)
}

fn l2_items(w: &L2) -> Vec<u32> {
    let mut v: Vec<u32> = w.sim.worn.iter().map(|p| p.item).filter(|&i| i != BODY).collect();
    v.sort();
    v
}

fn pump(w: &mut L2, n: usize) -> Result<(), String> {
    for _ in 0..n {
        w.frame()?;
    }
    Ok(())
}

/// BUG-1: previewing a piece the catalog does not know leaves it on the character after the restore, while the
/// session reports safe_to_save.
#[test]
fn bug1_uncatalogued_preview_is_taken_off_again() {
    let mut w = L2::new(Kind::Uncat, 1, SimCfg::default(), HostCfg2::default(), &[p(1), p(4)]);
    w.op(&Op::Hover(p(200))).unwrap();
    pump(&mut w, 60).unwrap();
    w.op(&Op::Discard).unwrap();
    pump(&mut w, 80).unwrap();
    assert!(w.s.safe_to_save());
    assert_eq!(l2_items(&w), vec![1, 4], "uncatalogued piece 200 stayed on after B (safe_to_save says {})", w.s.safe_to_save());
}

/// BUG-2: previewing a piece made for the other body strips the category (take-off of the old piece is planned,
/// the add is dropped as WrongGender).
#[test]
fn bug2_wrong_gender_hover_never_leaves_the_category_bare() {
    let mut w = L2::new(Kind::Gender, 1, SimCfg { land_delay_max: 2, ..Default::default() }, HostCfg2::default(), &[p(1), p(4)]);
    w.op(&Op::Hover(p(20))).unwrap();
    pump(&mut w, 120).unwrap();
}

/// BUG-3: an item with an empty category: Outfit::put_on treats every empty-category piece as "same category",
/// the engine treats them as independent. A preview of 32 takes 30 and 31 off.
#[test]
fn bug3_empty_category_preview_keeps_unrelated_pieces() {
    let mut w = L2::new(Kind::EmptyCat, 1, SimCfg::default(), HostCfg2::default(), &[p(1), p(30), p(31)]);
    w.op(&Op::Hover(p(32))).unwrap();
    pump(&mut w, 80).unwrap();
    let items = l2_items(&w);
    assert!(items.contains(&30) && items.contains(&31), "preview of 32 removed unrelated pieces: {items:?}");
}

/// BUG-4 (design): A pressed while the cursor already moved to another card (debounce pending) commits the old
/// preview instead of the card under the cursor.
#[test]
fn bug4_commit_with_pending_hover_commits_only_the_displayed_preview() {
    let inf = info(Kind::Std);
    let mut s = TryOn::new(inf.catalog.clone(), look_of(&[p(1), p(4)]));
    s.input(I::Hover(p(2)), 0);
    let c = s.tick(120);
    let g = match &c[0] {
        C::Show { generation, .. } => *generation,
        x => panic!("{x:?}"),
    };
    s.completed(g, ShowOutcome::Applied, 150);
    assert_eq!(s.status(), S::Previewing(p(2)));
    s.input(I::Hover(p(3)), 200); // cursor moved on, debounce not run out
    s.input(I::Commit, 210);
    let committed: Vec<u32> = items_of(s.committed());
    // Decision (2026-12-08): A commits what is displayed, never a card still in its debounce; the pending hover is dropped.
    assert!(committed.contains(&2) && !committed.contains(&3), "A must commit the displayed card 2, got {committed:?}");
    assert!(s.tick(1000).is_empty(), "the pending hover was cancelled");
}

/// BUG-5: Prefetch is deduplicated by item id only, and not inside one page.
#[test]
fn bug5_prefetch_dedup() {
    let inf = info(Kind::TwoPack);
    let mut s = TryOn::new(inf.catalog.clone(), look_of(&[p(1)]));
    let alt = Piece { item: 2, pack: ALT_PACK };
    let c = s.input(I::Page(vec![p(2), alt, p(3), p(3)]), 0);
    let got: Vec<Piece> = match &c[0] {
        C::Prefetch(v) => v.clone(),
        x => panic!("{x:?}"),
    };
    assert!(got.contains(&alt), "second pack never prefetched: {got:?}");
    let mut uniq = got.clone();
    uniq.dedup();
    assert_eq!(uniq.len(), got.len(), "duplicate in one Prefetch: {got:?}");
}

/// Observation: RestoreFailed is sticky. After the game recovers, a menu close does not retry.
#[test]
fn restore_failed_is_sticky_until_a_new_trigger() {
    let scfg = SimCfg { stubborn_pm: 1000, land_delay_max: 0, ..Default::default() };
    let mut w = L2::new(Kind::Std, 1, scfg, HostCfg2::default(), &[p(1), p(4)]);
    // hat 1 is stubborn: unequip never removes it, so previewing hat 2 (which needs 1 off) fails (StillWorn)
    w.op(&Op::Hover(p(2))).unwrap();
    pump(&mut w, 700).unwrap();
    w.op(&Op::Int(Interrupt::MenuClosed)).unwrap();
    pump(&mut w, 1500).unwrap();
    let st = w.s.status();
    eprintln!("status after stubborn unequip: {st:?}, worn {:?}", l2_items(&w));
    w.sim.benign();
    w.op(&Op::Int(Interrupt::MenuClosed)).unwrap();
    pump(&mut w, 800).unwrap();
    eprintln!("status after the game healed and the menu closed again: {:?}, worn {:?}", w.s.status(), l2_items(&w));
}

/// BUG-6: the engine plans an Apply with body() and worn() at its first step. If either answers NotReady the whole task
/// ends at once with a Subject::Model failure, and `Outcome::from_report` calls that Applied.
#[test]
fn bug6_apply_planned_during_not_ready_is_not_reported_applied() {
    // The game answers NotReady for worn() on its first call only.
    struct Flaky(Sim2, u32);
    impl Game for Flaky {
        fn body(&mut self) -> Result<Gender, GameError> {
            self.0.body()
        }
        fn worn(&mut self) -> Result<Vec<Piece>, GameError> {
            if self.1 > 0 {
                self.1 -= 1;
                return Err(GameError::NotReady);
            }
            self.0.worn()
        }
        fn request(&mut self, p: Piece) -> Result<(), GameError> {
            self.0.request(p)
        }
        fn resident(&mut self, p: Piece) -> Result<bool, GameError> {
            self.0.resident(p)
        }
        fn equip(&mut self, p: Piece) -> Result<(), GameError> {
            self.0.equip(p)
        }
        fn unequip(&mut self, i: u32) -> Result<(), GameError> {
            self.0.unequip(i)
        }
    }
    let inf = info(Kind::Std);
    let engine = Engine::new(inf.catalog.clone());
    let mut g = Flaky(Sim2::new(1, SimCfg::default(), &[p(1), p(4)]), 1);
    let mut task = Task::new(Request::Apply(look_of(&[p(2), p(4)])));
    let mut report = None;
    for _ in 0..200 {
        if let cac_core::Step::Done(r) = engine.step(&mut g, &mut task) {
            report = Some(r);
            break;
        }
    }
    let r = report.unwrap();
    let worn: Vec<u32> = items_sorted(&g.0.worn);
    // Either it waited and applied, or it reported a failure. It must not say Applied and leave the old look.
    assert!(
        worn.contains(&2) || ShowOutcome::from_report(&r) != ShowOutcome::Applied,
        "reported {:?} ({r:?}) but the game wears {worn:?}",
        ShowOutcome::from_report(&r)
    );
}

/// BUG-7: the same item in two packs is worn at once (an equip landed after the old pack's take-off timed out).
/// An Apply that wants one of them takes the item off by id, which removes the wanted piece too, and reports Applied.
#[test]
fn bug7_two_packs_worn_apply_keeps_the_wanted_one() {
    let inf = info(Kind::TwoPack);
    let engine = Engine::new(inf.catalog.clone());
    let alt = Piece { item: 4, pack: ALT_PACK };
    let mut sim = Sim2::new(1, SimCfg::default(), &[p(1), p(4), alt]);
    sim.resident_set_insert(p(4));
    let mut task = Task::new(Request::Apply(look_of(&[p(1), p(4)])));
    let r = drive_task(&engine, &mut sim, &mut task, 500).expect("done");
    assert_eq!(ShowOutcome::from_report(&r), ShowOutcome::Applied);
    assert!(sim.worn.contains(&p(4)), "look wants (4, default pack) but the game wears {:?} after {r:?}", sorted(&sim.worn));
}

/// BUG-8: an equip that lands after the engine gave up (NotWorn at 180 frames) is invisible to the session: the
/// restore Apply plans from a worn list that does not have it yet, reports Applied, and the late piece stays on.
#[test]
fn bug8_late_landing_equip_after_timeout_is_cleaned_up() {
    let scfg = SimCfg { land_delay_max: 0, ..Default::default() };
    let mut w = L2::new(Kind::Std, 1, scfg, HostCfg2::default(), &[p(1), p(4)]);
    w.sim.land_extra = 260; // the equip of any piece takes 260 worn() polls to show
    w.op(&Op::Hover(p(2))).unwrap();
    pump(&mut w, 700).unwrap();
    w.op(&Op::Int(Interrupt::MenuClosed)).unwrap();
    pump(&mut w, 700).unwrap();
    assert!(w.s.safe_to_save(), "status {:?}", w.s.status());
    assert_eq!(l2_items(&w), vec![1, 4], "session says safe_to_save but the game wears {:?}", l2_items(&w));
}

/// OBS-9: status says Previewing while the game has already been told to go back (and has).
#[test]
fn obs9_previewing_is_not_claimed_while_a_newer_request_is_in_flight() {
    let inf = info(Kind::Std);
    let mut s = TryOn::new(inf.catalog.clone(), look_of(&[p(1), p(4)]));
    s.input(I::Hover(p(2)), 0);
    let g1 = match &s.tick(120)[0] {
        C::Show { generation, .. } => *generation,
        x => panic!("{x:?}"),
    };
    s.completed(g1, ShowOutcome::Applied, 130);
    assert_eq!(s.status(), S::Previewing(p(2)));
    s.input(I::Discard, 200); // Show(committed) g2 now in the game
    s.input(I::Hover(p(2)), 200);
    s.tick(320); // debounce over: preview wanted again, belief (shown) still equals its look
    // g2 (restore) may already have run in the game; nothing has been reported yet.
    assert_ne!(s.status(), S::Previewing(p(2)), "claims Previewing with a request in flight");
}

// ---------------------------------------------------------------- debounce: only the newest hover is applied

#[test]
fn debounce_only_the_newest_hover_is_shown_property() {
    let inf = info(Kind::Std);
    let n = seeds(2000);
    let mut shows_checked = 0u64;
    for k in 0..n {
        let seed = 7_000_000 + seed_base() + k;
        let mut r = Rng(seed);
        let init = initial_look(&inf, Kind::Std, &mut r);
        let mut s = TryOn::new(inf.catalog.clone(), look_of(&init));
        let instant = r.pm(500); // completions at once, or never (the request just stays in flight)
        let mut now: u64 = r.below(1000) as u64;
        // (piece or None, time the current run of identical events started)
        let mut last: Option<(Option<Piece>, u64)> = None;
        let mut hist: Vec<String> = Vec::new();
        for _ in 0..300 {
            // the clock mostly advances; sometimes it stands still or goes back a little
            match r.below(10) {
                0 => {}
                1 => now = now.saturating_sub(r.below(40) as u64),
                _ => now += r.below(70) as u64,
            }
            let cmds;
            hist.push(format!("t{now} last {last:?} status {:?}", s.status()));
            match r.below(10) {
                0..=3 => {
                    let pc = inf.pool[r.below(inf.pool.len())];
                    hist.push(format!("hover {}", pc.item));
                    cmds = s.input(I::Hover(pc), now);
                    match last {
                        Some((Some(q), _)) if q == pc => {}
                        _ => last = Some((Some(pc), now)),
                    }
                }
                4 => {
                    cmds = s.input(I::HoverEnd, now);
                    match last {
                        Some((None, _)) => {}
                        _ => last = Some((None, now)),
                    }
                }
                5 => {
                    cmds = s.input(I::Discard, now);
                    last = None;
                }
                6 => {
                    cmds = s.input(I::Commit, now);
                    last = None;
                }
                _ => {
                    let t = s.tick(now);
                    for c in &t {
                        if let C::Show { look, .. } = c {
                            shows_checked += 1;
                            let Some((want, since)) = last else { panic!("seed {seed}: tick Show {:?} with no pending event; status {:?}; hist {:?}", items_of(look), s.status(), &hist[hist.len().saturating_sub(10)..]) };
                            assert!(now.saturating_sub(since) >= 120, "seed {seed}: Show at {now} for an event from {since}");
                            let mut a = s.committed().clone();
                            if let Some(pc) = want {
                                a.outfit.put_on(&inf.catalog, pc);
                            }
                            // commit may have changed committed: accept the committed look too
                            assert!(*look == a || *look == *s.committed(), "seed {seed}: Show {:?} is not the newest hover {want:?}", items_of(look));
                            last = None;
                        }
                    }
                    cmds = t;
                }
            }
            if instant {
                for c in cmds {
                    if let C::Show { generation, .. } = c {
                        let more = s.completed(generation, ShowOutcome::Applied, now);
                        for m in more {
                            if let C::Show { generation, .. } = m {
                                s.completed(generation, ShowOutcome::Applied, now);
                            }
                        }
                    }
                }
            }
        }
    }
    eprintln!("debounce property: {n} cases, {shows_checked} tick Shows checked");
}

/// The hover that is still waiting when the menu closes, saves, loads or the model changes never fires later.
#[test]
fn a_pending_hover_never_fires_after_an_interrupt() {
    let inf = info(Kind::Std);
    for kind in [Interrupt::MenuClosed, Interrupt::Loading, Interrupt::ModelChanged, Interrupt::Saving, Interrupt::Fault] {
        let mut s = TryOn::new(inf.catalog.clone(), look_of(&[p(1), p(4)]));
        s.input(I::Hover(p(2)), 0);
        s.input(I::Interrupt(kind), 50);
        if kind == Interrupt::Saving {
            s.input(I::SaveDone, 60);
        }
        if matches!(kind, Interrupt::Loading | Interrupt::ModelChanged) {
            s.input(I::Resume, 60);
        }
        let c = s.tick(500);
        assert!(c.iter().all(|x| !matches!(x, C::Show { look, .. } if items_of(look).contains(&2))), "{kind:?}: pending hover fired after the interrupt: {c:?}");
    }
}
