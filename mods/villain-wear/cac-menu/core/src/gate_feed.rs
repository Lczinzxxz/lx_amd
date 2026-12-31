//! Pure integration of the Experiment 1 gate signals into the `StudioWorld` machine: raw samples in, `GateInfo` for the
//! entry gate plus `Interrupt::LoadingScreen` / `Input::Resume` and the studio clock re-assertion out. No game access
//! at all: the DLL only READS the raw values (read-only memory reads) and calls `GateFeed::pump`; the machine's own
//! `World` adapter does whatever writes exist. Nothing here assumes pause stops the simulation.
//!
//! Rules (DESIGN.md "Experiment 1 result", `gate_signals`):
//! - any nonzero pause byte and any nonzero vehicle pointer are unsafe to enter (known-true gates);
//! - an unreadable signal stays unknown (`None`): per the fail-closed gate policy (`world::GATE_TABLE`) an unknown
//!   Required or DeferredRequired gate REFUSES entry (and, once the studio is active, ends it after
//!   `world_machine::GATE_UNKNOWN_TICKS` consecutive unreadable ticks); it is listed by `unknown_gates` and never
//!   turned into "safe" by this layer, and an unreadable sample never ends a load;
//! - a load is entered at the FIRST indicator (a spurious `LoadingScreen` yield is cheap and reversible, a late one is
//!   not), repeats are swallowed; it ends only after `LOAD_QUIET_MS` without any indicator, because the placeholder ped
//!   shows up about 2 s before the real one and would otherwise resume the studio into a second rebuild;
//! - after the machine consumed `Resume` the studio clock is re-asserted by the machine itself (`on_resume` ->
//!   `assert_studio`); this layer then clears `GateSignals::clock_stale`.

use crate::gate_signals::{GateSignals, RawSignals};
use crate::world::{GateInfo, World};
use crate::world_machine::{check_gate_info, GateRefusal, Input, Interrupt, Phase, RecordStore, StudioEvent, StudioWorld};

/// Time without any load indicator before the load counts as over. The placeholder-ped-to-real-ped gap was seen to be
/// about 2 s; this is that plus margin. Not measured beyond that one observation.
pub const LOAD_QUIET_MS: u64 = 3_000;
/// How long a `Resume` the machine did not consume (still yielded, game not answering) is retried each pump. The
/// machine's own loading lease (`LOADING_LEASE_MS`) is the final backstop.
pub const RESUME_RETRY_MS: u64 = 10_000;

/// Decodes the packed ped position (ped+0x70: f32 local x, f32 local y, f32 z, i16 sector x, i16 sector y) into world
/// units as `local + sector * 32`. `None` when any float is not finite (never guessed). The sector scale is the one
/// `RawSignals::position` documents.
pub fn decode_position(b: &[u8; 16]) -> Option<[f32; 3]> {
    let f = |i: usize| f32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    let (lx, ly, z) = (f(0), f(4), f(8));
    let sx = i16::from_le_bytes([b[12], b[13]]) as f32;
    let sy = i16::from_le_bytes([b[14], b[15]]) as f32;
    let p = [lx + sx * 32.0, ly + sy * 32.0, z];
    p.iter().all(|v| v.is_finite()).then_some(p)
}

#[derive(Clone, Debug, Default)]
pub struct GateFeed {
    signals: GateSignals,
    /// A `LoadingScreen` was sent and no `Resume` has been sent for it yet.
    loading: bool,
    last_indicator_ms: u64,
    resume_since: Option<u64>,
    /// The last pump saw the machine yielded; leaving that phase by ANY route (the feed's `Resume`, the machine's own
    /// loading lease, a tick) means the machine reasserted the studio clock.
    seen_yielded: bool,
    gate: GateInfo,
}

impl GateFeed {
    pub fn new() -> GateFeed {
        GateFeed::default()
    }

    /// The gate as of the last sample, with `loading` held true through the debounce window.
    pub fn gate(&self) -> &GateInfo {
        &self.gate
    }

    /// The entry decision for the last sample (what `StudioWorld::open` would apply to `gate()`).
    pub fn entry_check(&self) -> Result<(), GateRefusal> {
        check_gate_info(&self.gate)
    }

    /// A load happened since the studio clock was last re-asserted.
    pub fn clock_stale(&self) -> bool {
        self.signals.clock_stale()
    }

    /// A load is in progress or still inside the quiet window.
    pub fn loading(&self) -> bool {
        self.loading
    }

    /// One sample. Returns the machine's events from whatever was forwarded.
    pub fn pump(&mut self, raw: RawSignals, now_ms: u64, sw: &mut StudioWorld, world: &mut dyn World, store: &mut dyn RecordStore) -> Vec<StudioEvent> {
        let mut events = Vec::new();
        let obs = self.signals.observe(raw);
        let mut gate = obs.gate;
        // A clock that stepped backwards must not wedge the quiet window: measure it from the new now.
        if now_ms < self.last_indicator_ms {
            self.last_indicator_ms = now_ms;
        }
        if matches!(self.resume_since, Some(s) if now_ms < s) {
            self.resume_since = Some(now_ms);
        }
        if obs.cause.any() {
            self.last_indicator_ms = now_ms;
            self.resume_since = None;
            if !self.loading {
                self.loading = true;
                events.extend(sw.input(Input::Interrupt(Interrupt::LoadingScreen), world, store, now_ms));
            }
        } else if self.loading && gate.loading.is_some() && now_ms.saturating_sub(self.last_indicator_ms) >= LOAD_QUIET_MS {
            // known-quiet (an unreadable sample never lands here) for the whole window
            self.loading = false;
            self.resume_since = Some(now_ms);
        }
        if self.loading {
            gate.loading = Some(true);
        }
        self.gate = gate;

        if let Some(since) = self.resume_since {
            events.extend(sw.input(Input::Resume, world, store, now_ms));
            // still waiting for the game to answer: retry for a while; otherwise the machine took it (or has no session)
            if sw.phase() == Phase::Yielded && now_ms.saturating_sub(since) < RESUME_RETRY_MS {
                // keep resume_since
            } else {
                self.resume_since = None;
                if sw.phase() != Phase::Yielded {
                    self.signals.clock_reasserted();
                }
            }
        }
        // The machine left Yielded without this feed's Resume (its own lease resume, a close...): the machine re-asserted
        // the clock itself. A load indicator in this very sample keeps the clock stale.
        let yielded = sw.phase() == Phase::Yielded;
        if self.seen_yielded && !yielded && !self.loading {
            self.signals.clock_reasserted();
        }
        self.seen_yielded = yielded;
        events
    }
}
