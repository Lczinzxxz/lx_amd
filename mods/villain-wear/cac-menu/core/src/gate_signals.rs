//! Experiment 1 gate signals as pure logic (DESIGN.md "Experiment 1 result"). The DLL reads the raw values
//! (read-only, nothing here touches the game) and feeds them to `GateSignals`; the result is a `GateInfo` for
//! `check_gate_info` / `StudioWorld`, plus load edges the host may map to `Interrupt::LoadingScreen` / `Input::Resume`.
//!
//! Evidence rules:
//! - Pause byte: 0 = running, 1 = pause menu or phone, 2 = load or menu transition. ANY nonzero is unsafe to enter.
//!   It is NOT a freeze of the simulation: the time scale did not change with the pause menu, so nothing here may
//!   assume that pause stops the world.
//! - Vehicle pointer nonzero = in a vehicle = hard entry restriction.
//! - Player ped pointer going to 0, being replaced, or a position jump marks a load or rebuild (CREATE_PLAYER-like:
//!   a placeholder ped is replaced about 2 s later). A ped change is NOT a model change: the model is judged only
//!   from the subject (`World::subject`), never from this signal.
//! - A load overwrites the world clock, so after every load edge the Studio must re-assert its clock
//!   (`clock_stale`; `StudioWorld` already re-asserts on resume and on drift).
//! - Not covered (no evidence yet): swimming, interior, climbing, ragdoll, cutscene, mission, wanted, health: those stay
//!   `None`, and per the fail-closed policy (`world::check_gate_policy`, GATE-POLICY.md) `None` on a required or
//!   deferred-required gate REFUSES entry; it is never read as safe.

use crate::world::GateInfo;

/// PROVISIONAL, UNMEASURED. Distance (world units) between two observations above which the move is a jump, not
/// walking. Chosen from a single observation (2355 at one reload; continuous otherwise on foot). No distribution of
/// on-foot step sizes, sprint, ragdoll or teleport distances has been measured, and the sampling interval is not
/// accounted for. The cut-off is a choice, not a measurement (vehicles are gated anyway); replace it once measured.
pub const POSITION_JUMP: f32 = 200.0;

/// One sample of the raw values. `None` = could not be read (never guessed).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RawSignals {
    pub pause_byte: Option<u8>,
    pub vehicle_ptr: Option<u64>,
    pub ped_ptr: Option<u64>,
    /// Decoded world position of the player ped (local + sector * 32).
    pub position: Option<[f32; 3]>,
}

/// Any nonzero pause byte is unsafe.
pub fn pause_unsafe(byte: u8) -> bool {
    byte != 0
}

/// Pause byte 2 = load or menu transition.
pub fn pause_is_transition(byte: u8) -> bool {
    byte == 2
}

/// Why this sample counts as a load or rebuild indicator.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LoadCause {
    pub no_ped: bool,
    pub ped_replaced: bool,
    pub position_jump: bool,
    pub transition_byte: bool,
}

impl LoadCause {
    pub fn any(&self) -> bool {
        self.no_ped || self.ped_replaced || self.position_jump || self.transition_byte
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadEdge {
    /// Loading indicators appeared (map to `Interrupt::LoadingScreen`).
    Started,
    /// They are gone (map to `Input::Resume`).
    Ended,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
    pub gate: GateInfo,
    pub cause: LoadCause,
    pub edge: Option<LoadEdge>,
}

/// Stateful decoder: remembers the previous ped pointer and position.
#[derive(Clone, Debug, Default)]
pub struct GateSignals {
    last_ped: Option<u64>,
    last_pos: Option<[f32; 3]>,
    loading: bool,
    clock_stale: bool,
}

fn far(a: [f32; 3], b: [f32; 3]) -> bool {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() > POSITION_JUMP
}

impl GateSignals {
    pub fn new() -> GateSignals {
        GateSignals::default()
    }

    /// A load happened since the clock was last re-asserted: the game may have overwritten it.
    pub fn clock_stale(&self) -> bool {
        self.clock_stale
    }

    /// The Studio re-asserted its clock.
    pub fn clock_reasserted(&mut self) {
        self.clock_stale = false;
    }

    pub fn observe(&mut self, raw: RawSignals) -> Observation {
        let mut cause = LoadCause::default();
        let mut gate = GateInfo::default();

        if let Some(p) = raw.ped_ptr {
            cause.no_ped = p == 0;
            // Replaced: both pointers nonzero and different. 0 -> nonzero is the first appearance, not a replacement.
            if let Some(prev) = self.last_ped {
                cause.ped_replaced = p != 0 && prev != 0 && p != prev;
            }
            self.last_ped = Some(p);
            gate.player_present = Some(p != 0);
        }
        // A NaN position is unreadable: it is neither compared nor kept as the reference (NaN compares "not far" with
        // everything and would hide the next real jump). The last finite position stays.
        let position = raw.position.filter(|p| !p.iter().any(|c| c.is_nan()));
        if let (Some(pos), true) = (position, raw.ped_ptr != Some(0)) {
            if let Some(prev) = self.last_pos {
                cause.position_jump = far(prev, pos);
            }
            self.last_pos = Some(pos);
        } else if raw.ped_ptr == Some(0) {
            // No ped: the next position is a fresh start, compared against nothing.
            self.last_pos = None;
        }
        if let Some(b) = raw.pause_byte {
            gate.paused = Some(pause_unsafe(b));
            cause.transition_byte = pause_is_transition(b);
        }
        if let Some(v) = raw.vehicle_ptr {
            gate.in_vehicle = Some(v != 0);
        }
        // Loading is only claimed from evidence; with no readable signal it stays unknown.
        let any_known = raw.ped_ptr.is_some() || raw.pause_byte.is_some();
        if any_known {
            gate.loading = Some(cause.any());
        }

        let now = cause.any();
        let edge = match (self.loading, now) {
            (false, true) => Some(LoadEdge::Started),
            (true, false) if any_known => Some(LoadEdge::Ended),
            _ => None,
        };
        if any_known {
            self.loading = now;
        }
        if now {
            self.clock_stale = true;
        }
        Observation { gate, cause, edge }
    }
}

/// Converts the raw heading value of the ped (+0x50, observed in about -1..1, NOT degrees) into the degrees the camera
/// conventions expect. The decoding is unproven, so it sits behind a trait; `camera::CameraConventions` stays the
/// place for sign and offset.
pub trait HeadingDecoder {
    fn degrees(&self, raw: f32) -> Option<f64>;
}

/// The default: no decoding is trusted yet.
pub struct UnprovenHeading;

impl HeadingDecoder for UnprovenHeading {
    fn degrees(&self, _raw: f32) -> Option<f64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_machine::check_gate_info;

    fn raw(pause: u8, veh: u64, ped: u64, pos: [f32; 3]) -> RawSignals {
        RawSignals { pause_byte: Some(pause), vehicle_ptr: Some(veh), ped_ptr: Some(ped), position: Some(pos) }
    }
    const P: [f32; 3] = [-3800.0, 2400.0, 20.0];

    /// Test-only: marks the deferred gates (no signal exists yet) known-safe so a test can isolate the gates this layer
    /// does produce. Production never does this; with them unknown, entry is refused by policy.
    fn deferred_safe(mut g: GateInfo) -> GateInfo {
        g.wanted_stars = Some(0);
        g.health_fraction = Some(1.0);
        g.cutscene = Some(false);
        g.mission = Some(false);
        g.interior_transition = Some(false);
        g.swimming = Some(false);
        g.ragdoll = Some(false);
        g.phone_open = Some(false);
        g
    }

    #[test]
    fn any_nonzero_pause_is_unsafe_and_values_0_1_2() {
        assert!(!pause_unsafe(0));
        assert!(pause_unsafe(1) && pause_unsafe(2) && pause_unsafe(7));
        let mut s = GateSignals::new();
        for (b, unsafe_) in [(0u8, false), (1, true), (2, true)] {
            let o = s.observe(raw(b, 0, 5, P));
            assert_eq!(o.gate.paused, Some(unsafe_));
            assert_eq!(check_gate_info(&deferred_safe(o.gate)).is_err(), unsafe_);
        }
    }

    #[test]
    fn pause_1_is_not_a_load_pause_2_is() {
        let mut s = GateSignals::new();
        let o = s.observe(raw(1, 0, 5, P));
        assert_eq!(o.gate.loading, Some(false));
        assert_eq!(o.edge, None);
        let o = s.observe(raw(2, 0, 5, P));
        assert_eq!(o.gate.loading, Some(true));
        assert_eq!(o.edge, Some(LoadEdge::Started));
        let o = s.observe(raw(0, 0, 5, P));
        assert_eq!(o.edge, Some(LoadEdge::Ended));
    }

    #[test]
    fn vehicle_pointer_nonzero_refuses_entry() {
        let mut s = GateSignals::new();
        let o = s.observe(raw(0, 0xAB, 5, P));
        assert_eq!(o.gate.in_vehicle, Some(true));
        assert_eq!(check_gate_info(&deferred_safe(o.gate.clone())).unwrap_err().gate, "vehicle");
        let o = s.observe(raw(0, 0, 5, P));
        assert_eq!(o.gate.in_vehicle, Some(false));
        assert!(check_gate_info(&deferred_safe(o.gate)).is_ok());
    }

    #[test]
    fn ped_to_zero_is_loading_and_absent() {
        let mut s = GateSignals::new();
        s.observe(raw(0, 0, 5, P));
        let o = s.observe(raw(0, 0, 0, P));
        assert!(o.cause.no_ped);
        assert_eq!(o.gate.player_present, Some(false));
        assert_eq!(o.gate.loading, Some(true));
        assert_eq!(o.edge, Some(LoadEdge::Started));
    }

    #[test]
    fn ped_replacement_is_a_rebuild_pulse_not_a_model_change() {
        let mut s = GateSignals::new();
        // first appearance 0 -> ped at (0,0,1): not a replacement, and a placeholder position is not a jump
        s.observe(raw(0, 0, 0, P));
        let o = s.observe(raw(0, 0, 7, [0.0, 0.0, 1.0]));
        assert!(!o.cause.ped_replaced);
        // replaced two seconds later
        let o = s.observe(raw(0, 0, 8, [0.0, 0.0, 1.0]));
        assert!(o.cause.ped_replaced);
        assert_eq!(o.edge, Some(LoadEdge::Started));
        // the observation carries no subject info at all: the model is judged elsewhere
        let o = s.observe(raw(0, 0, 8, [0.0, 0.0, 1.0]));
        assert!(!o.cause.any());
        assert_eq!(o.edge, Some(LoadEdge::Ended));
    }

    #[test]
    fn position_jump_is_a_load_indicator_walking_is_not() {
        let mut s = GateSignals::new();
        s.observe(raw(0, 0, 5, P));
        let o = s.observe(raw(0, 0, 5, [P[0] + 3.0, P[1], P[2]]));
        assert!(!o.cause.position_jump);
        let o = s.observe(raw(0, 0, 5, [P[0] + 2355.0, P[1], P[2]]));
        assert!(o.cause.position_jump);
        assert_eq!(o.gate.loading, Some(true));
    }

    #[test]
    fn clock_goes_stale_after_a_load_until_reasserted() {
        let mut s = GateSignals::new();
        s.observe(raw(0, 0, 5, P));
        assert!(!s.clock_stale());
        s.observe(raw(2, 0, 5, P));
        s.observe(raw(0, 0, 5, P));
        assert!(s.clock_stale(), "still stale after the load ends");
        s.clock_reasserted();
        assert!(!s.clock_stale());
        // pause menu alone never stales the clock
        s.observe(raw(1, 0, 5, P));
        assert!(!s.clock_stale());
    }

    #[test]
    fn unreadable_signals_stay_unknown_and_refuse_entry() {
        let mut s = GateSignals::new();
        let o = s.observe(RawSignals::default());
        assert_eq!(o.gate, GateInfo::default());
        assert_eq!(o.edge, None);
        // fail-closed: nothing readable -> entry refused as unverified (was: unknown never blocked)
        let r = check_gate_info(&o.gate).unwrap_err();
        assert_eq!(r.gate, "unverified");
        assert!(r.reason.starts_with(crate::world::UNVERIFIED_HEADLINE));
        // an unreadable sample mid-load does not end the load
        s.observe(raw(2, 0, 5, P));
        assert_eq!(s.observe(RawSignals::default()).edge, None);
        assert_eq!(s.observe(raw(0, 0, 5, P)).edge, Some(LoadEdge::Ended));
    }

    #[test]
    fn untouched_gates_stay_none() {
        let o = GateSignals::new().observe(raw(0, 0, 5, P));
        let g = o.gate;
        assert!(g.swimming.is_none() && g.ragdoll.is_none() && g.cutscene.is_none() && g.mission.is_none());
        assert!(g.interior_transition.is_none() && g.wanted_stars.is_none() && g.health_fraction.is_none() && g.phone_open.is_none());
    }

    #[test]
    fn heading_is_unproven_behind_the_adapter() {
        assert_eq!(UnprovenHeading.degrees(0.99896), None);
    }
}
