//! Live character-switch wheel portrait refresh, pure state machine.
//!
//! Adapted from `iMex6K/ExtendedShops` v1.1.2 (`src/styles/portrait_refresh.cpp`, GPL-3.0).
//! Watches player (slot 0) and switch partner (slot 1) worn-kit hashes; once a changed look
//! stabilizes for `STABLE_MS` (2 s), requests the portrait streaming preset (`0xE5D3FEB6`) and
//! renders the character portrait when assets are ready (up to `READY_WAIT_MS` = 8 s).
//! Refusals are bounded by `MAX_REFUSALS` (3) so a distant/unavailable partner never spams logs.

/// How often worn kits are polled (ms).
pub const CHECK_EVERY_MS: u64 = 500;
/// A changed look must stay unchanged this long before redrawing (ms).
pub const STABLE_MS: u64 = 2_000;
/// Maximum wait for `STREAMING::_STREAMING_PRESET_ARE_ASSETS_READY` (ms).
pub const READY_WAIT_MS: u64 = 8_000;
/// Consecutive refusals for the same look hash before stopping retries until the next look change.
pub const MAX_REFUSALS: u32 = 3;
/// Streaming preset hash requested before rendering switch-wheel portraits.
pub const PORTRAIT_PRESET: u32 = 0xE5D3_FEB6;

/// Config key in `villain-wear-render.txt`: `portrait_refresh = on|off` (default `on`).
pub const CONFIG_KEY: &str = "portrait_refresh";

pub fn parse_config(cfg_text: &str) -> (bool, Option<String>) {
    let mut found: Option<String> = None;
    for raw in cfg_text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = line.split_once('=') else { continue };
        if k.trim().eq_ignore_ascii_case(CONFIG_KEY) {
            found = Some(v.trim().to_ascii_lowercase());
        }
    }
    match found.as_deref() {
        None | Some("") | Some("on") | Some("true") | Some("1") => (true, None),
        Some("off") | Some("false") | Some("0") => (false, None),
        Some(other) => (true, Some(format!("{CONFIG_KEY} = {other}: not on|off; on"))),
    }
}

/// Stable FNV-1a 64-bit hash over sorted worn kit IDs (always non-zero when non-empty; 0 when empty).
pub fn look_hash(kits: &[u32]) -> u64 {
    if kits.is_empty() {
        return 0;
    }
    let mut sorted = kits.to_vec();
    sorted.sort_unstable();
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for k in sorted {
        h = (h ^ u64::from(k)).wrapping_mul(0x0100_0000_01B3);
    }
    h | 1
}

/// Protagonist model hash -> persistent character hash (Jason / Lucia).
pub fn character_from_model_lo(model_lo32: u32) -> u32 {
    match model_lo32 {
        0x1545_B75D => 0x072B_3FF4, // player_story000_01 (Jason)
        0x3F95_9856 => 0xD058_819F, // player_story000_00 (Lucia)
        _ => 0,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Watched {
    pub character: u32,
    /// Look hash last drawn (or given up on after `MAX_REFUSALS`). 0 = not drawn yet.
    pub drawn: u64,
    /// Look hash last observed.
    pub seen: u64,
    /// Milliseconds `seen` has stayed unchanged.
    pub stable_ms: u64,
    /// Look hash last refused by `_STREAMING_PRESET_RENDER_CHARACTER`.
    pub refused: u64,
    /// Consecutive refusals for `refused`.
    pub refusals: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pending {
    pub active: bool,
    pub waited_ms: u64,
    pub character: [u32; 2],
    pub look: [u64; 2],
}

impl Pending {
    pub fn has_any(&self) -> bool {
        self.character[0] != 0 || self.character[1] != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderLog {
    Drawn { slot: usize, character: u32, result: u64 },
    FirstRefusal { slot: usize, character: u32, result: u64 },
    GaveUp { slot: usize, character: u32, tries: u32 },
    QuietRefusal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotSample {
    pub character: u32,
    pub look: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepAction {
    None,
    /// Call `STREAMING::_STREAMING_PRESET_REQUEST(PORTRAIT_PRESET)`.
    RequestPreset,
    /// Check `STREAMING::_STREAMING_PRESET_ARE_ASSETS_READY`; if ready or timed out, render pending slots.
    PollReady { timed_out: bool },
}

#[derive(Clone, Debug, Default)]
pub struct PortraitMachine {
    pub watch: [Watched; 2],
    pub pending: Pending,
    pub since_check_ms: u64,
}

impl PortraitMachine {
    pub fn reset(&mut self) {
        self.watch = [Watched::default(); 2];
        self.pending = Pending::default();
        self.since_check_ms = 0;
    }

    pub fn force_redraw(&mut self, slot: usize) {
        if slot < 2 {
            self.watch[slot].drawn = 0;
        }
    }

    /// Advances timers. Returns `PollReady` when a preset request is in flight, or `None` when not due to sample yet.
    pub fn advance(&mut self, dt_ms: u64) -> Option<StepAction> {
        if self.pending.active {
            self.pending.waited_ms = self.pending.waited_ms.saturating_add(dt_ms);
            return Some(StepAction::PollReady {
                timed_out: self.pending.waited_ms >= READY_WAIT_MS,
            });
        }
        self.since_check_ms = self.since_check_ms.saturating_add(dt_ms);
        if self.since_check_ms < CHECK_EVERY_MS {
            return Some(StepAction::None);
        }
        None
    }

    /// Consumes the elapsed check interval and evaluates current player/partner samples.
    /// When `paused` (e.g. menu open / previewing / cutscene), resets stability timers without redrawing.
    pub fn evaluate(&mut self, loading: bool, paused: bool, samples: [SlotSample; 2]) -> StepAction {
        let step_ms = self.since_check_ms;
        self.since_check_ms = 0;

        if loading {
            self.watch = [Watched::default(); 2];
            self.pending = Pending::default();
            return StepAction::None;
        }
        if paused {
            for w in &mut self.watch {
                w.stable_ms = 0;
            }
            return StepAction::None;
        }

        let mut next = Pending::default();
        for i in 0..2 {
            let s = samples[i];
            let w = &mut self.watch[i];
            if s.character == 0 || s.look == 0 {
                w.seen = 0;
                w.stable_ms = 0;
                continue;
            }
            if s.character != w.character {
                *w = Watched { character: s.character, ..Watched::default() };
            }
            if s.look != w.seen {
                w.seen = s.look;
                w.stable_ms = 0;
                continue;
            }
            w.stable_ms = w.stable_ms.saturating_add(step_ms);
            if s.look != w.drawn && w.stable_ms >= STABLE_MS {
                next.character[i] = s.character;
                next.look[i] = s.look;
            }
        }
        if !next.has_any() {
            return StepAction::None;
        }
        next.active = true;
        self.pending = next;
        StepAction::RequestPreset
    }

    /// Records the return value of `_STREAMING_PRESET_RENDER_CHARACTER` for `slot`.
    pub fn note_render_result(&mut self, slot: usize, result: u64) -> RenderLog {
        if slot >= 2 {
            return RenderLog::QuietRefusal;
        }
        let look = self.pending.look[slot];
        let character = self.pending.character[slot];
        let w = &mut self.watch[slot];
        if (result & 1) != 0 {
            w.drawn = look;
            w.refused = 0;
            w.refusals = 0;
            return RenderLog::Drawn { slot, character, result };
        }
        if w.refused != look {
            w.refused = look;
            w.refusals = 0;
        }
        w.refusals = w.refusals.saturating_add(1);
        if w.refusals >= MAX_REFUSALS {
            w.drawn = look;
            return RenderLog::GaveUp { slot, character, tries: w.refusals };
        }
        if w.refusals == 1 {
            return RenderLog::FirstRefusal { slot, character, result };
        }
        RenderLog::QuietRefusal
    }

    pub fn finish_pending(&mut self) {
        self.pending = Pending::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_on_and_parses_off() {
        assert_eq!(parse_config(""), (true, None));
        assert_eq!(parse_config("portrait_refresh = off\n"), (false, None));
        assert_eq!(parse_config("portrait_refresh = ON # comment\n"), (true, None));
        let (on, warn) = parse_config("portrait_refresh = maybe");
        assert!(on);
        assert!(warn.is_some());
    }

    #[test]
    fn look_hash_is_order_independent_and_nonzero() {
        assert_eq!(look_hash(&[]), 0);
        let a = look_hash(&[0x1111, 0x2222, 0x3333]);
        let b = look_hash(&[0x3333, 0x1111, 0x2222]);
        assert_ne!(a, 0);
        assert_eq!(a, b);
        assert_ne!(a, look_hash(&[0x1111, 0x2222]));
    }

    #[test]
    fn waits_for_stability_then_requests_and_draws() {
        let mut m = PortraitMachine::default();
        let samples = [
            SlotSample { character: 0x072B_3FF4, look: look_hash(&[0x10, 0x20]) },
            SlotSample { character: 0, look: 0 },
        ];
        // First sample sets `seen`, stable = 0.
        assert_eq!(m.advance(500), None);
        assert_eq!(m.evaluate(false, false, samples), StepAction::None);

        // Next 3 checks (1500 ms total) still below STABLE_MS (2000 ms).
        for _ in 0..3 {
            assert_eq!(m.advance(500), None);
            assert_eq!(m.evaluate(false, false, samples), StepAction::None);
        }

        // 4th check reaches 2000 ms -> RequestPreset.
        assert_eq!(m.advance(500), None);
        assert_eq!(m.evaluate(false, false, samples), StepAction::RequestPreset);
        assert!(m.pending.active);
        assert_eq!(m.pending.character[0], 0x072B_3FF4);

        // Poll ready before timeout.
        assert_eq!(m.advance(100), Some(StepAction::PollReady { timed_out: false }));
        // Mark drawn.
        let log = m.note_render_result(0, 1);
        assert_eq!(log, RenderLog::Drawn { slot: 0, character: 0x072B_3FF4, result: 1 });
        m.finish_pending();
        assert!(!m.pending.active);

        // Same look stays drawn and does not re-request.
        for _ in 0..6 {
            assert_eq!(m.advance(500), None);
            assert_eq!(m.evaluate(false, false, samples), StepAction::None);
        }
    }

    #[test]
    fn gives_up_after_max_refusals_until_look_changes() {
        let mut m = PortraitMachine::default();
        let look1 = look_hash(&[0xAA]);
        let samples = [
            SlotSample { character: 0xD058_819F, look: look1 },
            SlotSample { character: 0, look: 0 },
        ];

        for expected in [
            RenderLog::FirstRefusal { slot: 0, character: 0xD058_819F, result: 0 },
            RenderLog::QuietRefusal,
            RenderLog::GaveUp { slot: 0, character: 0xD058_819F, tries: 3 },
        ] {
            // Reach stability
            for _ in 0..5 {
                if m.advance(500).is_none() {
                    if m.evaluate(false, false, samples) == StepAction::RequestPreset {
                        break;
                    }
                }
            }
            assert!(m.pending.active);
            assert_eq!(m.note_render_result(0, 0), expected);
            m.finish_pending();
        }
        assert_eq!(m.watch[0].drawn, look1);

        // New look resets refusal state and triggers redraw.
        let look2 = look_hash(&[0xBB]);
        let samples2 = [SlotSample { character: 0xD058_819F, look: look2 }, SlotSample { character: 0, look: 0 }];
        assert_eq!(m.advance(500), None);
        assert_eq!(m.evaluate(false, false, samples2), StepAction::None);
        for _ in 0..3 {
            assert_eq!(m.advance(500), None);
            assert_eq!(m.evaluate(false, false, samples2), StepAction::None);
        }
        assert_eq!(m.advance(500), None);
        assert_eq!(m.evaluate(false, false, samples2), StepAction::RequestPreset);
    }

    #[test]
    fn paused_resets_stability_and_loading_clears_watch() {
        let mut m = PortraitMachine::default();
        let samples = [SlotSample { character: 0x072B_3FF4, look: 123 }, SlotSample { character: 0, look: 0 }];
        assert_eq!(m.advance(500), None);
        assert_eq!(m.evaluate(false, false, samples), StepAction::None);
        assert_eq!(m.advance(500), None);
        assert_eq!(m.evaluate(false, false, samples), StepAction::None);
        assert_eq!(m.watch[0].stable_ms, 500);

        // Pause resets stable_ms.
        assert_eq!(m.advance(500), None);
        assert_eq!(m.evaluate(false, true, samples), StepAction::None);
        assert_eq!(m.watch[0].stable_ms, 0);

        // Loading clears watch completely.
        assert_eq!(m.advance(500), None);
        assert_eq!(m.evaluate(true, false, samples), StepAction::None);
        assert_eq!(m.watch[0].character, 0);
    }

    #[test]
    fn timeout_triggers_after_ready_wait() {
        let mut m = PortraitMachine::default();
        m.pending.active = true;
        m.pending.character[0] = 0x072B_3FF4;
        assert_eq!(m.advance(4_000), Some(StepAction::PollReady { timed_out: false }));
        assert_eq!(m.advance(4_000), Some(StepAction::PollReady { timed_out: true }));
    }
}
