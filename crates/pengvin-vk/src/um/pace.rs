use std::time::{Duration, Instant};

const REST: u32 = 8;
const REST_QUEUED: u32 = 4;
const REST_URGENT: u32 = 2;
const REST_PER_HOLD: u32 = 16;
const REST_AT_MOST: Duration = Duration::from_secs(5);
const JAMMED: u32 = 50;
/// Rests between two steps on a busy card that cannot queue them: each holds all work back, however few pages it moves.
const REST_HOT_STOP: u32 = 2;
const REST_FULL_STOP: u32 = 20;
const REST_SMALL_STOP: u32 = 50;
const FULL_STOP: usize = 16;

#[derive(Clone, Copy)]
pub(super) struct Card {
    pub idle: bool,
    pub queues: bool,
    pub urgent: bool,
}

#[derive(Default)]
pub(super) struct Pace {
    refusals: u32,
    refused_at: u32,
    refused_idle: bool,
    fulls: u32,
    full_at: u32,
    jammed_at: Option<u32>,
    held_until: Option<Instant>,
    stopped_at: Option<u32>,
}

fn rested(times: u32, since: u32, tick: u32, most: u32) -> bool {
    times == 0 || tick.wrapping_sub(since) >= (1u32 << (times - 1).min(5)).min(most)
}

impl Pace {
    pub(super) fn asks(&self, tick: u32, card: Card) -> bool {
        let most = match card {
            Card { urgent: true, .. } => REST_URGENT,
            Card { queues: true, .. } => REST_QUEUED,
            _ => REST,
        };
        card.idle && !self.refused_idle || rested(self.refusals, self.refused_at, tick, most)
    }

    pub(super) fn moved(&mut self, onto_card: bool) {
        self.refusals = 0;
        self.refused_idle = false;
        if onto_card {
            self.fulls = 0;
        }
    }

    pub(super) fn refused(&mut self, tick: u32, card: Card) {
        self.refusals = self.refusals.saturating_add(1);
        self.refused_at = tick;
        self.refused_idle = card.idle;
        if !card.idle {
            self.jammed_at = Some(tick);
        }
    }

    /// Whether a busy card may be stopped again to move `pages`; `hot` when the card reads them now.
    pub(super) fn may_stop(&self, tick: u32, pages: usize, hot: bool) -> bool {
        let rest = if hot {
            REST_HOT_STOP
        } else if pages >= FULL_STOP {
            REST_FULL_STOP
        } else {
            REST_SMALL_STOP
        };
        self.stopped_at.is_none_or(|at| tick.wrapping_sub(at) >= rest)
    }

    pub(super) fn stopped(&mut self, tick: u32) {
        self.stopped_at = Some(tick);
    }

    pub(super) fn holds(&self, tick: u32, now: Instant) -> bool {
        self.jammed_at
            .is_some_and(|at| tick.wrapping_sub(at) < JAMMED)
            && self.held_until.is_none_or(|until| now >= until)
    }

    pub(super) fn held(&mut self, now: Instant, took: Duration) {
        self.held_until = Some(now + (took * REST_PER_HOLD).min(REST_AT_MOST));
    }

    pub(super) fn full(&mut self, tick: u32) {
        self.fulls = self.fulls.saturating_add(1);
        self.full_at = tick;
    }

    pub(super) fn may_grow(&self, tick: u32) -> bool {
        rested(self.fulls, self.full_at, tick, REST)
    }

    pub(super) fn refusals(&self) -> u32 {
        self.refusals
    }
}
