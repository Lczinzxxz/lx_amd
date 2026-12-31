//! The slots whose samplers carry the running upscaler's mip bias, kept so that a switch can give them the next one's.
//!
//! The title makes them again only when the size it renders at changes. XeSS asks for one mip less than FSR and DLSS at
//! the same size, so after a switch between them every texture stayed as sharp as the upscaler before had it.
//!
//! Slots and not words: where the upscaler asks for no bias, such a sampler holds the words of one that never follows.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

use super::mirror;
use super::slot::write_slot16;
use crate::d3d12x::backend::SamplerDesc;

type Words = [u32; 4];

/// What each slot with the upscaler's bias was made from, by its address.
#[derive(Default)]
struct Slots(BTreeMap<u64, SamplerDesc>);

static SLOTS: Mutex<Slots> = Mutex::new(Slots(BTreeMap::new()));

fn slots() -> MutexGuard<'static, Slots> {
    SLOTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The slots there no longer hold what they were made from: their heap goes, or a new one takes its memory.
pub(super) fn forget(start: u64, bytes: u64) {
    slots().forget(start, bytes);
}

pub(crate) fn write(at: u64, desc: Option<&SamplerDesc>) {
    slots().write(at, desc, super::sampler_words);
}

pub(super) fn copy(dst: u64, src: u64, bytes: u64) {
    slots().copy(dst, src, bytes);
}

/// Gives the samplers in the title's heaps the bias of the upscaler that runs now.
pub fn follow_upscaler() {
    let changed = slots().follow(super::sampler_words);
    if changed != 0 {
        tracing::info!(slots = changed, "the title's samplers take the mip bias of the upscaler switched to");
    }
}

impl Slots {
    fn forget(&mut self, start: u64, bytes: u64) {
        while let Some((&at, _)) = self.0.range(start..start + bytes).next() {
            self.0.remove(&at);
        }
    }

    fn write(&mut self, at: u64, desc: Option<&SamplerDesc>, words: impl Fn(&SamplerDesc) -> Words) {
        self.0.remove(&at);
        if let Some(desc) = desc.filter(|desc| at != 0 && super::takes_world_bias(desc)) {
            self.0.insert(at, *desc);
        }
        write_slot16(at, desc.map_or([0; 4], words));
    }

    fn copy(&mut self, dst: u64, src: u64, bytes: u64) {
        let copied: Vec<_> = self.0.range(src..src + bytes).map(|(at, desc)| (at - src + dst, *desc)).collect();
        self.forget(dst, bytes);
        self.0.extend(copied);
        // SAFETY: the title asked for the copy between these slots of its heaps.
        unsafe { std::ptr::copy(src as *const u8, dst as *mut u8, bytes as usize) };
        mirror::samplers_written(dst, bytes);
    }

    /// How many slots changed.
    fn follow(&self, words_now: impl Fn(&SamplerDesc) -> Words) -> usize {
        let mut changed = 0;
        for (&at, desc) in &self.0 {
            let now = words_now(desc);
            // SAFETY: a slot of a heap the title still holds; `forget` waits for this lock.
            if unsafe { (at as *const Words).read_unaligned() } != now {
                write_slot16(at, now);
                changed += 1;
            }
        }
        changed
    }
}
