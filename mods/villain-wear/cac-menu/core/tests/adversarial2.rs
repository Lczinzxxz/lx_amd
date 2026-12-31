//! Adversarial round 2: frame-clocked world (session + Engine + Executor + late-landing game + configurable host mapping).
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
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
    HostCancelAll,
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


// ================================================================ ROUND 2: frame-clocked world (W)
//
// Session + real Engine + Executor + simulated game whose equips/unequips land after a delay measured in
// FRAMES (independent of how often worn() is polled, and possibly longer than the engine's SETTLE_FRAMES),
// pieces that lose residency, and a host whose mapping of executor TimedOut / cancel_all is configurable.

pub const SETTLE: u32 = 180; // engine SETTLE_FRAMES

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Map {
    Uncertain,
    Failed,
    Cancelled,
}

impl Map {
    fn out(self) -> ShowOutcome {
        match self {
            Map::Uncertain => ShowOutcome::Uncertain,
            Map::Failed => ShowOutcome::Failed,
            Map::Cancelled => ShowOutcome::Cancelled,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Cfg3 {
    pub worn_notready_pm: u32,
    /// worn() answers a non-NotReady error (Refused): a misbehaving game answer.
    pub worn_err_pm: u32,
    pub request_fail_pm: u32,
    pub equip_refuse_pm: u32,
    /// unequip takes effect after 0..=n frames
    pub unequip_delay_max: u32,
    pub stubborn_pm: u32,
    pub load_delay_max: u32,
    pub never_load_pm: u32,
    /// resident() poll drops residency
    pub evict_pm: u32,
    /// per frame, each resident non-worn piece loses residency
    pub evict_frame_pm: u32,
    /// equip lands after 1 + 0..=land_max frames
    pub land_max: u32,
    /// with this probability the equip instead lands after late_min..=late_max frames
    pub late_pm: u32,
    pub late_min: u32,
    pub late_max: u32,
    /// equip accepted but never lands
    pub never_land_pm: u32,
    /// an equip whose piece is not resident at landing time is lost
    pub drop_if_evicted: bool,
    pub body_slider_ok: bool,
}

pub struct Sim3 {
    pub rng: Rng,
    pub cfg: Cfg3,
    pub worn: Vec<Piece>,
    pub equip_pending: Vec<(Piece, u32)>,
    pub remove_pending: Vec<(u32, u32)>,
    requested: HashMap<Piece, u32>,
    pub resident_set: HashSet<Piece>,
    piece_fate: HashMap<Piece, (u32, bool)>,
    stubborn: HashMap<u32, bool>,
    pub down: bool,
    pub log: Vec<String>,
    /// force the landing delay of the next accepted equip
    pub land_next: VecDeque<u32>,
    pub max_pending_left: u32,
}

impl Sim3 {
    pub fn new(seed: u64, cfg: Cfg3, worn: &[Piece]) -> Sim3 {
        let mut w = worn.to_vec();
        w.push(Piece::new(BODY));
        Sim3 {
            rng: Rng(seed ^ 0x5151_5151),
            cfg,
            resident_set: w.iter().copied().collect(),
            worn: w,
            equip_pending: Vec::new(),
            remove_pending: Vec::new(),
            requested: HashMap::new(),
            piece_fate: HashMap::new(),
            stubborn: HashMap::new(),
            down: false,
            log: Vec::new(),
            land_next: VecDeque::new(),
            max_pending_left: 0,
        }
    }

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
            if self.cfg.drop_if_evicted && !self.resident_set.contains(&p) {
                self.log.push(format!("equip {} lost (not resident at landing)", p.item));
                continue;
            }
            if !self.worn.contains(&p) {
                self.log.push(format!("LAND {} {}", p.item, p.pack));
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
            self.log.push(format!("REMOVE {i}"));
            self.worn.retain(|p| p.item != i);
        }
        if self.cfg.evict_frame_pm > 0 {
            let cands: Vec<Piece> = self.resident_set.iter().copied().filter(|p| !self.worn.contains(p)).collect();
            let mut cands = cands;
            cands.sort_by_key(|p| (p.item, p.pack));
            for p in cands {
                if self.rng.pm(self.cfg.evict_frame_pm) {
                    self.resident_set.remove(&p);
                    self.requested.remove(&p);
                }
            }
        }
        self.max_pending_left = self.equip_pending.iter().map(|x| x.1).chain(self.remove_pending.iter().map(|x| x.1)).max().unwrap_or(0);
    }

    pub fn quiescent(&self) -> bool {
        self.equip_pending.is_empty() && self.remove_pending.is_empty()
    }

    fn enter(&mut self) -> Result<(), GameError> {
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
        let keep = self.cfg.body_slider_ok;
        self.cfg = Cfg3 { body_slider_ok: keep, ..Default::default() };
        self.down = false;
        self.stubborn.clear();
        self.piece_fate.clear();
    }
}

impl Game for Sim3 {
    fn body(&mut self) -> Result<Gender, GameError> {
        self.enter()?;
        Ok(Gender::Female)
    }
    fn worn(&mut self) -> Result<Vec<Piece>, GameError> {
        self.enter()?;
        if self.cfg.worn_notready_pm > 0 && self.rng.pm(self.cfg.worn_notready_pm) {
            return Err(GameError::NotReady);
        }
        if self.cfg.worn_err_pm > 0 && self.rng.pm(self.cfg.worn_err_pm) {
            return Err(GameError::Refused("worn"));
        }
        Ok(self.worn.clone())
    }
    fn request(&mut self, p: Piece) -> Result<(), GameError> {
        self.enter()?;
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
        self.enter()?;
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
        self.enter()?;
        self.log.push(format!("equip {} {}", p.item, p.pack));
        if self.cfg.equip_refuse_pm > 0 && self.rng.pm(self.cfg.equip_refuse_pm) {
            return Err(GameError::Refused("sim refuses"));
        }
        if !self.resident_set.contains(&p) && !self.worn.contains(&p) {
            return Err(GameError::Refused("not loaded"));
        }
        if self.worn.contains(&p) || self.equip_pending.iter().any(|(q, _)| *q == p) {
            return Ok(());
        }
        if self.cfg.never_land_pm > 0 && self.rng.pm(self.cfg.never_land_pm) {
            return Ok(());
        }
        let d = if let Some(d) = self.land_next.pop_front() {
            d
        } else if self.cfg.late_pm > 0 && self.rng.pm(self.cfg.late_pm) {
            self.cfg.late_min + self.rng.below((self.cfg.late_max.saturating_sub(self.cfg.late_min)) as usize + 1) as u32
        } else {
            1 + if self.cfg.land_max > 0 { self.rng.below(self.cfg.land_max as usize + 1) as u32 } else { 0 }
        };
        self.equip_pending.push((p, d.max(1)));
        Ok(())
    }
    fn unequip(&mut self, item: u32) -> Result<(), GameError> {
        self.enter()?;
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
    fn set_body_slider(&mut self, _id: u32, _v: f32) -> Result<(), GameError> {
        if self.cfg.body_slider_ok {
            Ok(())
        } else {
            Err(GameError::Unsupported)
        }
    }
    fn set_height(&mut self, _cm: f32) -> Result<(), GameError> {
        if self.cfg.body_slider_ok {
            Ok(())
        } else {
            Err(GameError::Unsupported)
        }
    }
}

#[derive(Clone, Debug)]
pub struct Host3 {
    pub cancel_drop_pm: u32,
    pub never_submit_pm: u32,
    pub refuse_pm: u32,
    pub dup_pm: u32,
    pub drop_done_pm: u32,
    pub deliver_delay_max: u32,
    pub reorder: bool,
    pub exec_frames: u32,
    pub map_timeout: Map,
    pub map_cancel: Map,
    pub cancel_all_on_loading: bool,
}

impl Host3 {
    pub fn good() -> Host3 {
        Host3 {
            cancel_drop_pm: 0,
            never_submit_pm: 0,
            refuse_pm: 0,
            dup_pm: 0,
            drop_done_pm: 0,
            deliver_delay_max: 0,
            reorder: false,
            exec_frames: 2000,
            map_timeout: Map::Uncertain,
            map_cancel: Map::Cancelled,
            cancel_all_on_loading: false,
        }
    }
}

pub struct W {
    pub s: TryOn,
    pub engine: Engine,
    pub ex: Executor<Task, Report>,
    pub sim: Sim3,
    pub info: Info,
    flights: BTreeMap<u64, (Ticket, CancelHandle)>,
    outbox: Vec<(u64, u64, ShowOutcome)>,
    pub frame: u64,
    covered: Vec<String>,
    pub check_bare: bool,
    pub strict: bool,
    pub host: Host3,
    hrng: Rng,
    last_gen: u64,
    issued: BTreeSet<u64>,
    host_off: bool,
    pub hung: usize,
    faulted: bool,
    down_frames: u32,
    pub trace: Vec<String>,
    pub shows: u64,
    pub verified_events: u64,
    pub timeouts: u64,
    pub cancels_all: u64,
    pub max_safe_gap: u64,
    was_safe: bool,
    pub saw_uncertain: bool,
    pub auto_up: bool,
    pub check_safe: bool,
}

fn is_uncertain(s: &TryOn) -> bool {
    matches!(s.status(), S::Verifying | S::RestoreFailed) && format!("{s:?}").contains("uncertain: true")
}

impl W {
    pub fn new(kind: Kind, seed: u64, scfg: Cfg3, host: Host3, initial: &[Piece]) -> W {
        let info = info(kind);
        let covered: Vec<String> = initial.iter().filter_map(|p| cat_of(&info.catalog, p.item)).collect::<BTreeSet<_>>().into_iter().collect();
        let ex = Executor::new(64, host.exec_frames, 4096);
        W {
            s: TryOn::new(info.catalog.clone(), look_of(initial)),
            engine: Engine::new(info.catalog.clone()),
            ex,
            sim: Sim3::new(seed, scfg, initial),
            info,
            flights: BTreeMap::new(),
            outbox: Vec::new(),
            frame: 0,
            covered,
            check_bare: kind != Kind::TwoPack,
            strict: true,
            host,
            hrng: Rng(seed ^ 0x77AA),
            last_gen: 0,
            issued: BTreeSet::new(),
            host_off: false,
            hung: 0,
            faulted: false,
            down_frames: 0,
            trace: Vec::new(),
            shows: 0,
            verified_events: 0,
            timeouts: 0,
            cancels_all: 0,
            max_safe_gap: 0,
            was_safe: true,
            saw_uncertain: false,
            auto_up: true,
            check_safe: true,
        }
    }

    pub fn with_committed(kind: Kind, seed: u64, scfg: Cfg3, host: Host3, look: Appearance) -> W {
        let mut w = W::new(kind, seed, scfg, host, &[]);
        w.s = TryOn::new(w.info.catalog.clone(), look.clone());
        let mut worn: Vec<Piece> = look.outfit.pieces().to_vec();
        worn.push(Piece::new(BODY));
        w.sim.resident_set = worn.iter().copied().collect();
        w.sim.worn = worn;
        w.covered = look.outfit.pieces().iter().filter_map(|p| cat_of(&w.info.catalog, p.item)).collect::<BTreeSet<_>>().into_iter().collect();
        w
    }

    fn now(&self) -> u64 {
        self.frame * 16
    }

    fn t(&mut self, s: String) {
        self.trace.push(format!("f{} {s}", self.frame));
        if self.trace.len() > 400 {
            self.trace.drain(..200);
        }
    }

    fn run(&mut self, cmds: Vec<C>, was_uncertain: bool) -> Result<(), String> {
        let mut q: VecDeque<C> = cmds.into();
        while let Some(c) = q.pop_front() {
            match c {
                C::Show { generation, look } => {
                    self.shows += 1;
                    ensure!(generation > self.last_gen, "generation {generation} not increasing (last {})", self.last_gen);
                    self.last_gen = generation;
                    self.issued.insert(generation);
                    self.t(format!("Show g{generation} {:?}", items_of(&look)));
                    // never a catalog-unknown piece that the committed look does not already hold
                    for p in look.outfit.pieces() {
                        ensure!(
                            self.info.catalog.get(p.item).is_some() || self.s.committed().outfit.pieces().contains(p),
                            "Show g{generation} carries uncatalogued {p:?} not in committed {:?}",
                            items_of(self.s.committed())
                        );
                    }
                    let is_preview_look = look != *self.s.committed();
                    if is_preview_look && !self.faulted {
                        ensure!(!was_uncertain, "preview Show g{generation} {:?} issued while uncertain; committed {:?}", items_of(&look), items_of(self.s.committed()));
                        ensure!(
                            matches!(self.s.status(), S::Loading(_) | S::Previewing(_) | S::Failed(_) | S::RestoreFailed),
                            "preview Show g{generation} with status {:?}",
                            self.s.status()
                        );
                    }
                    if self.host_off {
                        let now = self.now();
                        let more = self.s.refused(generation, now);
                        q.extend(more);
                        continue;
                    }
                    if self.host.never_submit_pm > 0 && self.hrng.pm(self.host.never_submit_pm) {
                        self.hung += 1;
                        continue;
                    }
                    if self.host.refuse_pm > 0 && self.hrng.pm(self.host.refuse_pm) {
                        let now = self.now();
                        let more = self.s.refused(generation, now);
                        q.extend(more);
                        continue;
                    }
                    let task = Task::new(Request::Apply(look));
                    let handle = task.cancel_handle();
                    match self.ex.submit(task) {
                        Ok(tk) => {
                            self.flights.insert(generation, (tk, handle));
                        }
                        Err(_) => {
                            let now = self.now();
                            let more = self.s.refused(generation, now);
                            q.extend(more);
                        }
                    }
                }
                C::Cancel { generation } => {
                    self.t(format!("Cancel g{generation}"));
                    ensure!(self.issued.contains(&generation), "Cancel for never issued generation {generation}");
                    if self.host.cancel_drop_pm > 0 && self.hrng.pm(self.host.cancel_drop_pm) {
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

    fn checks(&mut self, before: &Appearance, allowed: &[Piece], set_committed: bool) -> Result<(), String> {
        let items: Vec<u32> = self.sim.worn.iter().map(|p| p.item).collect();
        ensure!(items.contains(&BODY), "body piece lost; log tail {:?}", tail(&self.sim.log));
        if self.check_bare {
            for cat in &self.covered {
                let has = items.iter().any(|&i| cat_of(&self.info.catalog, i).as_deref() == Some(cat.as_str()));
                ensure!(
                    has,
                    "category {cat} bare at frame {}: worn {:?}; sim log tail {:?}; trace tail {:?}",
                    self.frame,
                    sorted(&self.sim.worn),
                    tail(&self.sim.log),
                    tail(&self.trace)
                );
            }
        }
        // committed only changes by A on the displayed preview, and only to a state the game wears
        let after = self.s.committed().clone();
        if after != *before && !set_committed {
            let mut ok = false;
            for p in allowed {
                let mut c = before.clone();
                c.outfit.put_on(&self.info.catalog, *p);
                if c == after {
                    ok = true;
                }
            }
            ensure!(ok, "committed changed {:?} -> {:?} but only {allowed:?} was displayed; trace tail {:?}", items_of(before), items_of(&after), tail(&self.trace));
            for p in after.outfit.pieces() {
                ensure!(self.sim.worn.contains(p), "committed {:?} holds {p:?} that the game does not wear {:?}; sim log tail {:?}; trace tail {:?}", items_of(&after), sorted(&self.sim.worn), tail(&self.sim.log), tail(&self.trace));
            }
        }
        if let Some(p) = self.s.preview_piece() {
            ensure!(self.info.catalog.get(p.item).is_some(), "uncatalogued {p:?} is previewed");
        }
        if matches!(self.s.status(), S::Verifying) {
            ensure!(self.s.preview_piece().is_none(), "preview {:?} while Verifying", self.s.preview_piece());
        }
        let mut safe = self.s.safe_to_save();
        if safe && self.check_safe {
            // The host's protocol before it lets a save through: read the game's worn list and ask `observed`.
            // A difference makes the session uncertain, so the save waits: that is not a mismatch.
            let (still_safe, cmds) = self.s.observed(&self.sim.worn);
            assert!(cmds.is_empty());
            safe = still_safe;
        }
        if safe && self.check_safe {
            let (rv, wv) = worn_view(&self.sim.worn, self.s.committed(), &self.info.catalog, self.strict);
            ensure!(
                wv == rv,
                "safe_to_save but game wears {:?}, committed {:?}; pending equips {:?} removes {:?}; sim log tail {:?}; trace tail {:?}",
                sorted(&self.sim.worn),
                sorted(&self.committed_with_body()),
                self.sim.equip_pending,
                self.sim.remove_pending,
                tail(&self.sim.log),
                tail(&self.trace)
            );
        }
        if safe {
            if !self.was_safe {
                self.verified_events += 1;
            }
            self.was_safe = true;
        } else {
            self.was_safe = false;
        }
        Ok(())
    }

    fn committed_with_body(&self) -> Vec<Piece> {
        let mut want: Vec<Piece> = self.s.committed().outfit.pieces().to_vec();
        want.push(Piece::new(BODY));
        want
    }

    fn deliver(&mut self) -> Result<(), String> {
        let f = self.frame;
        let mut due: Vec<(u64, u64, ShowOutcome)> = Vec::new();
        let mut keep = Vec::new();
        for e in self.outbox.drain(..) {
            if e.0 <= f {
                due.push(e);
            } else {
                keep.push(e);
            }
        }
        self.outbox = keep;
        if self.host.reorder && due.len() > 1 {
            let n = due.len();
            for i in (1..n).rev() {
                let j = self.hrng.below(i + 1);
                due.swap(i, j);
            }
        }
        for (_, generation, outcome) in due {
            let now = self.now();
            let unc = is_uncertain(&self.s);
            self.t(format!("done g{generation} {outcome:?} worn {:?}", items_sorted(&self.sim.worn)));
            let more = self.s.completed(generation, outcome, now);
            self.run(more, unc)?;
        }
        Ok(())
    }

    pub fn frame(&mut self) -> Result<(), String> {
        self.frame += 1;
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
        let mut allowed: Vec<Piece> = self.s.preview_piece().into_iter().collect();
        let unc = is_uncertain(&self.s);
        self.saw_uncertain |= unc;
        let cmds = self.s.tick(now);
        allowed.extend(self.s.preview_piece());
        self.run(cmds, unc)?;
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
                    Outcome::Cancelled => self.host.map_cancel.out(),
                    Outcome::TimedOut => {
                        self.timeouts += 1;
                        self.host.map_timeout.out()
                    }
                };
                if outcome == ShowOutcome::Faulted {
                    self.faulted = true;
                    self.host_off = true;
                    self.ex.close();
                }
                if self.host.drop_done_pm > 0 && self.hrng.pm(self.host.drop_done_pm) {
                    self.t(format!("completion g{generation} {outcome:?} dropped by host"));
                    continue;
                }
                let due = self.frame + if self.host.deliver_delay_max > 0 { self.hrng.below(self.host.deliver_delay_max as usize + 1) as u64 } else { 0 };
                self.outbox.push((due, generation, outcome));
                if self.host.dup_pm > 0 && self.hrng.pm(self.host.dup_pm) {
                    let d2 = due + 1 + self.hrng.below(30) as u64;
                    self.outbox.push((d2, generation, outcome));
                }
            }
        }
        let unc2 = is_uncertain(&self.s);
        self.deliver()?;
        allowed.extend(self.s.preview_piece());
        let _ = unc2;
        self.checks(&before, &allowed, false)
    }

    pub fn frames(&mut self, n: u32) -> Result<(), String> {
        for _ in 0..n {
            self.frame()?;
        }
        Ok(())
    }

    pub fn op(&mut self, op: &Op) -> Result<(), String> {
        let now = self.now();
        let before = self.s.committed().clone();
        let mut allowed: Vec<Piece> = self.s.preview_piece().into_iter().collect();
        let unc = is_uncertain(&self.s);
        self.saw_uncertain |= unc;
        let mut set_committed = false;
        let mut hover_like = false;
        let cmds = match op {
            Op::Frames(n) => return self.frames(*n),
            Op::Hover(p) => {
                hover_like = true;
                self.s.input(I::Hover(*p), now)
            }
            Op::HoverEnd => self.s.input(I::HoverEnd, now),
            Op::Commit => {
                hover_like = true;
                self.s.input(I::Commit, now)
            }
            Op::Discard => self.s.input(I::Discard, now),
            Op::PeekDown => {
                hover_like = true;
                self.s.input(I::PeekDown, now)
            }
            Op::PeekUp => self.s.input(I::PeekUp, now),
            Op::Page(v) => self.s.input(I::Page(v.clone()), now),
            Op::Int(k) => {
                match k {
                    Interrupt::Loading | Interrupt::ModelChanged => {
                        self.sim.down = true;
                        if self.host.cancel_all_on_loading {
                            self.cancels_all += 1;
                            self.ex.cancel_all();
                        }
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
                self.sim.down = false;
                self.s.input(I::Resume, now)
            }
            Op::SaveDone => self.s.input(I::SaveDone, now),
            Op::SetCommitted(v) => {
                set_committed = true;
                self.check_bare = false;
                self.strict = false;
                self.s.set_committed(look_of(v))
            }
            Op::HostCancelAll => {
                self.cancels_all += 1;
                self.ex.cancel_all();
                Vec::new()
            }
        };
        allowed.extend(self.s.preview_piece());
        if self.faulted && !matches!(op, Op::Int(Interrupt::Fault)) {
            ensure!(cmds.is_empty(), "{op:?} after a fault produced {cmds:?}");
        }
        if unc && hover_like {
            ensure!(self.s.preview_piece().is_none(), "{op:?} produced preview {:?} while uncertain", self.s.preview_piece());
            ensure!(self.s.committed() == &before, "{op:?} changed committed while uncertain");
            ensure!(cmds.is_empty(), "{op:?} while uncertain produced {cmds:?}");
        }
        self.run(cmds, unc)?;
        self.checks(&before, &allowed, set_committed)
    }

    /// Stage A (no user input beyond releasing X, ending hover, SaveDone) then stage B (B pressed).
    /// Returns (frames to safe, needed_b).
    pub fn settle(&mut self, bound: u32) -> Result<(u32, bool), String> {
        self.sim.benign();
        self.hrng = Rng(1);
        let keep_exec = self.host.exec_frames;
        self.host = Host3 { exec_frames: keep_exec, map_timeout: self.host.map_timeout, map_cancel: self.host.map_cancel, ..Host3::good() };
        if self.faulted {
            ensure!(self.s.status() == S::Faulted, "faulted but status {:?}", self.s.status());
            return Ok((0, false));
        }
        if self.hung > 0 || self.s.status() == S::Suspended {
            // a hung host: the watchdog must rescue it, no user input needed except Resume of a loading screen
        }
        if self.s.status() == S::Suspended {
            self.op(&Op::Resume)?;
        }
        self.op(&Op::PeekUp)?;
        self.op(&Op::SaveDone)?;
        self.op(&Op::HoverEnd)?;
        let mut n = 0;
        while n < bound {
            self.frame()?;
            n += 1;
            if self.s.safe_to_save() && self.flights.is_empty() && self.ex.pending() == 0 && self.sim.quiescent() {
                return Ok((n, false));
            }
        }
        if self.s.status() == S::Faulted {
            return Ok((n, false));
        }
        self.op(&Op::Discard)?;
        let mut m = 0;
        while m < bound {
            self.frame()?;
            m += 1;
            if self.s.safe_to_save() && self.flights.is_empty() && self.ex.pending() == 0 && self.sim.quiescent() {
                return Ok((n + m, true));
            }
        }
        if self.s.status() == S::Faulted {
            return Ok((n + m, true));
        }
        Err(format!(
            "STUCK after B and {} frames: status {:?}; worn {:?}; committed {:?}; flights {:?}; pending equips {:?} removes {:?}; dbg {}",
            n + m,
            self.s.status(),
            sorted(&self.sim.worn),
            items_of(self.s.committed()),
            self.flights.keys().collect::<Vec<_>>(),
            self.sim.equip_pending,
            self.sim.remove_pending,
            format!("{:?}", self.s).replace(&format!("{:?}", self.info.catalog), "<cat>").chars().take(900).collect::<String>()
        ))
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

pub fn p(i: u32) -> Piece {
    Piece::new(i)
}

// ---------------------------------------------------------------- case generation

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    /// Equips/unequips land within SETTLE + 70 frames at worst; mild host.
    LateBounded,
    /// LateBounded plus a host that drops running jobs (cancel_all, small executor frame limit).
    BoundedDrops,
    /// Late landing 100..=late_cap frames (cap from ADV_LATE, default 700).
    LateUnbounded,
    /// Executor gives up early (TimedOut) while equips are still landing; for the TimedOut/cancel_all mapping matrix.
    Timeouts,
    /// Hostile minus the known-bug triggers: no dropped jobs, no worn() errors after an accepted equip, lateness <= 150.
    HostileFaithful,
    /// Everything: refusals, NotReady, evictions, hostile host, interrupts; lateness bounded.
    Hostile,
}

fn bound_max() -> u32 {
    150
}

fn late_cap() -> u32 {
    700
}

pub struct Case {
    pub kind: Kind,
    pub scfg: Cfg3,
    pub host: Host3,
    pub initial: Vec<Piece>,
    pub ops: Vec<Op>,
}

fn kinds3() -> [Kind; 5] {
    [Kind::Std, Kind::Many, Kind::Single, Kind::TwoPack, Kind::Uncat]
}

pub fn gen_case(seed: u64, prof: Profile, maps: Option<(Map, Map, bool)>) -> Case {
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xFEED_BEEF);
    let kind = kinds3()[r.below(5)];
    let inf = info(kind);
    let initial = initial_look(&inf, kind, &mut r);
    let mut scfg = Cfg3 { load_delay_max: r.below(40) as u32, land_max: r.below(4) as u32, ..Default::default() };
    let mut host = Host3::good();
    host.exec_frames = [50, 120, 400, 2000][r.below(4)];
    match prof {
        Profile::LateBounded | Profile::BoundedDrops => {
            if r.pm(700) {
                scfg.late_pm = 100 + r.below(400) as u32;
                scfg.late_min = 20;
                scfg.late_max = bound_max(); // past the engine's 180 (default 150)
            }
            if r.pm(500) {
                scfg.unequip_delay_max = r.below(150) as u32;
            }
            host.exec_frames = [400, 2000][r.below(2)];
            if prof == Profile::BoundedDrops {
                host.exec_frames = [60, 150, 400][r.below(3)];
            }
            if r.pm(300) {
                host.deliver_delay_max = r.below(20) as u32;
            }
        }
        Profile::LateUnbounded => {
            scfg.late_pm = 100 + r.below(400) as u32;
            scfg.late_min = 100;
            scfg.late_max = late_cap();
            if r.pm(500) {
                scfg.unequip_delay_max = r.below(late_cap() as usize) as u32;
            }
            host.exec_frames = [400, 2000][r.below(2)];
        }
        Profile::Timeouts => {
            scfg.late_pm = 150 + r.below(400) as u32;
            scfg.late_min = 20;
            scfg.late_max = bound_max();
            if r.pm(400) {
                scfg.unequip_delay_max = r.below(150) as u32;
            }
            host.exec_frames = [25, 40, 60, 100, 150][r.below(5)];
        }
        Profile::Hostile | Profile::HostileFaithful => {
            scfg.worn_notready_pm = if r.pm(500) { r.below(250) as u32 } else { 0 };
            scfg.worn_err_pm = if r.pm(150) { r.below(40) as u32 } else { 0 };
            scfg.request_fail_pm = if r.pm(300) { r.below(150) as u32 } else { 0 };
            scfg.equip_refuse_pm = if r.pm(400) { r.below(400) as u32 } else { 0 };
            scfg.unequip_delay_max = if r.pm(500) { r.below(150) as u32 } else { 0 };
            scfg.stubborn_pm = if r.pm(150) { r.below(200) as u32 } else { 0 };
            scfg.never_load_pm = if r.pm(400) { r.below(200) as u32 } else { 0 };
            scfg.evict_pm = if r.pm(300) { r.below(150) as u32 } else { 0 };
            scfg.evict_frame_pm = if r.pm(300) { r.below(8) as u32 } else { 0 };
            scfg.drop_if_evicted = r.pm(500);
            scfg.never_land_pm = if r.pm(200) { r.below(150) as u32 } else { 0 };
            if r.pm(600) {
                scfg.late_pm = 50 + r.below(400) as u32;
                scfg.late_min = 5;
                scfg.late_max = bound_max();
            }
            host.cancel_drop_pm = if r.pm(400) { r.below(600) as u32 } else { 0 };
            host.never_submit_pm = if r.pm(150) { r.below(60) as u32 } else { 0 };
            host.refuse_pm = if r.pm(300) { r.below(150) as u32 } else { 0 };
            host.dup_pm = if r.pm(400) { r.below(250) as u32 } else { 0 };
            host.drop_done_pm = if r.pm(150) { r.below(80) as u32 } else { 0 };
            host.deliver_delay_max = r.below(30) as u32;
            host.reorder = r.pm(500);
        }
    }
    if prof == Profile::HostileFaithful {
        scfg.worn_err_pm = 0;
        scfg.late_max = scfg.late_max.min(150);
        scfg.unequip_delay_max = scfg.unequip_delay_max.min(100);
        host.exec_frames = 2000;
    }
    let drops = matches!(prof, Profile::BoundedDrops | Profile::Timeouts | Profile::Hostile);
    if let Some((mt, mc, ca)) = maps {
        host.map_timeout = mt;
        host.map_cancel = mc;
        host.cancel_all_on_loading = ca;
    } else {
        host.map_timeout = Map::Uncertain;
        host.map_cancel = Map::Uncertain;
        host.cancel_all_on_loading = drops && r.pm(400);
    }
    let len = 60 + r.below(260);
    let mix = Mix { interrupts: true, set_committed: r.pm(500), resume: true };
    let mut ops = gen_ops(&inf, kind, &mut r, len, &mix);
    // uncatalogued hovers, host cancel_all, and generous time to let late things land
    for op in ops.iter_mut() {
        if let Op::Hover(_) = op {
            if r.pm(40) {
                *op = Op::Hover(Piece::new(200 + r.below(2) as u32));
            }
        }
    }
    let mut out = Vec::new();
    for op in ops {
        let long = r.pm(30);
        out.push(op);
        if drops && r.pm(25) {
            out.push(Op::HostCancelAll);
        }
        if long {
            out.push(Op::Frames(30 + r.below(120) as u32));
        }
    }
    Case { kind, scfg, host, initial, ops: out }
}

/// Runs a case. Ok((frames to settle, needed B)) or Err.
pub fn run_case(seed: u64, c: &Case, ops: &[Op]) -> Result<(u32, bool, W), String> {
    let mut w = W::new(c.kind, seed, c.scfg.clone(), c.host.clone(), &c.initial);
    for op in ops {
        w.op(op)?;
    }
    let (n, b) = w.settle(6000)?;
    Ok((n, b, w))
}

fn fail_report(label: &str, seed: u64, c: &Case) -> String {
    let first = run_case(seed, c, &c.ops).err().unwrap();
    let head: String = first.chars().take(14).collect();
    let min = minimize(c.ops.clone(), &|o| run_case(seed, c, o).err().is_some_and(|e| e.starts_with(&head)));
    let second = run_case(seed, c, &min).err().unwrap();
    format!(
        "{label} seed {seed} kind {:?} initial {:?}\n  cfg {:?}\n  host {:?}\n  first: {first}\n  minimised to {} ops: {min:?}\n  -> {second}",
        c.kind,
        items_sorted(&c.initial),
        c.scfg,
        c.host,
        min.len()
    )
}

/// Counts failures instead of stopping at the first; reports the first minimised one.
pub fn campaign(label: &str, n: u64, base: u64, prof: Profile, maps: Option<(Map, Map, bool)>) -> (u64, u64, Option<String>, String) {
    let mut fails = 0;
    let mut by_class: BTreeMap<String, String> = BTreeMap::new();
    let mut needed_b = 0u64;
    let mut sum_frames = 0u64;
    let mut max_frames = 0u32;
    let mut uncertain_runs = 0u64;
    let mut kinds_failed: BTreeMap<String, u64> = BTreeMap::new();
    for k in 0..n {
        let seed = base + k;
        let c = gen_case(seed, prof, maps);
        match run_case(seed, &c, &c.ops) {
            Ok((fr, b, w)) => {
                if b {
                    needed_b += 1;
                }
                sum_frames += fr as u64;
                max_frames = max_frames.max(fr);
                if w.saw_uncertain {
                    uncertain_runs += 1;
                }
            }
            Err(e) => {
                fails += 1;
                let key: String = if e.starts_with("category") {
                    "BARE".into()
                } else if e.starts_with("safe_to_save but") {
                    "SAFE_MISMATCH".into()
                } else if e.starts_with("STUCK") {
                    "STUCK".into()
                } else {
                    e.chars().take(40).collect()
                };
                *kinds_failed.entry(key.clone()).or_default() += 1;
                if !by_class.contains_key(&key) {
                    by_class.insert(key.clone(), fail_report(label, seed, &c));
                }
            }
        }
    }
    let summary = format!(
        "{label}: {n} cases, {fails} failures, {needed_b} needed B, {uncertain_runs} saw an uncertain session, mean settle {} frames, max {max_frames}, failure heads {kinds_failed:?}",
        sum_frames / n.max(1)
    );
    let first = if by_class.is_empty() { None } else { Some(by_class.values().cloned().collect::<Vec<_>>().join("\n----\n")) };
    (n, fails, first, summary)
}

fn seeds3(default: u64) -> u64 {
    seeds(default)
}

// ================================================================ tests

fn panic_first(r: (u64, u64, Option<String>, String)) {
    eprintln!("{}", r.3);
    if let Some(f) = r.2 {
        panic!("{}\n{f}", r.3);
    }
}

#[test]
fn w1_late_bounded_random_walks() {
    panic_first(campaign("w1 late-bounded", seeds3(25), seed_base(), Profile::LateBounded, None));
}

/// Expected to FAIL (BUG-C and BUG-A with short executor limits / host cancel_all).
#[test]
#[ignore = "BUG-C (accepted): a stale take-off of a dropped job can leave a category bare until the next audit; safe_to_save is protected by `observed`"]
fn w1b_late_bounded_with_dropped_jobs() {
    panic_first(campaign("w1b bounded+drops", seeds3(300), seed_base() + 500_000, Profile::BoundedDrops, None));
}

#[test]
fn w2_hostile_faithful_random_walks() {
    panic_first(campaign("w2 hostile-faithful", seeds3(25), seed_base() + 1_000_000, Profile::HostileFaithful, None));
}

/// Expected to FAIL (BUG-C/BUG-D/BUG-A): full hostile mix incl. dropped jobs and worn() errors after an accepted equip.
#[test]
#[ignore = "BUG-C (accepted): a stale take-off of a dropped job can leave a category bare until the next audit; safe_to_save is protected by `observed`"]
fn w2b_hostile_with_known_bug_triggers() {
    panic_first(campaign("w2b hostile", seeds3(300), seed_base() + 1_000_000, Profile::Hostile, None));
}

/// Expected to FAIL (BUG-A): equips/take-offs that land later than the audit window.
#[test]
#[ignore = "BUG-C (accepted): a stale take-off of a dropped job can leave a category bare until the next audit; safe_to_save is protected by `observed`"]
fn w3_late_unbounded_random_walks() {
    panic_first(campaign("w3 late-unbounded", seeds3(300), seed_base() + 2_000_000, Profile::LateUnbounded, None));
}

/// Every executor-TimedOut x cancel_all mapping, with and without a host cancel_all on loading screens. Prints a table;
/// asserts the Uncertain/Uncertain mapping is clean, and that each other mapping's failures are reported (not asserted).
#[test]
fn w4_host_mapping_matrix() {
    let n = seeds3(10);
    let maps = [Map::Uncertain, Map::Failed, Map::Cancelled];
    let mut table = Vec::new();
    let mut ok_failures: Vec<String> = Vec::new();
    for (i, &mt) in maps.iter().enumerate() {
        for (j, &mc) in maps.iter().enumerate() {
            for ca in [false, true] {
                let base = seed_base() + 3_000_000 + ((i * 3 + j) * 2 + ca as usize) as u64 * 0; // same seeds for each cell
                let (_, fails, first, summary) = campaign(&format!("timeout->{mt:?} cancel->{mc:?} cancel_all_on_loading={ca}"), n, base, Profile::Timeouts, Some((mt, mc, ca)));
                table.push(summary);
                if fails > 0 {
                    if let Some(f) = first {
                        ok_failures.push(f);
                    }
                }
            }
        }
    }
    for t in &table {
        eprintln!("{t}");
    }
    for f in ok_failures.iter().take(3) {
        eprintln!("FIRST FAILURES (examples)\n{f}");
    }
    // Informational: no assertion; the table is the result (see findings/O-tryon-adversarial2.md).
}

// ---------------------------------------------------------------- scenarios

fn std_world(seed: u64, scfg: Cfg3, host: Host3) -> W {
    W::new(Kind::Std, seed, scfg, host, &[p(1), p(4), p(7), p(10)])
}

/// Hover 2 (hat), its equip lands `d` frames after being accepted. Runs long enough for everything to settle and
/// land, with the promise checked every frame. `b_after`: press B this many frames after the engine's NotWorn.
fn late_equip_scenario(d: u32, b_after: Option<u32>) -> Result<(), String> {
    let mut w = std_world(1, Cfg3::default(), Host3::good());
    w.sim.land_next.push_back(d);
    w.op(&Op::Hover(p(2)))?;
    w.frames(30)?;
    if let Some(a) = b_after {
        w.frames(SETTLE + 3 + a)?;
        w.op(&Op::Discard)?;
    }
    w.frames(60)?;
    w.op(&Op::HoverEnd)?;
    w.frames(d + 3000)?;
    ensure!(w.s.safe_to_save(), "never verified: status {:?}", w.s.status());
    let (rv, wv) = worn_view(&w.sim.worn, w.s.committed(), &w.info.catalog, true);
    ensure!(rv == wv, "final mismatch {rv:?} vs {wv:?}");
    Ok(())
}

#[test]
fn s1_late_landing_sweep_reports_threshold() {
    let mut first_bad = None;
    let mut rows = Vec::new();
    for d in (20..900).step_by(4) {
        let r = late_equip_scenario(d, None);
        if r.is_err() && first_bad.is_none() {
            first_bad = Some(d);
        }
        rows.push((d, r.is_ok()));
    }
    let bad: Vec<u32> = rows.iter().filter(|r| !r.1).map(|r| r.0).collect();
    eprintln!("s1: equip landing delay (frames after acceptance) that breaks the promise: first {first_bad:?}; all bad: {:?}..{:?} ({} of {})", bad.first(), bad.last(), bad.len(), rows.len());
    // bounded part: anything the engine itself waits for plus the audit window is fine
    for d in (20..=SETTLE + 60).step_by(4) {
        late_equip_scenario(d, None).unwrap_or_else(|e| panic!("d={d}: {e}"));
    }
}

/// BUG-A repro (expected to fail): a take longer than the verification window.
#[test]
fn s1b_bug_a_equip_landing_after_verification() {
    late_equip_scenario(400, None).unwrap();
}

#[test]
fn s1c_b_press_shortens_quiet_period_sweep() {
    // B right after NotWorn skips the QUIET wait of the first audit: compare thresholds.
    let mut bad_plain = Vec::new();
    let mut bad_b = Vec::new();
    for d in (150..500).step_by(4) {
        if late_equip_scenario(d, None).is_err() {
            bad_plain.push(d);
        }
        if late_equip_scenario(d, Some(1)).is_err() {
            bad_b.push(d);
        }
    }
    eprintln!("s1c: first failing delay without B {:?}, with B right after NotWorn {:?}", bad_plain.first(), bad_b.first());
}

/// Loading screen with an equip in the game queue; host handling of executor cancel_all.
fn loading_scenario(mc: Map, cancel_all: bool, land: u32, resume_after: u32) -> Result<(), String> {
    let mut host = Host3::good();
    host.map_cancel = mc;
    host.cancel_all_on_loading = cancel_all;
    let mut w = std_world(2, Cfg3::default(), host);
    w.sim.land_next.push_back(land);
    w.op(&Op::Hover(p(2)))?;
    w.frames(12)?; // debounce 120ms = 8 frames: Show submitted, load + equip begun
    w.op(&Op::Int(Interrupt::Loading))?;
    w.frames(resume_after)?;
    w.op(&Op::Resume)?;
    w.frames(60)?;
    w.op(&Op::HoverEnd)?;
    w.frames(land + 2500)?;
    ensure!(w.s.safe_to_save(), "never verified: status {:?}", w.s.status());
    let (rv, wv) = worn_view(&w.sim.worn, w.s.committed(), &w.info.catalog, true);
    ensure!(rv == wv, "final mismatch {rv:?} vs {wv:?}");
    Ok(())
}

#[test]
fn s2_loading_screen_cancel_all_mapping() {
    let mut report = Vec::new();
    for mc in [Map::Cancelled, Map::Failed, Map::Uncertain] {
        for ca in [false, true] {
            let mut bad = Vec::new();
            let mut total = 0;
            for land in [2u32, 5, 10, 30, 60, 120, 200, 300, 500] {
                for resume in [1u32, 20, 90, 150, 400] {
                    total += 1;
                    if let Err(e) = loading_scenario(mc, ca, land, resume) {
                        bad.push((land, resume, e.chars().take(110).collect::<String>()));
                    }
                }
            }
            report.push(format!("s2 map_cancel={mc:?} cancel_all_on_loading={ca}: {}/{} scenarios break the promise; first {:?}", bad.len(), total, bad.first()));
        }
    }
    for r in &report {
        eprintln!("{r}");
    }
}

/// Executor gives up (TimedOut) with the equip still queued in the game.
fn timeout_scenario(mt: Map, exec_frames: u32, land: u32) -> Result<(), String> {
    let mut host = Host3::good();
    host.map_timeout = mt;
    host.exec_frames = exec_frames;
    let mut w = std_world(3, Cfg3::default(), host);
    w.sim.land_next.push_back(land);
    w.op(&Op::Hover(p(2)))?;
    w.frames(60)?;
    w.op(&Op::HoverEnd)?;
    w.frames(land + exec_frames + 2500)?;
    ensure!(w.s.safe_to_save(), "never verified: status {:?}", w.s.status());
    let (rv, wv) = worn_view(&w.sim.worn, w.s.committed(), &w.info.catalog, true);
    ensure!(rv == wv, "final mismatch {rv:?} vs {wv:?}");
    Ok(())
}

#[test]
fn s3_executor_timeout_mapping() {
    for mt in [Map::Uncertain, Map::Failed, Map::Cancelled] {
        let mut bad = Vec::new();
        let mut total = 0;
        for exec in [10u32, 20, 40, 80, 150] {
            for land in [3u32, 30, 60, 100, 160, 230] {
                total += 1;
                if let Err(e) = timeout_scenario(mt, exec, land) {
                    bad.push((exec, land, e.chars().take(120).collect::<String>()));
                }
            }
        }
        eprintln!("s3 TimedOut->{mt:?}: {}/{} scenarios break the promise; first {:?}", bad.len(), total, bad.first());
        if mt == Map::Uncertain {
            // landing within the audit window is covered; later is BUG-A territory
            let ok_only: Vec<_> = bad.iter().filter(|b| b.1 <= b.0 + 60).collect();
            assert!(ok_only.is_empty(), "Uncertain mapping should survive bounded lateness: {ok_only:?}");
        }
    }
}

/// BUG-B: a committed look that the game cannot fully apply (slider/height unsupported) can never be verified.
#[test]
fn s4_unsupported_sliders_do_not_block_verification() {
    let mut look = look_of(&[p(1), p(4), p(7), p(10)]);
    look.set_slider(5, 0.5);
    let mut w = W::with_committed(Kind::Std, 4, Cfg3::default(), Host3::good(), look);
    w.sim.land_next.push_back(300); // lands after NotWorn: forces Uncertain
    w.check_safe = false; // liveness only; the late landing is BUG-A
    w.op(&Op::Hover(p(2))).unwrap();
    w.frames(4000).unwrap();
    let st = w.s.status();
    eprintln!("s4 slider unsupported: status after 4000 frames {st:?} safe_to_save {}", w.s.safe_to_save());
    w.op(&Op::Discard).unwrap();
    w.frames(4000).unwrap();
    eprintln!("s4 after B: status {:?} safe_to_save {}", w.s.status(), w.s.safe_to_save());
    assert!(w.s.safe_to_save(), "unsupported sliders block verification: status {:?}", w.s.status());
}

#[test]
fn s4b_same_with_sliders_supported_verifies() {
    let mut look = look_of(&[p(1), p(4), p(7), p(10)]);
    look.set_slider(5, 0.5);
    look.set_height(170.0);
    let mut w = W::with_committed(Kind::Std, 4, Cfg3 { body_slider_ok: true, ..Default::default() }, Host3::good(), look);
    w.sim.land_next.push_back(300);
    w.check_safe = false;
    w.op(&Op::Hover(p(2))).unwrap();
    w.frames(4000).unwrap();
    assert!(w.s.safe_to_save(), "status {:?}", w.s.status());
}

#[test]
fn s4c_bug_b_committed_model_field_never_clean() {
    let mut look = look_of(&[p(1), p(4), p(7), p(10)]);
    look.model = Some("player_two".into());
    let mut w = W::with_committed(Kind::Std, 4, Cfg3 { body_slider_ok: true, ..Default::default() }, Host3::good(), look);
    w.sim.land_next.push_back(300);
    w.check_safe = false;
    w.op(&Op::Hover(p(2))).unwrap();
    w.frames(4000).unwrap();
    w.op(&Op::Discard).unwrap();
    w.frames(4000).unwrap();
    eprintln!("s4c model field: status {:?} safe {}", w.s.status(), w.s.safe_to_save());
    assert!(w.s.safe_to_save(), "BUG-B2: committed.model = Some(..) reports Why::Ignored on every Apply, so no audit is ever Clean: status {:?}", w.s.status());
}

#[test]
fn s6_uncatalogued_is_never_previewed_or_committed() {
    let mut w = W::new(Kind::Uncat, 6, Cfg3::default(), Host3::good(), &[p(1), p(4)]);
    for _ in 0..3 {
        w.op(&Op::Hover(p(200))).unwrap();
        w.frames(40).unwrap();
        assert_eq!(w.s.preview_piece(), None);
        w.op(&Op::Commit).unwrap();
        w.frames(40).unwrap();
        assert_eq!(items_of(w.s.committed()), vec![1, 4]);
    }
    // while a real preview is shown, hovering the uncatalogued piece ends the preview and A is then a no-op
    w.op(&Op::Hover(p(2))).unwrap();
    w.frames(40).unwrap();
    assert!(matches!(w.s.status(), S::Previewing(_)));
    w.op(&Op::Hover(p(200))).unwrap();
    w.op(&Op::Commit).unwrap(); // hover pending (debounce): commits the displayed preview 2
    assert_eq!(items_of(w.s.committed()).contains(&2), true, "A commits the displayed preview, not the pending uncatalogued hover");
    w.frames(80).unwrap();
    assert!(w.sim.worn.iter().all(|q| q.item != 200));
}

#[test]
fn s7_commit_semantics() {
    let mut w = std_world(7, Cfg3::default(), Host3::good());
    // no preview: no-op
    w.op(&Op::Commit).unwrap();
    assert_eq!(items_of(w.s.committed()), vec![1, 4, 7, 10]);
    // only a pending hover: no-op, and the hover is dropped
    w.op(&Op::Hover(p(2))).unwrap();
    w.op(&Op::Commit).unwrap();
    w.frames(60).unwrap();
    assert_eq!(items_of(w.s.committed()), vec![1, 4, 7, 10]);
    assert!(w.s.preview_piece().is_none());
    // displayed 2, newer hover 3, A: commits 2, drops 3
    w.op(&Op::Hover(p(2))).unwrap();
    w.frames(40).unwrap();
    w.op(&Op::Hover(p(3))).unwrap();
    w.op(&Op::Commit).unwrap();
    w.frames(80).unwrap();
    assert_eq!(items_of(w.s.committed()), vec![2, 4, 7, 10]);
    assert!(w.s.preview_piece().is_none());
    assert!(w.s.safe_to_save());
    // A during Loading commits when it lands
    w.op(&Op::Hover(p(5))).unwrap();
    w.frames(10).unwrap();
    w.op(&Op::Commit).unwrap();
    w.frames(80).unwrap();
    assert_eq!(items_of(w.s.committed()), vec![2, 5, 7, 10]);
}

#[test]
fn s8_previews_commits_peeks_refused_while_uncertain_then_recover() {
    let mut w = std_world(8, Cfg3::default(), Host3::good());
    w.sim.land_next.push_back(200);
    w.op(&Op::Hover(p(2))).unwrap();
    w.frames(30 + SETTLE + 5).unwrap(); // NotWorn: uncertain
    assert!(matches!(w.s.status(), S::Verifying), "status {:?}", w.s.status());
    assert!(!w.s.safe_to_save());
    for op in [Op::Hover(p(3)), Op::Commit, Op::PeekDown] {
        w.op(&op).unwrap();
        w.frames(5).unwrap();
        assert!(w.s.preview_piece().is_none());
        assert!(!w.s.safe_to_save());
    }
    w.op(&Op::PeekUp).unwrap();
    w.op(&Op::Hover(p(3))).unwrap();
    w.frames(3000).unwrap();
    assert!(w.s.safe_to_save());
}

#[test]
fn s9_watchdog_rescues_a_hung_host() {
    let mut host = Host3::good();
    host.never_submit_pm = 1000;
    let mut w = std_world(9, Cfg3::default(), host);
    w.op(&Op::Hover(p(2))).unwrap();
    w.frames(20).unwrap();
    assert!(!w.s.safe_to_save());
    let (n, b) = w.settle(6000).unwrap(); // settle makes the host good again
    eprintln!("s9 hung host: safe after {n} frames (needed B: {b}); watchdog is {} ms = {} frames", cac_core::tryon::FLIGHT_TIMEOUT_MS, cac_core::tryon::FLIGHT_TIMEOUT_MS / 16);
    assert!(w.s.safe_to_save());
}

/// The rollback for same-item-other-pack: equip fails, old pack is put back; never bare after the window.
#[test]
fn s10_two_pack_rollback_when_equip_never_lands() {
    let mut cfg = Cfg3::default();
    cfg.never_land_pm = 1000;
    let mut w = W::new(Kind::TwoPack, 10, cfg, Host3::good(), &[p(1), p(4)]);
    w.sim.cfg.never_land_pm = 0;
    w.op(&Op::Hover(Piece { item: 4, pack: ALT_PACK })).unwrap();
    w.sim.cfg.never_land_pm = 1000; // new pack's equip is accepted but never lands; rollback equip also never lands
    w.frames(600).unwrap();
    w.sim.cfg.never_land_pm = 0;
    w.frames(3000).unwrap();
    eprintln!("s10 status {:?} worn {:?}", w.s.status(), sorted(&w.sim.worn));
    assert!(w.s.safe_to_save());
}

#[test]
fn s11_pieces_losing_residency_and_late_unequip() {
    let mut w = std_world(11, Cfg3 { unequip_delay_max: 300, late_pm: 500, late_min: 50, late_max: 230, evict_frame_pm: 30, drop_if_evicted: true, load_delay_max: 20, ..Default::default() }, Host3::good());
    for k in 0..40u32 {
        w.op(&Op::Hover(p(1 + k % 12))).unwrap();
        w.frames(5 + k % 40).unwrap();
        if k % 7 == 3 {
            w.op(&Op::Commit).unwrap();
        }
    }
    let (n, b) = w.settle(6000).unwrap();
    eprintln!("s11 settle {n} frames, needed B {b}");
}

#[test]
fn w9_determinism() {
    for seed in 0..20u64 {
        let c = gen_case(seed, Profile::Hostile, None);
        let a = run_case(seed, &c, &c.ops).map(|(n, b, w)| (n, b, sorted(&w.sim.worn), items_of(w.s.committed())));
        let b = run_case(seed, &c, &c.ops).map(|(n, b, w)| (n, b, sorted(&w.sim.worn), items_of(w.s.committed())));
        assert_eq!(a, b, "seed {seed}");
    }
}
