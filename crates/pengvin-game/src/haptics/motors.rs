//! The title's `PadHaptics` track for pads that cannot play it as sound: how strong its low and its high part are now
//! become the strengths of the pad's two motors.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const RATE: f32 = 48_000.0;
/// The heavy motor turns at up to about 60 Hz, the light one from there to about 200 Hz.
const SPLIT_HZ: f32 = 100.0;
/// Driving holds the high part near its most (0.9 to 1.2, 30 Dec), where the light motor would only buzz.
const HIGH: f32 = 0.5;
/// How much of a level is left after one step of the mixer (256 frames, 5.3 ms): a tenth after 75 ms.
const FALL: f32 = 0.85;
/// Weaker than this no motor turns.
const QUIET: f32 = 0.015;
/// Motors need longer than this to follow, and a pad without a cable cannot take commands without end.
const APART: Duration = Duration::from_millis(16);
/// The mixer has stopped: nothing may go on shaking.
const OLD: Duration = Duration::from_millis(100);

static ENABLED: AtomicBool = AtomicBool::new(true);
static WANTED: AtomicBool = AtomicBool::new(false);
/// The low part's strength in the upper half, the high part's in the lower.
static LEVELS: AtomicU32 = AtomicU32::new(0);
static AT_MS: AtomicU32 = AtomicU32::new(0);
/// Debug: `PENGVIN_TEST_MOTORS=1` writes the strengths in the log twice a second, with or without a pad.
static TOLD: LazyLock<bool> = LazyLock::new(|| std::env::var_os("PENGVIN_TEST_MOTORS").is_some());
static START: LazyLock<Instant> = LazyLock::new(Instant::now);

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Release);
}

pub(super) fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

pub(super) fn capturing() -> bool {
    WANTED.load(Ordering::Acquire)
}

#[derive(Clone, Copy, Default)]
struct Follower {
    /// The filter's state for each side.
    low: [f32; 2],
    level: [f32; 2],
}

impl Follower {
    fn step(&mut self, left: &[f32], right: &[f32]) -> [f32; 2] {
        let k = 1.0 - (-std::f32::consts::TAU * SPLIT_HZ / RATE).exp();
        let mut peak = [0.0f32; 2];
        for (&l, &r) in left.iter().zip(right) {
            for (low, x) in self.low.iter_mut().zip([l, r]) {
                let x = if x.is_finite() { x.clamp(-1.0, 1.0) } else { 0.0 };
                *low += k * (x - *low);
                peak[0] = peak[0].max(low.abs());
                peak[1] = peak[1].max((x - *low).abs());
            }
        }
        for (level, peak) in self.level.iter_mut().zip(peak) {
            *level = peak.max(*level * FALL);
        }
        self.level
    }
}

/// A motor's strength for a part of the track: weak parts are raised, or the motor would not turn at all.
fn strength(level: f32) -> u16 {
    if level < QUIET {
        return 0;
    }
    // Sixteen steps: finer ones cannot be felt and would each be a command to the pad.
    ((level.min(1.0).powf(0.6) * 16.0).ceil() * 4095.0) as u16
}

pub(super) fn submit(left: &[f32], right: &[f32]) {
    static FOLLOWER: Mutex<Follower> = Mutex::new(Follower { low: [0.0; 2], level: [0.0; 2] });
    let Ok(mut follower) = FOLLOWER.try_lock() else { return };
    let levels = follower.step(left, right);
    let [low, high] = [strength(levels[0]), strength(levels[1] * HIGH)];
    if *TOLD {
        static MOST: Mutex<([f32; 2], u32)> = Mutex::new(([0.0; 2], 0));
        if let Ok(mut most) = MOST.try_lock() {
            most.0 = [most.0[0].max(levels[0]), most.0[1].max(levels[1])];
            most.1 += 1;
            if most.1 >= 94 {
                tracing::info!(low = most.0[0], high = most.0[1], "vibration: the strongest of the last half second");
                *most = Default::default();
            }
        }
    }
    LEVELS.store(u32::from(low) << 16 | u32::from(high), Ordering::Relaxed);
    AT_MS.store(START.elapsed().as_millis() as u32, Ordering::Release);
}

/// The strengths a pad's motors should have now, changed at most every [`APART`].
#[derive(Default)]
pub struct Motors {
    given: (u16, u16),
    at: Option<Instant>,
}

impl Motors {
    /// `any`: a pad is played with that needs its motors for the track.
    pub fn poll(&mut self, any: bool) -> (u16, u16) {
        let wanted = (any || *TOLD) && ENABLED.load(Ordering::Acquire) && !super::PLAYING.load(Ordering::Acquire);
        WANTED.store(wanted, Ordering::Release);
        let age = (START.elapsed().as_millis() as u32).saturating_sub(AT_MS.load(Ordering::Acquire));
        let levels = LEVELS.load(Ordering::Relaxed);
        let now = if wanted && age < OLD.as_millis() as u32 {
            ((levels >> 16) as u16, levels as u16)
        } else {
            (0, 0)
        };
        self.follow(now, Instant::now())
    }

    fn follow(&mut self, now: (u16, u16), time: Instant) -> (u16, u16) {
        if now != self.given && self.at.is_none_or(|at| time.saturating_duration_since(at) >= APART) {
            self.given = now;
            self.at = Some(time);
        }
        self.given
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, volume: f32) -> [f32; 2] {
        let mut follower = Follower::default();
        let samples: Vec<f32> = (0..4800).map(|i| volume * (std::f32::consts::TAU * hz * i as f32 / RATE).sin()).collect();
        let mut level = [0.0; 2];
        for part in samples.chunks(256) {
            level = follower.step(part, part);
        }
        level
    }

    #[test]
    fn low_tones_turn_the_heavy_motor_and_high_ones_the_light_one() {
        let [low, high] = tone(30.0, 0.5);
        assert!(low > 0.4 && low > high, "{low} {high}");
        let [low, high] = tone(400.0, 0.5);
        assert!(high > 0.4 && high > 2.0 * low, "{low} {high}");
    }

    #[test]
    fn silence_and_broken_samples_stop_the_motors() {
        let mut follower = Follower::default();
        follower.step(&[1.0; 256], &[f32::NAN; 256]);
        let mut level = [1.0; 2];
        for _ in 0..200 {
            level = follower.step(&[0.0; 256], &[0.0; 256]);
        }
        assert_eq!(level.map(strength), [0, 0]);
        assert_eq!(strength(1.0), 65520);
        assert!(strength(0.02) > 0);
    }

    #[test]
    fn commands_keep_their_distance_and_the_last_level_arrives() {
        let mut motors = Motors::default();
        let start = Instant::now();
        assert_eq!(motors.follow((9, 9), start), (9, 9));
        assert_eq!(motors.follow((0, 0), start + APART / 2), (9, 9));
        assert_eq!(motors.follow((0, 0), start + APART), (0, 0));
    }
}
