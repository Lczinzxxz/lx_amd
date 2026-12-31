use super::Shared;
use pengvin_probe::facts::Hitch;
use std::collections::VecDeque;

#[derive(Clone, Copy)]
pub struct History {
    pub threshold_ms: u32,
    pub before: u32,
    pub after: u32,
}

struct Trigger {
    frame: u64,
    at: u64,
    took: u64,
    first: u64,
    stream: u32,
}

pub(super) struct Rolling {
    history: History,
    previous: Option<(u64, u64, u32)>,
    first: u64,
    last: u64,
    pending: VecDeque<Trigger>,
}

impl Rolling {
    pub fn new(history: History) -> Self {
        Self {
            history,
            previous: None,
            first: 0,
            last: 0,
            pending: VecDeque::new(),
        }
    }

    pub fn mark(&mut self, shared: &Shared, frame: u64, at: u64, stream: u32) {
        if self.history.threshold_ms == 0 {
            return;
        }
        let Some((number, start, owner)) = self.previous.replace((frame, at, stream)) else {
            self.first = frame;
            return;
        };
        if number.checked_add(1) != Some(frame) || start >= at || owner != stream {
            self.flush(shared, true);
            self.first = frame;
            return;
        }
        self.last = number;
        let took = at - start;
        if took > u64::from(self.history.threshold_ms) * 1_000_000 {
            // The recording already owns the event blocks. Store frame bounds so
            // overlapping triggers share their history and never duplicate blocks.
            self.pending.push_back(Trigger {
                frame: number,
                at: start,
                took,
                first: self
                    .first
                    .max(number.saturating_sub(u64::from(self.history.before))),
                stream,
            });
        }
        self.flush(shared, false);
    }

    pub fn flush(&mut self, shared: &Shared, finish: bool) {
        while let Some(h) = self.pending.front() {
            if !finish && self.last - h.frame < u64::from(self.history.after) {
                break;
            }
            shared.fact(
                Hitch::CODE,
                h.at,
                h.stream,
                &[h.frame, h.took, h.first, self.last],
                None,
            );
            self.pending.pop_front();
        }
    }
}
