//! `studio_host`: the one function the DLL's UI thread calls each tick, driven against the REAL core machine over a counting
//! mock world. It must never open a session, write the world, force `studio_active`, claim a camera as applied, or let a
//! model Apply or Switch back reach anything but a bounded log line and "Not available: live game operations are disabled".

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use cac_core::models::Protagonist as MP;
use cac_core::presenter::Protagonist;
use cac_core::{
    Availability, CameraMode, Catalog, Environment, Facet, FacetValue, Gender, GateInfo, MemoryRecordStore, ModelCatalog, Pose, RecordStore, RecoverOutcome, StudioConfig, StudioWorld, World,
    WorldError, WorldInput, WorldPhase, WorldSubject, VICKI_KEY,
};
use cac_ui::app::{App, Input};
use cac_ui::canvas::Canvas;
use cac_ui::keymap::{self, CamKeyTracker, CAMERA_KEYS};
use cac_ui::mock::MockBackend;
use cac_ui::model_browser::Target as BT;
use cac_ui::studio_bridge::{check_entry, AVAILABILITY_NOT_ASSESSED};
use cac_ui::studio_host::{CameraReadBack, HostWorld, StudioHost, ASSESS_EVERY_MS, LIVE_OPS_DISABLED, LOG_MAX};
use cac_ui::studio_panel::Target as PT;
use cac_ui::text::Text;
use cac_ui::world_status::{FacetAvail, PhaseView};

fn calm() -> GateInfo {
    GateInfo {
        player_present: Some(true),
        paused: Some(false),
        in_vehicle: Some(false),
        wanted_stars: Some(0),
        health_fraction: Some(1.0),
        loading: Some(false),
        cutscene: Some(false),
        mission: Some(false),
        interior_transition: Some(false),
        phone_open: Some(false),
        swimming: Some(false),
        ragdoll: Some(false),
    }
}

fn originals() -> BTreeMap<Facet, FacetValue> {
    let mut v = BTreeMap::new();
    v.insert(Facet::Pose, FacetValue::Pose(Pose { pos: [100.0, 200.0, 30.0], heading: 1.0 }));
    v.insert(Facet::Clock, FacetValue::Clock { frozen: false, hour: 8, minute: 30, second: 0 });
    v.insert(Facet::Weather, FacetValue::Weather { id: 3, locked: false });
    v.insert(Facet::Entities, FacetValue::Entities { frozen: false, population_stopped: false });
    v.insert(Facet::Input, FacetValue::Input { blocked: false });
    v.insert(Facet::Camera, FacetValue::Camera(CameraMode::Gameplay));
    v
}

fn cfg() -> StudioConfig {
    StudioConfig {
        weather_clear_id: Some(0),
        studio_pose: Some(Pose { pos: [500.0, 500.0, 50.0], heading: 0.0 }),
        camera: Some(CameraMode::Studio { pos: [1.0, 2.0, 3.0], target: [4.0, 5.0, 6.0], fov_deg: 40.0 }),
        availability: |_| Availability::Available,
    }
}

/// A world that counts every read and write, so a test can prove what the glue touched.
struct W {
    vals: BTreeMap<Facet, FacetValue>,
    reads: Rc<Cell<usize>>,
    writes: Rc<Cell<usize>>,
    gates: GateInfo,
}

impl World for W {
    fn subject(&mut self) -> Result<WorldSubject, WorldError> {
        Ok(WorldSubject { protagonist: cac_core::WorldProtagonist::Lucia, model_key: 10 })
    }
    fn read(&mut self, f: Facet) -> Result<FacetValue, WorldError> {
        self.reads.set(self.reads.get() + 1);
        Ok(self.vals[&f])
    }
    fn write(&mut self, v: FacetValue) -> Result<(), WorldError> {
        self.writes.set(self.writes.get() + 1);
        self.vals.insert(v.facet(), v);
        Ok(())
    }
    fn gate_info(&mut self) -> Result<GateInfo, WorldError> {
        Ok(self.gates.clone())
    }
}

struct Bed {
    sw: StudioWorld,
    w: W,
    store: MemoryRecordStore,
    reads: Rc<Cell<usize>>,
    writes: Rc<Cell<usize>>,
    host: StudioHost,
    app: App,
    cv: Canvas,
    mouse: Option<(f32, f32)>,
    t: u64,
}

const MODELS: &str = "# c\n\
    0x63073d1ee4a0783a\tcs_vicki\tVicki\tped\tnpc\tkerosene,menyoo\n\
    0x6b13b6b43f959856\tplayer_story000_00\tLucia\tplayer\tplayer\tkerosene,menyoo\n\
    0xfbf1dae41545b75d\tplayer_story000_01\tJason\tplayer\tplayer\tmenyoo\n\
    0x0000000000000045\tcs_zed\tZed\tped\tnpc\tmenyoo\n";

fn bed() -> Bed {
    let (reads, writes) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let catalog = Arc::new(Catalog::from_tsv("1\tU\tHats & Caps\tAlpha Hat\n6\tU\tJackets & Coats\tDenim Jacket\n").unwrap());
    let mut backend = MockBackend::new(catalog, &[6], Gender::Female);
    backend.game_mut().slow = false;
    let mut app = App::new(Box::new(backend), Text::embedded().expect("font"), Gender::Female);
    app.set_model_catalog(&ModelCatalog::from_tsv(MODELS).unwrap());
    let mut b = Bed {
        sw: StudioWorld::new(cfg()),
        w: W { vals: originals(), reads: reads.clone(), writes: writes.clone(), gates: calm() },
        store: MemoryRecordStore::default(),
        reads,
        writes,
        host: StudioHost::new(),
        app,
        cv: Canvas::new(1280, 720),
        mouse: None,
        t: 10_000,
    };
    b.frame();
    b
}

impl Bed {
    fn frame(&mut self) {
        let i = Input { mouse: self.mouse, dt_ms: 16, ..Input::default() };
        self.app.frame(&i, &mut self.cv);
    }
    fn click_at(&mut self, p: (f32, f32)) {
        self.mouse = Some(p);
        let i = Input { mouse: self.mouse, dt_ms: 16, click: true, ..Input::default() };
        self.app.frame(&i, &mut self.cv);
        self.mouse = None;
        self.frame();
    }
    fn tick(&mut self, camera: Option<CameraReadBack>) -> cac_ui::studio_host::HostReport {
        self.t += 100;
        let t = self.t;
        let r = self.host.tick(&mut self.app, Some(HostWorld { sw: &mut self.sw, world: &mut self.w, store: &mut self.store }), camera, t);
        self.frame();
        r
    }
    fn tick_at(&mut self, t: u64) -> cac_ui::studio_host::HostReport {
        self.t = t;
        self.host.tick(&mut self.app, Some(HostWorld { sw: &mut self.sw, world: &mut self.w, store: &mut self.store }), None, t)
    }
    fn tick_no_world(&mut self) -> cac_ui::studio_host::HostReport {
        self.t += 100;
        let t = self.t;
        let r = self.host.tick(&mut self.app, None, None, t);
        self.frame();
        r
    }
    fn machine(&mut self, i: WorldInput) {
        self.t += 100;
        let t = self.t;
        self.sw.input(i, &mut self.w, &mut self.store, t);
    }
}

// ---- without a world ---------------------------------------------------------------------------------------------------

#[test]
fn without_a_world_facets_are_not_assessed_entry_is_refused_and_nothing_is_claimed() {
    let mut b = bed();
    b.app.set_studio_active(true); // a stale "active" is switched off, never kept
    let rep = b.tick_no_world();
    assert_eq!(rep.refused_model_ops, 0);
    let v = b.app.world_status();
    assert_eq!(v.phase, PhaseView::Closed);
    assert_eq!(v.facets.len(), 6);
    for f in &v.facets {
        assert_eq!(f.availability, FacetAvail::Unverified(AVAILABILITY_NOT_ASSESSED.to_string()), "{:?}", f.facet);
        assert!(f.actual.is_none() && f.original.is_none() && f.studio.is_none());
    }
    assert!(v.refusal.is_some(), "game state was never sampled: entry is refused (fail closed)");
    assert!(!b.app.studio_active());
    assert!(!b.app.camera_applied());
    assert_eq!(b.reads.get() + b.writes.get(), 0, "no world was touched: there is none");
    // Current Location is the only available environment, as in core
    let locks = &v.env_availability;
    assert!(locks.iter().any(|(e, l)| *e == Environment::CurrentLocation && l.is_none()));
    assert!(locks.iter().filter(|(e, _)| *e != Environment::CurrentLocation).all(|(_, l)| l.is_some()));
}

#[test]
fn the_character_screen_offers_the_studio_entry_only_after_the_host_enabled_it() {
    let mut b = bed();
    assert!(!b.app.studio_entry_enabled(), "off by default: without a host the entry is not offered");
    b.tick_no_world();
    assert!(b.app.studio_entry_enabled());
    // the entry opens the panel (a view change only)
    let p = b.app.tab_pos(cac_ui::app::Tab::Character);
    b.click_at(p);
    let e = b.app.ctl_pos(cac_ui::app::Ctl::Studio).expect("the Studio entry is laid out");
    b.click_at(e);
    assert!(b.app.studio_panel_open() && !b.app.model_browser_open());
}

// ---- with the adapter's machine ----------------------------------------------------------------------------------------------

#[test]
fn a_tick_reads_only_assesses_at_most_once_a_second_and_never_opens_or_writes() {
    let mut b = bed();
    let rep = b.tick(None);
    assert_eq!(rep.refused_model_ops, 0);
    assert_eq!(b.sw.phase(), WorldPhase::Closed);
    assert_eq!(b.writes.get(), 0);
    let first = b.reads.get();
    assert!(first >= 6, "availability was assessed by reads: {first}");
    let v = b.app.world_status().clone();
    assert_eq!(v.facets.len(), 6);
    assert!(v.facets.iter().all(|f| matches!(f.availability, FacetAvail::Unverified(_) | FacetAvail::Unsupported(_))), "a read is never `Available`");
    // many ticks inside the interval do not read again
    let t0 = b.t;
    for k in 1..8 {
        b.tick_at(t0 + 100 * k);
    }
    assert_eq!(b.reads.get(), first, "throttled");
    b.tick_at(t0 + ASSESS_EVERY_MS + 1);
    assert!(b.reads.get() > first, "and read again after the interval");
    // the entry decision is core's own on the world's gate information
    let expect = check_entry(Some(&calm()), Environment::CurrentLocation, None, |e: Environment| e.availability());
    assert_eq!(b.app.world_status().entry_available, expect.available);
    assert_eq!(b.app.world_status().refusal, expect.refusal);
    assert_eq!(b.writes.get(), 0);
    assert_eq!(b.sw.phase(), WorldPhase::Closed, "no Open was sent");
    assert!(b.store.load().unwrap().is_none(), "nothing was saved");
}

#[test]
fn studio_active_follows_the_real_phase_and_is_never_forced() {
    let mut b = bed();
    b.app.set_studio_active(true);
    b.tick(None);
    assert!(!b.app.studio_active(), "Closed: a forced true is undone by the next tick");
    // a real session (opened by the TEST, as the DLL never does): the UI follows the phase
    b.machine(WorldInput::Open(Environment::CurrentLocation));
    for _ in 0..14 {
        b.machine(WorldInput::Tick);
    }
    assert_eq!(b.sw.phase(), WorldPhase::Active);
    b.tick(None);
    assert!(b.app.studio_active(), "Active phase turns the camera controls on");
    assert_eq!(b.app.world_status().phase, PhaseView::Active);
    // the same tick without a world never keeps it on
    b.tick_no_world();
    assert!(!b.app.studio_active());
    b.tick(None);
    assert!(b.app.studio_active());
    b.machine(WorldInput::Close);
    for _ in 0..14 {
        b.machine(WorldInput::Tick);
    }
    b.tick(None);
    assert!(!b.app.studio_active(), "left: off again");
}

#[test]
fn the_camera_is_applied_only_on_a_confirming_read_back_and_never_sticks() {
    let mut b = bed();
    b.tick(None);
    assert!(!b.app.camera_applied(), "no read-back path today: requested");
    b.tick(Some(CameraReadBack { matches_request: false }));
    assert!(!b.app.camera_applied());
    b.tick(Some(CameraReadBack { matches_request: true }));
    assert!(b.app.camera_applied());
    b.tick(None);
    assert!(!b.app.camera_applied(), "a missing read-back withdraws the claim");
    b.app.set_camera_applied(true);
    b.tick_no_world();
    assert!(!b.app.camera_applied());
}

#[test]
fn the_camera_key_hint_comes_from_the_real_key_map() {
    let mut b = bed();
    b.tick(None);
    let h = keymap::camera_key_hint();
    assert_eq!(h, "Numpad 4 6 8 2 orbit, Numpad + - zoom");
    // the app's hint line carries it (keyboard and pad, camera buttons not focused)
    b.app.set_studio_active(true);
    assert!(cac_ui::camera_ui::hint_for(cac_ui::camera_ui::HintFor::Pad, Some(&h)).contains("Numpad 4 6 8 2 orbit"));
    // every key named in the hint is acted on by the tracker, and every key the tracker acts on is named
    let mut named = 0;
    for (vk, label, what) in CAMERA_KEYS {
        assert!(keymap::is_camera_vk(vk), "{label}");
        let mut t = CamKeyTracker::default();
        t.apply(vk, true);
        assert_ne!(t.keys(), CamKeyTracker::default().keys(), "{label} ({what}) is not acted on");
        assert!(h.contains(label));
        named += 1;
    }
    assert_eq!(named, 6);
    for vk in 0u16..=255 {
        if keymap::is_camera_vk(vk) {
            assert!(CAMERA_KEYS.iter().any(|k| k.0 == vk), "{vk:#x} is a camera key the hint does not name");
        }
    }
}

// ---- recovery ----------------------------------------------------------------------------------------------------------------------

fn crashed_required(b: &mut Bed) {
    b.machine(WorldInput::Open(Environment::CurrentLocation));
    for _ in 0..14 {
        b.machine(WorldInput::Tick);
    }
    assert_eq!(b.sw.phase(), WorldPhase::Active);
    // the process "died": the world and the record remain, the machine is new; the game changed a facet meanwhile
    b.sw = StudioWorld::new(cfg());
    b.w.vals.insert(Facet::Entities, FacetValue::Entities { frozen: true, population_stopped: false });
    b.t += 1000;
    let t = b.t;
    assert!(matches!(b.sw.recover(&mut b.w, &mut b.store, t, 60_000).outcome, RecoverOutcome::RecoveryRequired(_)));
}

#[test]
fn retry_and_discard_reach_the_machine_only_while_a_record_is_kept_and_only_after_the_players_choice() {
    let mut b = bed();
    crashed_required(&mut b);
    b.app.set_studio_panel_open(true);
    // the test's own session setup wrote the world; from here on the glue must write nothing
    let writes_before = b.writes.get();
    let rep = b.tick(None);
    assert_eq!(b.app.world_status().phase, PhaseView::RecoveryRequired);
    assert!(!rep.recovery_sent);
    // nothing is sent by merely looking
    assert_eq!(b.sw.phase(), WorldPhase::RecoveryRequired);
    let p = b.app.panel_target_pos(PT::Retry).expect("Retry is offered");
    b.click_at(p);
    let rep = b.tick(None);
    assert!(rep.recovery_sent, "Retry was sent");
    assert_eq!(b.sw.phase(), WorldPhase::RecoveryRequired, "still drifted: the record is kept, nothing was silently cleared");
    assert!(b.store.load().unwrap().is_some());
    assert_eq!(b.writes.get(), writes_before, "a Retry that cannot verify writes nothing");
    // Discard needs the confirm step; the default is Keep
    let p = b.app.panel_target_pos(PT::Discard).unwrap();
    b.click_at(p);
    let rep = b.tick(None);
    assert!(!rep.recovery_sent, "the card alone sends nothing");
    assert_eq!(b.sw.phase(), WorldPhase::RecoveryRequired);
    // a click right after the confirm opened is ignored (a double click never discards): the player waits, then confirms
    let p = b.app.panel_target_pos(PT::ConfirmDiscard).unwrap();
    b.click_at(p);
    let rep = b.tick(None);
    assert!(!rep.recovery_sent, "an immediate second click on the confirm discards nothing");
    assert!(b.store.load().unwrap().is_some());
    for _ in 0..45 {
        b.frame();
    }
    let p = b.app.panel_target_pos(PT::ConfirmDiscard).unwrap();
    b.click_at(p);
    let rep = b.tick(None);
    assert!(rep.recovery_sent);
    assert_eq!(b.sw.phase(), WorldPhase::Closed);
    assert!(b.store.load().unwrap().is_none());
    assert_eq!(b.sw.recovery_log().len(), 1, "the discard is logged by the machine");
    assert_eq!(b.writes.get(), writes_before, "and a Discard writes nothing either");
    // with no record kept, nothing more reaches it
    let rep = b.tick(None);
    assert!(!rep.recovery_sent);
}

#[test]
fn enter_is_never_sent_to_the_machine_and_the_player_is_told() {
    let mut b = bed();
    b.tick(None);
    b.app.set_studio_panel_open(true);
    b.tick(None);
    b.frame();
    assert!(b.app.world_status().refusal.is_none(), "a calm world with every signal read lets the gate pass: the Enter button is live");
    let p = b.app.panel_target_pos(PT::Primary).unwrap();
    b.click_at(p);
    let rep = b.tick(None);
    assert_eq!(rep.ignored_panel_actions, 1, "Enter came back as ignored");
    assert_eq!(b.sw.phase(), WorldPhase::Closed);
    assert!(b.app.note_text().is_some_and(|n| n.contains("not available")), "{:?}", b.app.note_text());
    assert_eq!(b.writes.get(), 0);
}

// ---- model operations ------------------------------------------------------------------------------------------------------------------

fn pick(b: &mut Bed, key: u64) {
    let i = b.app.model_browser().visible().iter().position(|e| e.key == key).expect("listed");
    let p = b.app.model_browser_row_pos(i).expect("row");
    b.click_at(p);
}

fn click_browser(b: &mut Bed, t: BT) {
    let p = b.app.model_browser_target_pos(t).unwrap_or_else(|| panic!("no rect for {t:?}"));
    b.click_at(p);
}

#[test]
fn model_apply_and_switch_back_are_logged_answered_and_reach_no_game_call() {
    let mut b = bed();
    b.app.set_protagonist(Protagonist::Lucia);
    b.tick(None);
    b.app.set_model_browser_open(true);
    b.frame();
    b.frame();
    pick(&mut b, VICKI_KEY);
    click_browser(&mut b, BT::Apply);
    click_browser(&mut b, BT::SwitchBack);
    let rep = b.tick(None);
    assert_eq!(rep.refused_model_ops, 2);
    assert_eq!(rep.log.len(), 2);
    assert!(rep.log[0].contains("Apply") && rep.log[0].contains("NOT performed") && rep.log[0].contains(LIVE_OPS_DISABLED), "{:?}", rep.log);
    assert!(rep.log[1].contains("Switch back") && rep.log[1].contains("NOT performed"));
    assert_eq!(b.app.note_text(), Some(LIVE_OPS_DISABLED));
    assert_eq!(LIVE_OPS_DISABLED, "Not available: live game operations are disabled");
    assert_eq!(b.writes.get(), 0, "no world write");
    assert_eq!(b.sw.phase(), WorldPhase::Closed);
    assert!(b.app.take_browser_actions().is_empty(), "the glue drained the queue");
    // the selection is only a selection: the three appearance states and the camera are untouched
    assert_eq!(b.app.appearance_state(), Default::default());
    assert_eq!(b.app.read_protagonist(), MP::Lucia);
    assert_eq!(b.app.camera_readout().model_key, MP::Lucia.key().unwrap());
}

#[test]
fn the_model_operation_log_is_bounded_but_the_answers_never_stop() {
    let mut b = bed();
    b.app.set_protagonist(Protagonist::Lucia);
    b.app.set_model_browser_open(true);
    b.frame();
    b.frame();
    let mut lines = 0;
    let mut refused = 0;
    for _ in 0..(LOG_MAX + 30) {
        click_browser(&mut b, BT::SwitchBack);
        let rep = b.tick(None);
        lines += rep.log.len();
        refused += rep.refused_model_ops;
        assert_eq!(b.app.note_text(), Some(LIVE_OPS_DISABLED), "still answered after the log budget ran out");
    }
    assert_eq!(refused, LOG_MAX + 30);
    assert_eq!(lines, LOG_MAX + 1, "LOG_MAX lines plus one notice, then silence");
    assert_eq!(b.writes.get(), 0);
}

#[test]
fn browser_bookkeeping_actions_cost_nothing_and_are_not_logged() {
    let mut b = bed();
    b.app.set_model_browser_open(true);
    b.frame();
    b.frame();
    pick(&mut b, 0x45);
    click_browser(&mut b, BT::Mechanism(cac_core::Mechanism::EntitySwap));
    let rep = b.tick(None);
    assert_eq!((rep.refused_model_ops, rep.log.len()), (0, 0));
    assert!(b.app.take_browser_actions().is_empty());
}

// ---- the glue's own source -------------------------------------------------------------------------------------------------------------------

#[test]
fn the_glue_source_never_forces_active_never_opens_and_calls_no_game_function() {
    let raw = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/studio_host.rs")).unwrap();
    let code: String = raw.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
    assert_eq!(code.matches("set_studio_active(").count(), 2, "one call from the phase, one false without a world");
    assert!(code.contains("app.set_studio_active(w.sw.phase() == WorldPhase::Active);"));
    assert!(code.contains("app.set_studio_active(false);"));
    assert!(code.contains("app.set_camera_applied(camera.is_some_and(|c| c.matches_request));"));
    for banned in ["WorldInput", "Input::Open", "Open(", "DevOverride", "set_dev_override", "unsafe", "std::fs", "write(", "sw.input(", "recover("] {
        assert_eq!(code.matches(banned).count(), 0, "studio_host.rs must not contain {banned}");
    }
    // the only inputs the machine can get from it come through the bridge's Retry/Discard-only function
    assert_eq!(code.matches("apply_panel_actions(").count(), 1);
}

#[test]
fn m7_the_host_answer_re_enables_apply_and_switch_back_and_a_second_click_before_it_is_one_action() {
    use cac_ui::model_browser::PendingOp;
    let mut b = bed();
    b.app.set_protagonist(Protagonist::Lucia);
    b.tick(None);
    b.app.set_model_browser_open(true);
    b.frame();
    b.frame();
    pick(&mut b, VICKI_KEY);
    // two clicks on Apply and two on Switch back before the host's tick: one of each reaches the host
    click_browser(&mut b, BT::Apply);
    click_browser(&mut b, BT::Apply);
    click_browser(&mut b, BT::SwitchBack);
    click_browser(&mut b, BT::SwitchBack);
    assert!(b.app.model_browser().pending(PendingOp::Apply) && b.app.model_browser().pending(PendingOp::SwitchBack));
    let rep = b.tick(None);
    assert_eq!(rep.refused_model_ops, 2, "exactly one Apply and one Switch back were queued");
    // the glue answered "Not available": both buttons work again
    assert!(!b.app.model_browser().pending(PendingOp::Apply) && !b.app.model_browser().pending(PendingOp::SwitchBack));
    click_browser(&mut b, BT::Apply);
    assert_eq!(b.tick(None).refused_model_ops, 1);
}
