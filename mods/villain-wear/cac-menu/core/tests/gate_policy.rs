//! Fail-closed entry gate: every cell of the policy matrix (gate x safe/unsafe/unknown), the required/deferred table,
//! the development override, and loading conditions. See GATE-POLICY.md.

use cac_core::{
    check_gate_info, check_gate_policy, gate_spec, DevOverride, Environment, GateClass, GateFeed, GateInfo, MemoryRecordStore, OverrideError, RawSignals, StudioConfig, StudioWorld, DEV_OVERRIDE_ACK,
    GATE_TABLE, UNVERIFIED_HEADLINE,
};

const HEADLINE: &str = "Unable to enter Wardrobe Studio: game state could not be verified.";
const P: [f32; 3] = [-3800.0, 2400.0, 20.0];

fn all_safe() -> GateInfo {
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

/// (gate name, set unsafe, set unknown)
type Cell = (&'static str, fn(&mut GateInfo), fn(&mut GateInfo));
fn cells() -> Vec<Cell> {
    vec![
        ("player", |g| g.player_present = Some(false), |g| g.player_present = None),
        ("loading", |g| g.loading = Some(true), |g| g.loading = None),
        ("pause", |g| g.paused = Some(true), |g| g.paused = None),
        ("cutscene", |g| g.cutscene = Some(true), |g| g.cutscene = None),
        ("mission", |g| g.mission = Some(true), |g| g.mission = None),
        ("interior transition", |g| g.interior_transition = Some(true), |g| g.interior_transition = None),
        ("vehicle", |g| g.in_vehicle = Some(true), |g| g.in_vehicle = None),
        ("wanted level", |g| g.wanted_stars = Some(1), |g| g.wanted_stars = None),
        ("health", |g| g.health_fraction = Some(0.0), |g| g.health_fraction = None),
        ("phone", |g| g.phone_open = Some(true), |g| g.phone_open = None),
        ("swimming", |g| g.swimming = Some(true), |g| g.swimming = None),
        ("ragdoll", |g| g.ragdoll = Some(true), |g| g.ragdoll = None),
    ]
}

#[test]
fn the_table_covers_every_gate_once_with_the_documented_classes() {
    assert_eq!(GATE_TABLE.len(), 12);
    let names: Vec<_> = GATE_TABLE.iter().map(|s| s.name).collect();
    for (n, _, _) in cells() {
        assert_eq!(names.iter().filter(|x| **x == n).count(), 1, "{n}");
    }
    let class = |n| gate_spec(n).unwrap().class;
    for n in ["player", "pause", "vehicle", "loading"] {
        assert_eq!(class(n), GateClass::Required, "{n}");
    }
    for n in ["mission", "cutscene", "interior transition", "swimming", "ragdoll", "wanted level", "health", "phone"] {
        assert_eq!(class(n), GateClass::DeferredRequired, "{n}");
    }
    assert!(GATE_TABLE.iter().all(|s| !s.why.is_empty()));
    // table names match what the machine reports as unknown
    let mut u = cac_core::unknown_gates(&GateInfo::default());
    let mut t = names.clone();
    u.sort();
    t.sort();
    assert_eq!(u, t);
}

#[test]
fn all_known_safe_may_proceed() {
    assert!(check_gate_info(&all_safe()).is_ok());
    let r = check_gate_policy(&all_safe(), Environment::CurrentLocation, None).unwrap();
    assert!(r.waived.is_empty() && r.covered.is_empty());
}

#[test]
fn matrix_known_unsafe_refuses_with_that_gate_for_every_gate() {
    for (name, set_unsafe, _) in cells() {
        let mut g = all_safe();
        set_unsafe(&mut g);
        let e = check_gate_info(&g).unwrap_err();
        assert_eq!(e.gate, name, "{name}");
        assert!(!e.reason.contains("could not be verified"), "{name}: {}", e.reason);
        // an override never waives a known-unsafe gate
        let ov = DevOverride::acknowledge(DEV_OVERRIDE_ACK, &["mission", "swimming", "ragdoll", "cutscene", "interior transition", "wanted level", "health"]).unwrap();
        assert_eq!(check_gate_policy(&g, Environment::CurrentLocation, Some(&ov)).unwrap_err().gate, name, "{name} with override");
    }
}

#[test]
fn matrix_unknown_refuses_for_required_and_deferred_and_never_for_derived() {
    for (name, _, set_unknown) in cells() {
        let mut g = all_safe();
        set_unknown(&mut g);
        let r = check_gate_info(&g);
        match gate_spec(name).unwrap().class {
            GateClass::Required | GateClass::DeferredRequired => {
                let e = r.unwrap_err();
                assert_eq!(e.gate, "unverified", "{name}");
                assert_eq!(e.reason, format!("{HEADLINE} Could not verify: {name}."), "{name}");
            }
            GateClass::Derived => {
                let rep = check_gate_policy(&g, Environment::CurrentLocation, None).unwrap();
                assert_eq!(rep.covered, vec![name]);
            }
        }
    }
    assert_eq!(HEADLINE, UNVERIFIED_HEADLINE);
}

#[test]
fn unknown_message_lists_every_unverified_signal() {
    let g = GateInfo { player_present: Some(true), paused: Some(false), in_vehicle: Some(false), loading: Some(false), ..GateInfo::default() };
    let e = check_gate_info(&g).unwrap_err();
    assert!(e.reason.starts_with(HEADLINE));
    for n in ["wanted level", "health", "cutscene", "mission", "interior transition", "swimming", "ragdoll", "phone"] {
        assert!(e.reason.contains(n), "{n}");
    }
    for n in ["player", "pause", "vehicle", "loading"] {
        assert!(!e.reason.contains(n), "{n} is known, must not be listed: {}", e.reason);
    }
    // everything unknown names every refusing gate
    let e = check_gate_info(&GateInfo::default()).unwrap_err();
    for n in ["player", "pause", "vehicle", "loading", "mission", "swimming", "phone"] {
        assert!(e.reason.contains(n), "{n}");
    }
}

#[test]
fn known_unsafe_wins_over_unknown() {
    let mut g = GateInfo::default();
    g.in_vehicle = Some(true);
    assert_eq!(check_gate_info(&g).unwrap_err().gate, "vehicle");
}

#[test]
fn pause_byte_semantics_zero_safe_nonzero_unsafe_missing_unknown() {
    use cac_core::GateSignals;
    for (b, expect) in [(0u8, Some(false)), (1, Some(true)), (2, Some(true)), (255, Some(true))] {
        let o = GateSignals::new().observe(RawSignals { pause_byte: Some(b), ..RawSignals::default() });
        assert_eq!(o.gate.paused, expect, "byte {b}");
    }
    assert_eq!(GateSignals::new().observe(RawSignals::default()).gate.paused, None);
}

#[test]
fn vehicle_pointer_zero_safe_nonzero_unsafe_missing_unknown() {
    use cac_core::GateSignals;
    let v = |p| GateSignals::new().observe(RawSignals { vehicle_ptr: p, ..RawSignals::default() }).gate.in_vehicle;
    assert_eq!(v(Some(0)), Some(false));
    assert_eq!(v(Some(0x1234)), Some(true));
    assert_eq!(v(None), None);
}

#[test]
fn player_present_ped_pointer_semantics() {
    use cac_core::GateSignals;
    let v = |p| GateSignals::new().observe(RawSignals { ped_ptr: p, ..RawSignals::default() }).gate.player_present;
    assert_eq!(v(Some(0)), Some(false));
    assert_eq!(v(Some(9)), Some(true));
    assert_eq!(v(None), None);
}

#[test]
fn loading_conditions_refuse_entry() {
    use cac_core::GateSignals;
    let ok = |s: &mut GateSignals, pause, ped, pos| {
        let o = s.observe(RawSignals { pause_byte: Some(pause), vehicle_ptr: Some(0), ped_ptr: Some(ped), position: Some(pos) });
        let mut g = o.gate;
        // deferred gates filled only to isolate loading; production leaves them unknown (refused)
        g.wanted_stars = Some(0);
        g.health_fraction = Some(1.0);
        g.cutscene = Some(false);
        g.mission = Some(false);
        g.interior_transition = Some(false);
        g.swimming = Some(false);
        g.ragdoll = Some(false);
        g.phone_open = Some(false);
        check_gate_info(&g)
    };
    let mut s = GateSignals::new();
    assert!(ok(&mut s, 0, 5, P).is_ok());
    // pause 2 = load
    assert_eq!(ok(&mut s, 2, 5, P).unwrap_err().gate, "loading");
    assert!(ok(&mut s, 0, 5, P).is_ok());
    // ped 0
    assert_eq!(ok(&mut s, 0, 0, P).unwrap_err().gate, "player");
    // ped changing (placeholder -> real)
    let _ = ok(&mut s, 0, 7, [0.0, 0.0, 1.0]);
    assert_eq!(ok(&mut s, 0, 8, [0.0, 0.0, 1.0]).unwrap_err().gate, "loading");
    // position jump
    let mut s = GateSignals::new();
    ok(&mut s, 0, 5, P).unwrap();
    assert_eq!(ok(&mut s, 0, 5, [P[0] + 2355.0, P[1], P[2]]).unwrap_err().gate, "loading");
}

#[test]
fn production_feed_alone_refuses_entry_because_deferred_gates_have_no_signal() {
    let mut feed = GateFeed::new();
    let mut sw = StudioWorld::new(StudioConfig::default());
    struct NoWorld;
    impl cac_core::World for NoWorld {
        fn subject(&mut self) -> Result<cac_core::WorldSubject, cac_core::WorldError> { Err(cac_core::WorldError::NotReady) }
        fn read(&mut self, _: cac_core::Facet) -> Result<cac_core::FacetValue, cac_core::WorldError> { Err(cac_core::WorldError::NotReady) }
        fn write(&mut self, _: cac_core::FacetValue) -> Result<(), cac_core::WorldError> { Err(cac_core::WorldError::NotReady) }
        fn gate_info(&mut self) -> Result<GateInfo, cac_core::WorldError> { Err(cac_core::WorldError::NotReady) }
    }
    let mut store = MemoryRecordStore::default();
    feed.pump(RawSignals { pause_byte: Some(0), vehicle_ptr: Some(0), ped_ptr: Some(5), position: Some(P) }, 1000, &mut sw, &mut NoWorld, &mut store);
    let e = feed.entry_check().unwrap_err();
    assert_eq!(e.gate, "unverified");
    assert!(e.reason.starts_with(HEADLINE));
}

#[test]
fn override_requires_the_exact_ack_and_only_names_deferred_gates() {
    assert_eq!(DevOverride::acknowledge("", &["mission"]).unwrap_err(), OverrideError::BadAck);
    assert_eq!(DevOverride::acknowledge("yes", &["mission"]).unwrap_err(), OverrideError::BadAck);
    assert_eq!(DevOverride::acknowledge(DEV_OVERRIDE_ACK, &[]).unwrap_err(), OverrideError::Empty);
    for n in ["player", "pause", "vehicle", "loading", "nonsense"] {
        assert_eq!(DevOverride::acknowledge(DEV_OVERRIDE_ACK, &[n]).unwrap_err(), OverrideError::NotWaivable(n.into()), "{n}");
    }
    let ov = DevOverride::acknowledge(DEV_OVERRIDE_ACK, &["mission", "mission", "swimming"]).unwrap();
    assert_eq!(ov.gates(), &["mission", "swimming"]);
    assert!(ov.log_line().contains("DEV OVERRIDE ACTIVE") && ov.log_line().contains("mission, swimming"));
}

#[test]
fn override_waives_only_listed_unknown_deferred_gates_and_only_for_current_location() {
    let mut g = all_safe();
    g.mission = None;
    g.swimming = None;
    let ov = DevOverride::acknowledge(DEV_OVERRIDE_ACK, &["mission", "swimming"]).unwrap();
    // default (no override): refused
    assert!(check_gate_policy(&g, Environment::CurrentLocation, None).is_err());
    // Current Location: passes, waived reported
    let r = check_gate_policy(&g, Environment::CurrentLocation, Some(&ov)).unwrap();
    assert_eq!(r.waived, vec!["mission", "swimming"]);
    // any other environment: ignored, refusal says so
    for env in [Environment::DressingRoom, Environment::DogIsland, Environment::CharacterStudio, Environment::FloatingPlatform] {
        let e = check_gate_policy(&g, env, Some(&ov)).unwrap_err();
        assert_eq!(e.gate, "unverified");
        assert!(e.reason.contains("only applies to Current Location"));
    }
    // a deferred gate not in the override list still refuses
    g.ragdoll = None;
    let e = check_gate_policy(&g, Environment::CurrentLocation, Some(&ov)).unwrap_err();
    assert!(e.reason.contains("ragdoll") && !e.reason.contains("mission"));
    // required gates can never be waived: pause unknown refuses even with the override
    let mut g = all_safe();
    g.paused = None;
    g.mission = None;
    let e = check_gate_policy(&g, Environment::CurrentLocation, Some(&ov)).unwrap_err();
    assert!(e.reason.contains("pause") && !e.reason.contains("mission"));
}

#[test]
fn machine_default_has_no_override_and_check_gate_info_never_uses_one() {
    // default machine: unknown deferred gates refuse (covered in world_machine.rs); the pure function takes no override
    let mut g = all_safe();
    g.cutscene = None;
    assert!(check_gate_info(&g).is_err());
}
