//! On foot, a key added to the ones held or let go turns the stick as a thumb does, in about a tenth of a second,
//! where it jumped by 45 or 90 degrees in one frame and the title broke off the step it was in. The first push, letting
//! go of all keys and turning back on the spot stay at once.

use std::f32::consts::{PI, TAU};
use std::time::{Duration, Instant};

use pengvin_probe::Mutex;

use super::{Capture, Event, capture, lock, relay_target};

/// Radians a second: a right angle in 0.12 s.
const RATE: f32 = 13.0;
/// What the key itself turns, before the steps.
const FIRST: Duration = Duration::from_millis(16);
/// Further round than this is turning back, which a thumb does through the middle.
const BACK: f32 = PI * 5.0 / 6.0;
const STICK: u32 = 0x3010;
/// A key no keyboard has, whose release follows each step ([`super::PENDING`]).
const NO_KEY: u32 = 0xe8;

#[derive(Clone, Copy, PartialEq, Debug)]
struct Turn {
    at: [f32; 2],
    aim: [f32; 2],
    last: Option<Instant>,
}

static TURN: Mutex<Turn> = Mutex::new(Turn::REST);

impl Turn {
    const REST: Self = Self { at: [0.0; 2], aim: [0.0; 2], last: None };

    fn advance(&mut self, by: Duration) {
        let [from, to] = [self.at, self.aim].map(|[x, y]| (x.hypot(y), y.atan2(x)));
        let off = (to.1 - from.1 + PI).rem_euclid(TAU) - PI;
        let most = RATE * by.as_secs_f32();
        if from.0 < 1e-3 || to.0 < 1e-3 || off.abs() >= BACK || off.abs() <= most {
            self.at = self.aim;
            self.last = None;
        } else {
            let angle = from.1 + most * off.signum();
            self.at = [to.0 * angle.cos(), to.0 * angle.sin()];
        }
    }

    fn aim(&mut self, axis: usize, value: f32, now: Instant) -> Vec<(u32, f32)> {
        let before = self.at;
        self.aim[axis] = value;
        self.last = Some(now);
        self.advance(FIRST);
        self.told(before)
    }

    fn step(&mut self, now: Instant) -> Vec<(u32, f32)> {
        let Some(last) = self.last else { return Vec::new() };
        let before = self.at;
        self.last = Some(now);
        self.advance(now.saturating_duration_since(last).min(Duration::from_millis(50)));
        self.told(before)
    }

    fn end(&mut self) -> Vec<(u32, f32)> {
        let before = self.at;
        (self.at, self.last) = (self.aim, None);
        self.told(before)
    }

    fn told(&self, before: [f32; 2]) -> Vec<(u32, f32)> {
        (0..2).filter(|&i| self.at[i] != before[i]).map(|i| (STICK + i as u32, self.at[i])).collect()
    }
}

pub(super) fn on(route: Capture) -> bool {
    !(route.scripted() || route.wheel || route.cue || route.map)
}

/// The title was told so by another way than a turn: that is where the stick is.
pub(super) fn heard(source: u32, kind: u32, value: f32) {
    if kind == 3 && matches!(source, STICK | 0x3011) {
        let mut turn = lock(&TURN);
        let axis = (source - STICK) as usize;
        (turn.at[axis], turn.aim[axis]) = (value, value);
    }
}

/// The stick's `source` is to go to `value`; what it is told now.
pub(super) fn aim(source: u32, value: f32, now: Instant) -> Vec<(u32, f32)> {
    lock(&TURN).aim((source - STICK) as usize, value, now)
}

pub(super) fn step(now: Instant) {
    let mut turn = lock(&TURN);
    if turn.last.is_none() {
        return;
    }
    let route = capture();
    if route.menu || route.vehicle {
        // The held keys are let go of or sent anew there.
        turn.last = None;
        return;
    }
    let events = if route.hotwire || !on(route) { turn.end() } else { turn.step(now) };
    let Some(me) = relay_target().filter(|_| !events.is_empty()) else { return };
    for (source, value) in events {
        me.tell(source, 3, value);
    }
    me.forward(&Event { source: NO_KEY << 8, kind: 11, extra: 0, value: 0.0 });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(turn: &mut Turn, mut now: Instant) -> (usize, f32) {
        let (mut steps, mut widest) = (0, 0f32);
        while turn.last.is_some() {
            now += Duration::from_millis(8);
            let before = turn.at;
            turn.step(now);
            let bend = before[0] * turn.at[1] - before[1] * turn.at[0];
            widest = widest.max(bend.abs());
            steps += 1;
            assert!(steps < 100);
        }
        (steps, widest)
    }

    #[test]
    fn the_first_push_and_letting_go_are_at_once() {
        let mut turn = Turn::REST;
        let now = Instant::now();
        assert_eq!(turn.aim(1, -1.0, now), [(0x3011, -1.0)]);
        assert_eq!(turn.last, None);
        assert_eq!(turn.aim(1, 0.0, now), [(0x3011, 0.0)]);
        assert_eq!(turn, Turn::REST);
    }

    #[test]
    fn a_second_key_bends_the_way_in_steps_and_ends_exactly_there() {
        let mut turn = Turn::REST;
        let now = Instant::now();
        turn.aim(1, -1.0, now);
        turn.aim(0, 1.0, now);
        assert!(turn.last.is_some() && turn.at[0] > 0.0 && turn.at[0] < 0.7);
        let (steps, widest) = run(&mut turn, now);
        assert!((3..10).contains(&steps), "{steps}");
        assert!(widest < 0.35, "{widest}");
        assert_eq!(turn.at, [1.0, -1.0]);
        // W let go: on to D alone.
        turn.aim(1, 0.0, now);
        run(&mut turn, now);
        assert_eq!(turn.at, [1.0, 0.0]);
    }

    #[test]
    fn turning_back_is_at_once() {
        let mut turn = Turn::REST;
        let now = Instant::now();
        turn.aim(1, -1.0, now);
        turn.aim(1, 1.0, now);
        assert_eq!((turn.at, turn.last), ([0.0, 1.0], None));
    }
}
