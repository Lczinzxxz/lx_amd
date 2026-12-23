//! Outfits captured by LX Menu. The save provider keeps them beside the
//! title's blobs in the same committed slot revision.
use std::io::Read;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

pub(super) const FILE: &str = "lx-appearance-v1";
const HEADER: &str = "LX-APPEARANCE-1";
const MAX_RECORD: usize = 8190;
pub const MAX_FILE: usize = 16_400;

#[derive(Clone, Default)]
pub(super) struct Appearance([String; 2]); // Lucia, Jason

impl Appearance {
    pub(super) fn in_revision(dir: &Path) -> Self {
        let Ok(file) = std::fs::File::open(dir.join(FILE)) else {
            return Self::default();
        };
        let mut data = String::new();
        if file.take((MAX_FILE + 1) as u64).read_to_string(&mut data).is_err()
            || data.len() > MAX_FILE
            || !data.ends_with('\n')
        {
            return Self::default();
        }
        let mut lines = data.split_terminator('\n');
        let (Some(HEADER), Some(lucia), Some(jason), None) =
            (lines.next(), lines.next(), lines.next(), lines.next())
        else {
            return Self::default();
        };
        if !valid(lucia) || !valid(jason) {
            return Self::default();
        }
        Self([lucia.to_owned(), jason.to_owned()])
    }

    pub(super) fn encode(&self) -> Option<String> {
        (!self.0.iter().all(String::is_empty))
            .then(|| format!("{HEADER}\n{}\n{}\n", self.0[0], self.0[1]))
    }
}

fn valid(value: &str) -> bool {
    if value.is_empty() {
        return true;
    }
    if value.len() > MAX_RECORD {
        return false;
    }
    let Some((inventory, visual)) = value.split_once('|') else { return false };
    let ids = |list: &str| list.split(',').all(|id| id.len() == 8 && id.bytes().all(|b| b.is_ascii_hexdigit()));
    ids(inventory) && (visual.is_empty() || ids(visual))
}

#[derive(Default)]
struct State {
    epoch: u64,
    loaded: Appearance,
    current: Appearance,
}

static STATE: Mutex<State> = Mutex::new(State {
    epoch: 0,
    loaded: Appearance([String::new(), String::new()]),
    current: Appearance([String::new(), String::new()]),
});

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn loaded(slot: &str, appearance: Appearance) {
    let mut state = state();
    state.epoch = state.epoch.wrapping_add(1).max(1);
    state.current = appearance.clone();
    state.loaded = appearance;
    tracing::info!(slot, epoch = state.epoch, lucia = !state.loaded.0[0].is_empty(),
        jason = !state.loaded.0[1].is_empty(), "LX: story save loaded");
}

pub(super) fn for_save() -> Option<String> {
    state().current.encode()
}

/// Supplies the snapshot from the exact loaded slot once per generation.
/// A load with no outfit still advances the generation.
pub fn read_since(epoch: u64, output: &mut [u8]) -> (u64, usize) {
    let state = state();
    if state.epoch == epoch {
        return (epoch, 0);
    }
    let Some(snapshot) = state.loaded.encode() else { return (state.epoch, 0) };
    if output.len() < snapshot.len() {
        return (epoch, 0);
    }
    output[..snapshot.len()].copy_from_slice(snapshot.as_bytes());
    (state.epoch, snapshot.len())
}

/// Edits made by the plugin after it last observed a load. Reject an edit
/// from a wardrobe job that was still running when another slot loaded.
pub fn update(epoch: u64, character: u32, bytes: &[u8]) -> bool {
    let Ok(record) = std::str::from_utf8(bytes) else { return false };
    if !valid(record) {
        return false;
    }
    let mut state = state();
    if state.epoch != epoch {
        return false;
    }
    let Some(slot) = state.current.0.get_mut(character as usize) else { return false };
    *slot = record.to_owned();
    true
}
