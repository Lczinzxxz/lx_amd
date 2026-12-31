//! Assemble the title's separate 256-sample group callbacks into a single timeline.
//! Use the SFX callback as the frame boundary. A repeated bus remains a fallback during startup.
use super::{FRAME, GAIN_DB};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub(super) enum Bus {
    Actuator,
    Speaker,
}
#[derive(Clone)]
struct Block {
    planes: [[f32; FRAME]; 4],
    seen: u8,
}
impl Block {
    fn new() -> Self {
        Self {
            planes: [[0.; FRAME]; 4],
            seen: 0,
        }
    }
    fn clear(&mut self, from: usize) {
        for plane in &mut self.planes[from..] {
            plane.fill(0.);
        }
    }
}
const MAX: usize = 8;
pub(super) struct Mixer {
    pending: Block,
    ready: VecDeque<Block>,
    start: Instant,
    tick: usize,
    offset: usize,
    primed: bool,
    pub(super) dropped: u64,
}
impl Default for Mixer {
    fn default() -> Self {
        Self {
            pending: Block::new(),
            ready: VecDeque::with_capacity(MAX),
            start: Instant::now(),
            tick: 0,
            offset: 0,
            primed: false,
            dropped: 0,
        }
    }
}
impl Mixer {
    fn publish(&mut self) {
        if self.ready.len() == MAX {
            self.ready.pop_front();
            self.dropped += 1;
            self.offset = 0;
        }
        self.ready
            .push_back(std::mem::replace(&mut self.pending, Block::new()));
    }

    pub(super) fn push_at(&mut self, tick: usize, bus: Bus, l: &[f32], r: &[f32]) {
        let mask = 1 << bus as u8;
        if self.pending.seen != 0 && (self.tick != tick || self.pending.seen & mask != 0) {
            self.publish();
        }
        if self.pending.seen == 0 {
            self.start = Instant::now();
        }
        self.tick = tick;
        self.pending.seen |= mask;
        let first = bus as usize * 2;
        self.pending.planes[first].copy_from_slice(l);
        self.pending.planes[first + 1].copy_from_slice(r);
    }
    pub(super) fn clear_voice(&mut self) {
        let first = 2;
        self.pending.clear(first);
        for b in &mut self.ready {
            b.clear(first);
        }
    }
    pub(super) fn clear_actuators(&mut self) {
        for b in self
            .ready
            .iter_mut()
            .chain(std::iter::once(&mut self.pending))
        {
            b.planes[0].fill(0.);
            b.planes[1].fill(0.);
        }
    }

    pub(super) fn fill(&mut self, out: &mut [[f32; 4]], voice: bool, usb: bool) {
        out.fill([0.; 4]);
        let ended = self.pending.seen != 0 && self.start.elapsed() >= Duration::from_millis(18);
        if ended {
            self.publish();
        }
        if !self.primed && self.ready.len() < 3 && !ended {
            return;
        }
        self.primed = true;
        let s = if voice {
            // Keep the existing USB speaker level and start the wireless speaker quietly.
            if usb { 1.0 } else { 10f32.powf(-16.0 / 20.) }
        } else {
            0.
        };
        let h = 10f32.powf(GAIN_DB / 20.);
        for (i, dest) in out.iter_mut().enumerate() {
            let Some(frame) = self.ready.front() else {
                if i == 0 {
                    self.primed = false;
                }
                break;
            };
            let at = self.offset;
            let source = &frame.planes;
            for c in 0..2 {
                dest[c] = (source[c + 2][at] * s).clamp(-1., 1.);
                let actuator = source[c][at] * h;
                // A wired pad's are clamped once their strength is applied.
                dest[c + 2] = if usb {
                    actuator
                } else {
                    actuator.clamp(-1., 1.)
                };
            }
            self.offset += 1;
            if self.offset == FRAME {
                self.offset = 0;
                self.ready.pop_front();
            }
        }
    }
}
