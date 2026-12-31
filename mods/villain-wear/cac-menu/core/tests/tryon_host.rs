//! The try-on session driven through the real engine, executor and a simulated game: delayed loading,
//! pieces that never load, rapid browsing, cancellation while loading, interruptions, and a randomised
//! run that checks the invariants the interface promises (the character is never undressed by browsing;
//! when everything has settled it wears exactly what was committed).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cac_core::{
    Appearance, Catalog, CancelHandle, Engine, Executor, Game, GameError, Gender, Interrupt, Outfit, Piece, Report, Request,
    ShowOutcome, Task, Ticket, TryOn, TryOnCommand as C, TryOnInput as I, TryOnStatus as S,
};

const BODY: u32 = 99; // a body piece: not in the catalog, never removable

/// A game where pieces take `delay[item]` polls to load, equip shows after one `worn()` call.
struct Sim {
    worn: Vec<Piece>,
    pending: Vec<(Piece, u32)>,
    delay: HashMap<u32, u32>,
    never: HashSet<u32>,
    polls: HashMap<u32, u32>,
    requested: Vec<u32>,
    log: Vec<String>,
    /// worn() polls before an equipped piece shows (default 1).
    settle_after: u32,
}

impl Sim {
    fn new(worn: &[u32]) -> Sim {
        Sim {
            worn: worn.iter().map(|&i| Piece::new(i)).collect(),
            pending: Vec::new(),
            delay: HashMap::new(),
            never: HashSet::new(),
            polls: HashMap::new(),
            requested: Vec::new(),
            log: Vec::new(),
            settle_after: 1,
        }
    }
    fn items(&self) -> Vec<u32> {
        let mut v: Vec<u32> = self.worn.iter().map(|p| p.item).collect();
        v.sort();
        v
    }
}

impl Game for Sim {
    fn body(&mut self) -> Result<Gender, GameError> {
        Ok(Gender::Female)
    }
    fn worn(&mut self) -> Result<Vec<Piece>, GameError> {
        let mut landed = Vec::new();
        self.pending.retain_mut(|(p, n)| {
            *n = n.saturating_sub(1);
            if *n == 0 {
                landed.push(*p);
            }
            *n > 0
        });
        self.worn.extend(landed);
        Ok(self.worn.clone())
    }
    fn request(&mut self, p: Piece) -> Result<(), GameError> {
        self.requested.push(p.item);
        self.log.push(format!("request {}", p.item));
        Ok(())
    }
    fn resident(&mut self, p: Piece) -> Result<bool, GameError> {
        if self.never.contains(&p.item) {
            return Ok(false);
        }
        let n = self.polls.entry(p.item).or_insert(0);
        *n += 1;
        Ok(*n > *self.delay.get(&p.item).unwrap_or(&0))
    }
    fn equip(&mut self, p: Piece) -> Result<(), GameError> {
        self.log.push(format!("equip {}", p.item));
        self.pending.push((p, self.settle_after));
        Ok(())
    }
    fn unequip(&mut self, item: u32) -> Result<(), GameError> {
        self.log.push(format!("unequip {item}"));
        self.worn.retain(|p| p.item != item);
        Ok(())
    }
}

/// hats 1-3, shoes 4-6, rings 7-9, glasses 10-12.
fn catalog() -> Arc<Catalog> {
    let mut t = String::new();
    for (cat, first) in [("hats", 1), ("shoes", 4), ("rings", 7), ("glasses", 10)] {
        for i in first..first + 3 {
            t.push_str(&format!("{i:x}\tU\t{cat}\tItem {i}\n")); // ids in the file are hex
        }
    }
    // 13 (0xd): a men's hat, refused on the simulated female body; it must never cost her the hat she wears.
    t.push_str("d\tM\thats\tMen's hat\n");
    Arc::new(Catalog::from_tsv(&t).unwrap())
}

fn look(items: &[u32]) -> Appearance {
    let mut a = Appearance::new();
    a.outfit = Outfit::from_pieces(items.iter().map(|&i| Piece::new(i)));
    a
}

struct World {
    session: TryOn,
    engine: Engine,
    ex: Executor<Task, Report>,
    sim: Sim,
    flights: HashMap<u64, (Ticket, CancelHandle)>,
    now: u64,
    catalog: Arc<Catalog>,
    /// Categories that were covered at the start; none may ever be bare while browsing.
    covered: Vec<&'static str>,
    bare_frames: u64,
    shows: u64,
    cancels: u64,
}

impl World {
    fn new(initial: &[u32], sim: Sim) -> World {
        let catalog = catalog();
        let mut sim = sim;
        sim.worn.push(Piece::new(BODY));
        let covered: Vec<&'static str> = initial
            .iter()
            .map(|&i| match (i - 1) / 3 {
                0 => "hats",
                1 => "shoes",
                2 => "rings",
                _ => "glasses",
            })
            .collect();
        World {
            session: TryOn::new(catalog.clone(), look(initial)),
            engine: Engine::new(catalog.clone()),
            ex: Executor::new(64, 2000, 4096),
            sim,
            flights: HashMap::new(),
            now: 0,
            catalog,
            covered,
            bare_frames: 0,
            shows: 0,
            cancels: 0,
        }
    }

    fn run(&mut self, cmds: Vec<C>) {
        for c in cmds {
            match c {
                C::Show { generation, look } => {
                    self.shows += 1;
                    let task = Task::new(Request::Apply(look));
                    let handle = task.cancel_handle();
                    match self.ex.submit(task) {
                        Ok(t) => {
                            self.flights.insert(generation, (t, handle));
                        }
                        Err(_) => {
                            let more = self.session.refused(generation, self.now);
                            self.run(more);
                        }
                    }
                }
                C::Cancel { generation } => {
                    self.cancels += 1;
                    if let Some((_, h)) = self.flights.get(&generation) {
                        h.cancel();
                    }
                }
                C::Prefetch(pieces) => {
                    for p in pieces {
                        let _ = self.sim.request(p);
                    }
                }
            }
        }
    }

    fn input(&mut self, i: I) {
        let c = self.session.input(i, self.now);
        self.run(c);
    }

    /// One frame: 16 ms, the debounce clock, one job step, completions, and the invariant check.
    fn frame(&mut self) {
        self.now += 16;
        let c = self.session.tick(self.now);
        self.run(c);
        let (engine, sim) = (&self.engine, &mut self.sim);
        self.ex.pump(1, |t| engine.step(sim, t));
        let gens: Vec<u64> = self.flights.keys().copied().collect();
        for generation in gens {
            let (ticket, _) = self.flights[&generation].clone();
            if let Some(o) = self.ex.take(ticket) {
                self.flights.remove(&generation);
                let outcome = ShowOutcome::from_job(&o);
                let more = self.session.completed(generation, outcome, self.now);
                self.run(more);
            }
        }
        // The invariant: browsing never leaves a covered category bare, and the body stays on.
        let items: Vec<u32> = self.sim.worn.iter().map(|p| p.item).collect();
        assert!(items.contains(&BODY), "body piece lost: {items:?} log {:?}", self.sim.log);
        for cat in &self.covered {
            let has = items.iter().any(|&i| self.catalog.get(i).is_some_and(|e| e.category == *cat));
            if !has {
                self.bare_frames += 1;
            }
            assert!(has, "category {cat} bare at {} ms: worn {items:?}; log {:?}", self.now, self.sim.log);
        }
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame();
        }
    }

    /// Runs frames until nothing is in flight and the session is idle (or `limit` frames).
    fn settle(&mut self, limit: usize) {
        for _ in 0..limit {
            self.frame();
            if self.flights.is_empty() && self.ex.pending() == 0 && matches!(self.session.status(), S::Idle) {
                return;
            }
        }
    }
}

#[test]
fn a_try_on_shows_after_the_piece_loads_and_the_old_one_stays_until_then() {
    let mut sim = Sim::new(&[1, 4]);
    sim.delay.insert(2, 30); // hat B takes 30 frames to load
    let mut w = World::new(&[1, 4], sim);
    w.input(I::Hover(Piece::new(2)));
    w.frames(9); // debounce (120 ms = 8 frames of 16 ms) passes
    assert!(matches!(w.session.status(), S::Loading(_)));
    w.frames(20);
    assert!(w.sim.items().contains(&1) && !w.sim.items().contains(&2), "hat A stays while B loads: {:?}", w.sim.items());
    w.settle(200);
    assert_eq!(w.session.status(), S::Previewing(Piece::new(2)));
    assert!(w.sim.items().contains(&2) && !w.sim.items().contains(&1));
    // B: back to the committed look.
    w.input(I::Discard);
    w.settle(200);
    assert_eq!(w.sim.items(), vec![1, 4, BODY]);
    assert!(w.session.safe_to_save());
}

#[test]
fn commit_keeps_it_and_the_character_wears_what_was_committed() {
    let mut sim = Sim::new(&[1, 4]);
    sim.delay.insert(5, 10);
    let mut w = World::new(&[1, 4], sim);
    w.input(I::Hover(Piece::new(5)));
    w.frames(10);
    w.input(I::Commit); // A while the shoes are still loading
    w.settle(300);
    assert!(w.session.committed().outfit.contains_item(5));
    assert_eq!(w.sim.items(), vec![1, 5, BODY]);
}

#[test]
fn cancelling_while_loading_never_touches_the_character() {
    let mut sim = Sim::new(&[1, 4]);
    sim.never.insert(2);
    let mut w = World::new(&[1, 4], sim);
    w.input(I::Hover(Piece::new(2)));
    w.frames(30); // loading a piece that never arrives
    w.input(I::Discard);
    w.settle(300);
    assert_eq!(w.sim.items(), vec![1, 4, BODY]);
    assert!(!w.sim.log.iter().any(|l| l.starts_with("unequip") || l.starts_with("equip")), "{:?}", w.sim.log);
    assert!(w.cancels >= 1);
}

#[test]
fn a_piece_that_never_loads_fails_the_card_and_keeps_the_look() {
    let mut sim = Sim::new(&[1, 4]);
    sim.never.insert(3);
    let mut w = World::new(&[1, 4], sim);
    w.input(I::Hover(Piece::new(3)));
    w.settle(800);
    assert_eq!(w.session.status(), S::Failed(Piece::new(3)));
    assert_eq!(w.sim.items(), vec![1, 4, BODY]);
    assert!(w.session.committed().outfit.contains_item(1));
}

#[test]
fn browsing_fast_through_a_slow_catalog_never_undresses_the_character() {
    let mut sim = Sim::new(&[1, 4, 7]);
    for i in 1..=12 {
        sim.delay.insert(i, 5 + (i * 7) % 40);
    }
    let mut w = World::new(&[1, 4, 7], sim);
    for round in 0..4 {
        for item in [2u32, 3, 5, 6, 8, 9, 2, 3, 5, 8] {
            w.input(I::Hover(Piece::new(item)));
            w.frames(3 + (round % 3) * 5); // hovers shorter (3 frames) and longer (13) than the debounce
        }
    }
    w.input(I::Interrupt(Interrupt::MenuClosed));
    w.settle(2000);
    assert_eq!(w.sim.items(), vec![1, 4, 7, BODY]);
    assert_eq!(w.bare_frames, 0);
    assert!(w.shows > 3);
}

#[test]
fn closing_the_menu_in_every_phase_restores_the_committed_look() {
    for phase_frames in [0usize, 3, 8, 15, 40, 120] {
        let mut sim = Sim::new(&[1, 4]);
        sim.delay.insert(2, 25);
        let mut w = World::new(&[1, 4], sim);
        w.input(I::Hover(Piece::new(2)));
        w.frames(phase_frames);
        w.input(I::Interrupt(Interrupt::MenuClosed));
        w.input(I::Interrupt(Interrupt::MenuClosed)); // twice
        w.settle(600);
        assert_eq!(w.sim.items(), vec![1, 4, BODY], "closed after {phase_frames} frames");
        assert!(w.session.safe_to_save());
    }
}

#[test]
fn a_save_during_a_preview_waits_until_the_character_is_restored() {
    let mut sim = Sim::new(&[1, 4]);
    sim.delay.insert(2, 5);
    let mut w = World::new(&[1, 4], sim);
    w.input(I::Hover(Piece::new(2)));
    w.settle(200);
    assert!(w.sim.items().contains(&2));
    w.input(I::Interrupt(Interrupt::Saving));
    let mut waited = 0;
    while !w.session.safe_to_save() {
        w.frame();
        waited += 1;
        assert!(waited < 300, "restore never finished");
    }
    // The moment the host is told it is safe, the character really wears the committed look.
    assert_eq!(w.sim.items(), vec![1, 4, BODY]);
}

#[test]
fn an_equip_that_lands_after_the_engines_timeout_is_found_and_reversed() {
    let mut sim = Sim::new(&[1, 4]);
    sim.settle_after = 700; // hat B appears on the character far later than the engine waits for it
    let mut w = World::new(&[1, 4], sim);
    w.input(I::Hover(Piece::new(2)));
    let mut saw_verifying = false;
    let mut verified_at = None;
    for f in 0..6000 {
        w.frame();
        if matches!(w.session.status(), S::Verifying) {
            saw_verifying = true;
            // While unverified, hovers are refused: no preview may appear.
            w.input(I::Hover(Piece::new(3)));
            assert_ne!(w.session.preview_piece(), Some(Piece::new(3)), "frame {f}");
        }
        if saw_verifying && w.session.safe_to_save() {
            verified_at = Some(f);
            break;
        }
    }
    assert!(saw_verifying, "the engine's NotWorn timeout must make the session uncertain");
    assert!(verified_at.is_some(), "never verified: {:?}", w.session.status());
    // The moment it is verified the character wears exactly the committed look: the late piece was found and reversed.
    assert_eq!(w.sim.items(), vec![1, 4, BODY], "log {:?}", w.sim.log);
    w.frames(1500);
    assert_eq!(w.sim.items(), vec![1, 4, BODY]);
}

#[test]
fn holding_x_flips_to_the_before_look_and_back() {
    let mut w = World::new(&[1, 4], Sim::new(&[1, 4]));
    w.input(I::Hover(Piece::new(2)));
    w.settle(300);
    assert_eq!(w.sim.items(), vec![2, 4, BODY]);
    w.input(I::PeekDown);
    w.frames(60);
    assert_eq!(w.sim.items(), vec![1, 4, BODY]);
    w.input(I::PeekUp);
    w.frames(60);
    assert_eq!(w.sim.items(), vec![2, 4, BODY]);
}

#[test]
fn prefetch_requests_reach_the_game_once_per_piece() {
    let mut w = World::new(&[1, 4], Sim::new(&[1, 4]));
    let page: Vec<Piece> = (1..=12).map(Piece::new).collect();
    for _ in 0..5 {
        w.input(I::Page(page.clone()));
        w.frames(2);
    }
    let mut r = w.sim.requested.clone();
    r.sort();
    // Eight at the first call, the next four at the second, then nothing more: every piece exactly once.
    assert_eq!(r, (1..=12).collect::<Vec<u32>>());
}

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() as usize) % n
    }
}

#[test]
fn randomised_sessions_keep_their_promises() {
    for seed in 1..=400u64 {
        let mut rng = Lcg(seed);
        let mut sim = Sim::new(&[1, 4, 7]);
        for i in 1..=13u32 {
            if rng.below(6) == 0 {
                sim.never.insert(i);
            } else {
                sim.delay.insert(i, rng.below(45) as u32);
            }
        }
        // What the character wears at the start is loaded by definition (it is on the character).
        for worn in [1u32, 4, 7] {
            sim.never.remove(&worn);
            sim.delay.insert(worn, 0);
        }
        let mut w = World::new(&[1, 4, 7], sim);
        let mut peeking = false;
        for _ in 0..260 {
            match rng.below(12) {
                0..=4 => w.input(I::Hover(Piece::new(1 + rng.below(13) as u32))),
                5 => w.input(I::HoverEnd),
                6 => w.input(I::Commit),
                7 => w.input(I::Discard),
                8 => {
                    peeking = !peeking;
                    w.input(if peeking { I::PeekDown } else { I::PeekUp });
                }
                9 => w.input(I::Page((1..=12).map(Piece::new).collect())),
                10 if rng.below(8) == 0 => w.input(I::Interrupt(Interrupt::MenuClosed)),
                _ => {}
            }
            w.frames(1 + rng.below(9));
        }
        w.input(I::PeekUp);
        w.input(I::Interrupt(Interrupt::MenuClosed));
        w.settle(6000);
        assert!(w.session.safe_to_save(), "seed {seed}: not settled, status {:?}", w.session.status());
        // Everything settled: the character wears exactly the committed pieces, no stale item applied.
        let mut want: Vec<u32> = w.session.committed().outfit.pieces().iter().map(|p| p.item).collect();
        want.push(BODY);
        want.sort();
        assert_eq!(w.sim.items(), want, "seed {seed}: log tail {:?}\nsession {:?}", &w.sim.log, format!("{:?}", w.session).split("committed:").nth(1).unwrap_or(""));
        assert_eq!(w.bare_frames, 0, "seed {seed}");
    }
}
