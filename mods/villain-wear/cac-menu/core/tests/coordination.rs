//! The two restorers side by side: a failing appearance side must not stop the world from being restored, a failing
//! world side must not touch the committed look, and a model change reaches both.

use std::collections::BTreeMap;
use std::sync::Arc;

use cac_core::coordination::{appearance_input_for, world_interrupt_for};
use cac_core::{
    Appearance, Availability, CameraMode, Catalog, Facet, FacetValue, Game, GameError, GateInfo, Gender, Interrupt, MemoryRecordStore, Outfit, Piece, Pose, StudioConfig, StudioEvent,
    StudioWorld, TryOnInput, TryOnStatus, Studio, World, WorldError, WorldInput, WorldInterrupt, WorldPhase, WorldSubject, Environment,
};

struct DeadGame; // every appearance operation fails
impl Game for DeadGame {
    fn body(&mut self) -> Result<Gender, GameError> {
        Err(GameError::Fault("down"))
    }
    fn worn(&mut self) -> Result<Vec<Piece>, GameError> {
        Err(GameError::Fault("down"))
    }
    fn request(&mut self, _: Piece) -> Result<(), GameError> {
        Err(GameError::Fault("down"))
    }
    fn resident(&mut self, _: Piece) -> Result<bool, GameError> {
        Err(GameError::Fault("down"))
    }
    fn equip(&mut self, _: Piece) -> Result<(), GameError> {
        Err(GameError::Fault("down"))
    }
    fn unequip(&mut self, _: u32) -> Result<(), GameError> {
        Err(GameError::Fault("down"))
    }
}

struct W {
    vals: BTreeMap<Facet, FacetValue>,
    subject: WorldSubject,
    fail_all_writes: bool,
}

fn pose(x: f32) -> Pose {
    Pose { pos: [x, 1.0, 2.0], heading: 0.5 }
}

impl W {
    fn new() -> W {
        let mut vals = BTreeMap::new();
        vals.insert(Facet::Pose, FacetValue::Pose(pose(10.0)));
        vals.insert(Facet::Clock, FacetValue::Clock { frozen: false, hour: 9, minute: 0, second: 0 });
        vals.insert(Facet::Weather, FacetValue::Weather { id: 2, locked: false });
        vals.insert(Facet::Entities, FacetValue::Entities { frozen: false, population_stopped: false });
        vals.insert(Facet::Input, FacetValue::Input { blocked: false });
        vals.insert(Facet::Camera, FacetValue::Camera(CameraMode::Gameplay));
        W { vals, subject: WorldSubject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 1 }, fail_all_writes: false }
    }
}

impl World for W {
    fn subject(&mut self) -> Result<WorldSubject, WorldError> {
        Ok(self.subject)
    }
    fn read(&mut self, f: Facet) -> Result<FacetValue, WorldError> {
        Ok(self.vals[&f])
    }
    fn write(&mut self, v: FacetValue) -> Result<(), WorldError> {
        if self.fail_all_writes {
            return Err(WorldError::Refused("no"));
        }
        self.vals.insert(v.facet(), v);
        Ok(())
    }
    fn gate_info(&mut self) -> Result<GateInfo, WorldError> {
        Ok(GateInfo { player_present: Some(true), paused: Some(false), in_vehicle: Some(false), wanted_stars: Some(0), health_fraction: Some(1.0), loading: Some(false), cutscene: Some(false), mission: Some(false), interior_transition: Some(false), phone_open: Some(false), swimming: Some(false), ragdoll: Some(false) })
    }
}

fn config() -> StudioConfig {
    StudioConfig { weather_clear_id: Some(0), studio_pose: Some(pose(500.0)), camera: None, availability: |_| Availability::Available }
}

fn open_world(w: &mut W, store: &mut MemoryRecordStore) -> StudioWorld {
    let mut sw = StudioWorld::new(config());
    let _ = sw.input(WorldInput::Open(Environment::CharacterStudio), w, store, 1000);
    for i in 0..40 {
        let _ = sw.input(WorldInput::Tick, w, store, 1016 + i * 16);
    }
    assert_eq!(sw.phase(), WorldPhase::Active);
    sw
}

fn close_world(sw: &mut StudioWorld, w: &mut W, store: &mut MemoryRecordStore) {
    let _ = sw.input(WorldInput::Close, w, store, 3000);
    for i in 0..40 {
        let _ = sw.input(WorldInput::Tick, w, store, 3016 + i * 16);
    }
}

fn appearance() -> (Studio, Arc<Catalog>) {
    let catalog = Arc::new(Catalog::from_tsv("1\tU\thats\tA\n2\tU\thats\tB\n").unwrap());
    let mut look = Appearance::new();
    look.outfit = Outfit::from_pieces([Piece::new(1)]);
    (Studio::new(catalog.clone(), look), catalog)
}

#[test]
fn a_dead_appearance_side_does_not_stop_the_world_from_being_restored() {
    let mut w = W::new();
    let mut store = MemoryRecordStore::default();
    let mut sw = open_world(&mut w, &mut store);
    // the appearance side is hopeless: every game call fails, it faults
    let (mut look, _) = appearance();
    let mut dead = DeadGame;
    look.input(TryOnInput::Hover(Piece::new(2)), 1000);
    for t in 0..120 {
        look.frame(&mut dead, 1000 + t * 16);
    }
    look.input(TryOnInput::Interrupt(Interrupt::Fault), 4000);
    // the world still comes home
    close_world(&mut sw, &mut w, &mut store);
    assert_eq!(sw.phase(), WorldPhase::Closed);
    assert_eq!(w.vals[&Facet::Pose], FacetValue::Pose(pose(10.0)));
    assert_eq!(w.vals[&Facet::Clock], FacetValue::Clock { frozen: false, hour: 9, minute: 0, second: 0 });
    assert!(store.rec.is_none());
}

#[test]
fn a_failing_world_side_never_touches_the_committed_look() {
    let mut w = W::new();
    let mut store = MemoryRecordStore::default();
    let mut sw = open_world(&mut w, &mut store);
    let (look, _) = appearance();
    let committed = look.committed().clone();
    // every restore write fails: the world side is stuck Failed
    w.fail_all_writes = true;
    close_world(&mut sw, &mut w, &mut store);
    assert_ne!(sw.phase(), WorldPhase::Closed, "it could not restore");
    assert_eq!(look.committed(), &committed, "the committed appearance is exactly as it was");
    assert!(look.status() != TryOnStatus::Faulted, "and the appearance side is not faulted by it");
    assert!(world_interrupt_for(Interrupt::Fault).is_none(), "an appearance fault is not a world fault");
    assert!(appearance_input_for(&StudioEvent::Off("boom".into())).is_none(), "a world fault is not an appearance fault");
}

#[test]
fn a_model_change_reaches_the_appearance_side_and_restores_the_world() {
    let mut w = W::new();
    let mut store = MemoryRecordStore::default();
    let mut sw = open_world(&mut w, &mut store);
    // the player became another model while the studio was open
    w.subject = WorldSubject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 2 };
    let mut events = Vec::new();
    for i in 0..40 {
        events.extend(sw.input(WorldInput::Tick, &mut w, &mut store, 2000 + i * 16));
    }
    assert!(events.contains(&StudioEvent::SubjectChanged), "{events:?}");
    let told: Vec<TryOnInput> = events.iter().filter_map(appearance_input_for).collect();
    assert_eq!(told, vec![TryOnInput::Interrupt(Interrupt::ModelChanged)]);
    assert!(sw.save_allowed() || sw.phase() != WorldPhase::Active, "the world is no longer staged under the old subject");
    // and the other direction: the appearance side's own interrupts map onto world interrupts
    assert_eq!(world_interrupt_for(Interrupt::Loading), Some(WorldInterrupt::LoadingScreen));
    assert_eq!(world_interrupt_for(Interrupt::Saving), Some(WorldInterrupt::SaveStarting));
    assert_eq!(world_interrupt_for(Interrupt::ModelChanged), Some(WorldInterrupt::ModelChanged));
    assert_eq!(world_interrupt_for(Interrupt::MenuClosed), Some(WorldInterrupt::MenuShutdown));
}

#[test]
fn the_appearance_revalidates_for_the_new_body_after_a_model_change() {
    // the host sanitises the committed look for the new body; a piece for the other body is set aside, not applied
    let catalog = Arc::new(Catalog::from_tsv("1\tF\thats\tFemale hat\n2\tM\thats\tMale hat\n").unwrap());
    let mut look = Appearance::new();
    look.outfit = Outfit::from_pieces([Piece::new(1), Piece::new(2)]);
    let for_male = look.wearable(&catalog, Gender::Male);
    let items: Vec<u32> = for_male.outfit.pieces().iter().map(|p| p.item).collect();
    assert_eq!(items, vec![2], "the female hat is not applied to a male body");
}
