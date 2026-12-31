//! The host adapter (Studio) with a mock game: try-on end to end, timeouts, cancellation, late completions,
//! the save barrier, and measurement of the game's latencies.

use std::collections::HashSet;
use std::sync::Arc;

use cac_core::{
    Appearance, Catalog, Game, GameError, Gender, Interrupt, LatencyKind, Outfit, Piece, SaveGate, SaveWait, Studio, TryOnInput as I,
    TryOnStatus as S,
};

const BODY: u32 = 99;

struct Mock {
    worn: Vec<Piece>,
    pending: Vec<(Piece, u64)>, // lands when `clock` passes
    clock: u64,                 // frames
    never_load: HashSet<u32>,
    equip_lands_after: u64,
    fault_on_equip: bool,
    log: Vec<String>,
}

impl Mock {
    fn new(worn: &[u32]) -> Mock {
        let mut w: Vec<Piece> = worn.iter().map(|&i| Piece::new(i)).collect();
        w.push(Piece::new(BODY));
        Mock { worn: w, pending: vec![], clock: 0, never_load: HashSet::new(), equip_lands_after: 2, fault_on_equip: false, log: vec![] }
    }
    fn items(&self) -> Vec<u32> {
        let mut v: Vec<u32> = self.worn.iter().map(|p| p.item).collect();
        v.sort();
        v
    }
}

impl Game for Mock {
    fn body(&mut self) -> Result<Gender, GameError> {
        Ok(Gender::Female)
    }
    fn worn(&mut self) -> Result<Vec<Piece>, GameError> {
        let now = self.clock;
        let (landed, rest): (Vec<_>, Vec<_>) = self.pending.drain(..).partition(|(_, at)| *at <= now);
        self.pending = rest;
        self.worn.extend(landed.into_iter().map(|(p, _)| p));
        Ok(self.worn.clone())
    }
    fn request(&mut self, p: Piece) -> Result<(), GameError> {
        self.log.push(format!("request {}", p.item));
        Ok(())
    }
    fn resident(&mut self, p: Piece) -> Result<bool, GameError> {
        Ok(!self.never_load.contains(&p.item))
    }
    fn equip(&mut self, p: Piece) -> Result<(), GameError> {
        if self.fault_on_equip {
            return Err(GameError::Fault("boom"));
        }
        self.log.push(format!("equip {}", p.item));
        self.pending.push((p, self.clock + self.equip_lands_after));
        Ok(())
    }
    fn unequip(&mut self, item: u32) -> Result<(), GameError> {
        self.log.push(format!("unequip {item}"));
        self.worn.retain(|p| p.item != item);
        Ok(())
    }
}

fn catalog() -> Arc<Catalog> {
    Arc::new(Catalog::from_tsv("1\tU\thats\tA\n2\tU\thats\tB\n3\tU\thats\tC\n4\tU\tshoes\tD\n5\tU\tshoes\tE\n").unwrap())
}

fn look(items: &[u32]) -> Appearance {
    let mut a = Appearance::new();
    a.outfit = Outfit::from_pieces(items.iter().map(|&i| Piece::new(i)));
    a
}

struct Rig {
    st: Studio,
    g: Mock,
    now: u64,
}

impl Rig {
    fn new(items: &[u32]) -> Rig {
        Rig { st: Studio::new(catalog(), look(items)), g: Mock::new(items), now: 0 }
    }
    fn frame(&mut self) {
        self.now += 16;
        self.g.clock += 1;
        self.st.frame(&mut self.g, self.now);
    }
    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame();
        }
    }
    fn hover(&mut self, item: u32) {
        self.st.input(I::Hover(Piece::new(item)), self.now);
    }
    /// Frames until `f` holds (or fail).
    fn until(&mut self, what: &str, limit: usize, f: impl Fn(&Rig) -> bool) {
        for _ in 0..limit {
            if f(self) {
                return;
            }
            self.frame();
        }
        panic!("never: {what}; status {:?}, worn {:?}, log {:?}", self.st.status(), self.g.items(), self.g.log);
    }
}

#[test]
fn hover_try_on_commit_and_discard_end_to_end() {
    let mut r = Rig::new(&[1, 4]);
    r.hover(2);
    r.until("previewing", 200, |r| r.st.status() == S::Previewing(Piece::new(2)));
    assert_eq!(r.g.items(), vec![2, 4, BODY]);
    r.st.input(I::Commit, r.now);
    assert!(r.st.committed().outfit.contains_item(2));
    // A second try-on, then B restores.
    r.hover(3);
    r.until("previewing 3", 200, |r| r.st.status() == S::Previewing(Piece::new(3)));
    r.st.input(I::Discard, r.now);
    r.until("restored", 300, |r| r.g.items() == vec![2, 4, BODY] && r.st.status() == S::Idle);
}

#[test]
fn the_old_piece_stays_until_the_new_one_is_confirmed_and_a_slow_load_never_undresses() {
    let mut r = Rig::new(&[1, 4]);
    r.g.equip_lands_after = 40;
    r.hover(2);
    for _ in 0..120 {
        r.frame();
        assert!(r.g.items().contains(&1) || r.g.items().contains(&2), "hat category bare: {:?}", r.g.items());
    }
    r.until("shown", 300, |r| r.st.status() == S::Previewing(Piece::new(2)));
}

#[test]
fn cancelling_while_a_piece_is_loading_changes_nothing() {
    let mut r = Rig::new(&[1, 4]);
    r.g.never_load.insert(2);
    r.hover(2);
    r.frames(60);
    assert!(matches!(r.st.status(), S::Loading(_)));
    r.st.input(I::Discard, r.now);
    r.frames(400);
    assert_eq!(r.g.items(), vec![1, 4, BODY]);
    assert!(!r.g.log.iter().any(|l| l.starts_with("equip") || l.starts_with("unequip")), "{:?}", r.g.log);
    assert!(r.st.session().safe_to_save());
}

#[test]
fn an_equip_that_never_shows_goes_uncertain_and_the_save_barrier_waits_for_verification() {
    let mut r = Rig::new(&[1, 4]);
    r.g.equip_lands_after = 600; // far past the engine's 180-frame wait
    r.hover(2);
    r.until("uncertain", 400, |r| r.st.status() == S::Verifying);
    assert!(r.st.status().label().is_some(), "the player is told something plain is going on");
    // A save is asked for: it must wait.
    match r.st.request_save(&mut r.g, r.now) {
        SaveGate::Wait(_) => {}
        SaveGate::Go(_) => panic!("saved while unverified"),
    }
    r.st.abort_save();
    // Eventually verified, with the late piece found and reversed: only then Go.
    let mut token = None;
    for _ in 0..3000 {
        r.frame();
        if let SaveGate::Go(t) = r.st.request_save(&mut r.g, r.now) {
            token = Some(t);
            break;
        }
        r.st.abort_save();
    }
    let token = token.expect("never verified");
    assert_eq!(r.g.items(), vec![1, 4, BODY], "log {:?}", r.g.log);
    assert!(r.st.end_save(token));
}

#[test]
fn a_piece_that_landed_late_is_caught_by_the_worn_list_at_the_save_boundary() {
    let mut r = Rig::new(&[1, 4]);
    r.hover(3);
    r.until("shown", 200, |r| r.st.status() == S::Previewing(Piece::new(3)));
    r.st.input(I::Discard, r.now);
    r.until("restored", 400, |r| r.st.status() == S::Idle);
    // Something puts a hat on behind the session's back (a late equip of a dropped request).
    r.g.worn.push(Piece::new(2));
    assert!(r.st.session().safe_to_save(), "the session believes it is fine: it has no way to know");
    match r.st.request_save(&mut r.g, r.now) {
        SaveGate::Wait(SaveWait::Mismatch) => {}
        other => panic!("{other:?}"),
    }
    assert!(!r.st.session().safe_to_save());
}

#[test]
fn a_token_blocks_every_game_request_until_the_save_ends() {
    let mut r = Rig::new(&[1, 4]);
    let SaveGate::Go(token) = r.st.request_save(&mut r.g, r.now) else { panic!("clean start must be savable") };
    r.hover(2);
    r.st.input(I::Commit, r.now);
    r.frames(60);
    assert_eq!(r.g.items(), vec![1, 4, BODY], "no wardrobe operation may interleave with a save");
    assert!(r.g.log.is_empty(), "{:?}", r.g.log);
    assert!(r.st.end_save(token));
    // After the save, previews work again.
    r.hover(2);
    r.until("previewing", 200, |r| r.st.status() == S::Previewing(Piece::new(2)));
}

#[test]
fn a_late_result_during_a_save_invalidates_the_token() {
    // Drive the session directly: a request dropped by a loading screen finishes while a save is in progress.
    use cac_core::{ShowOutcome, TryOn, TryOnCommand as C};
    let mut s = TryOn::new(catalog(), look(&[1, 4]));
    s.input(I::Hover(Piece::new(2)), 0);
    let generation = match &s.tick(120)[0] {
        C::Show { generation, .. } => *generation,
        c => panic!("{c:?}"),
    };
    s.input(I::Interrupt(Interrupt::Loading), 200); // drops the request
    // The restore of the committed look after the loading screen runs and finishes.
    for c in s.input(I::Resume, 300) {
        if let C::Show { generation, .. } = c {
            s.completed(generation, ShowOutcome::Applied, 400);
        }
    }
    let worn = [Piece::new(1), Piece::new(4)];
    let (gate, _) = s.request_save(&worn, 500);
    let SaveGate::Go(token) = gate else { panic!("not savable: {:?}", s.status()) };
    s.completed(generation, ShowOutcome::Applied, 30_010); // the dropped hover request lands during the save
    assert!(!s.end_save(token), "the save may have captured a wrong look: it must be repeated");
    assert!(!s.safe_to_save());
}

#[test]
fn a_fault_switches_the_studio_off_and_nothing_more_reaches_the_game() {
    let mut r = Rig::new(&[1, 4]);
    r.g.fault_on_equip = true;
    r.hover(2);
    r.frames(80);
    assert!(r.st.is_off());
    assert_eq!(r.st.status(), S::Faulted);
    let before = r.g.log.len();
    r.hover(3);
    r.frames(80);
    assert_eq!(r.g.log.len(), before, "no further game call after a fault");
    assert!(matches!(r.st.request_save(&mut r.g, r.now), SaveGate::Wait(SaveWait::Faulted)));
}

#[test]
fn latencies_are_recorded_for_calibrating_the_grace_period() {
    let mut r = Rig::new(&[1, 4]);
    r.g.equip_lands_after = 6;
    r.hover(2);
    r.until("shown", 200, |r| r.st.status() == S::Previewing(Piece::new(2)));
    r.st.input(I::Discard, r.now);
    r.until("idle", 300, |r| r.st.status() == S::Idle);
    let l = r.st.latencies();
    assert!(l.iter().any(|x| x.kind == LatencyKind::EquipToWorn && x.item == 2 && (4..=10).contains(&x.frames)), "{l:?}");
    assert!(l.iter().any(|x| x.kind == LatencyKind::RemoveToAbsent));
    assert!(l.iter().any(|x| x.kind == LatencyKind::Load));
}

#[test]
fn prefetch_reaches_the_game_a_few_per_frame() {
    let mut r = Rig::new(&[1, 4]);
    r.st.input(I::Page((1..=5).map(Piece::new).collect()), r.now);
    r.frames(1);
    assert_eq!(r.g.log.iter().filter(|l| l.starts_with("request")).count(), 2);
    r.frames(5);
    assert_eq!(r.g.log.iter().filter(|l| l.starts_with("request")).count(), 5);
}

#[test]
fn a_save_asked_during_a_preview_restores_first_and_only_then_goes() {
    let mut r = Rig::new(&[1, 4]);
    r.hover(2);
    r.until("shown", 200, |r| r.st.status() == S::Previewing(Piece::new(2)));
    let first = r.st.request_save(&mut r.g, r.now);
    assert!(matches!(first, SaveGate::Wait(_)), "{first:?}");
    let mut token = None;
    for _ in 0..400 {
        r.frame();
        if let SaveGate::Go(t) = r.st.request_save(&mut r.g, r.now) {
            token = Some(t);
            break;
        }
    }
    let token = token.expect("restore never finished");
    assert_eq!(r.g.items(), vec![1, 4, BODY], "the character wears the committed look at the moment of the save");
    assert!(r.st.end_save(token));
}

#[test]
fn status_labels_are_plain_words() {
    for s in [S::Loading(Piece::new(1)), S::Restoring, S::Verifying, S::Unverified, S::RestoreFailed, S::Faulted, S::Saving, S::Suspended, S::Peeking] {
        let l = s.label().expect("has a label");
        assert!(!l.to_lowercase().contains("queue") && !l.to_lowercase().contains("generation") && !l.contains("0x"), "{l}");
    }
    assert!(S::Idle.label().is_none());
}
