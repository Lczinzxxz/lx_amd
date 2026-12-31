//! `far.rs` for Windows: nothing is covered. Its pages leave card memory for the title's address and come back by
//! `mremap`, which Windows has no counterpart of; pools the driver maps at the title's address take its place.

use std::ops::Range;

pub const UNIT: usize = 64 << 10;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Work {
    pub filled_pages: u64,
    pub moved_units: u64,
    pub opened_pages: u64,
    pub told_bytes: u64,
    pub found_bytes: u64,
    pub fault_ns: u64,
}

impl Work {
    pub fn since(self, _before: Self) -> Self {
        self
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Standing {
    pub written_units: u64,
    pub direct_units: u64,
    pub written_pages: u64,
}

pub struct Direct(());

pub fn work() -> Option<Work> {
    None
}

pub fn standing() -> Option<Standing> {
    None
}

pub fn keep_writes(_on: fn() -> bool, _code: Vec<Range<usize>>) {}

pub fn counts() -> [usize; 2] {
    [0; 2]
}

pub fn cover(_at: Range<usize>, _twin: usize) -> Result<(), String> {
    Err("Windows cannot move pages between two views of one memory".into())
}

pub fn holds(_at: usize, _len: usize) -> bool {
    false
}

pub fn move_units(_from: usize, _to: usize, _len: usize) -> usize {
    0
}

pub fn lent(_spot: usize, _at: usize, _len: usize) {}

pub fn read_through(_at: usize, _len: usize, _through: bool) {}

pub fn end(_at: usize) -> Option<bool> {
    None
}

pub fn covers(_at: usize, _len: usize) -> bool {
    false
}

pub fn direct(_at: usize) -> Option<Direct> {
    None
}

pub fn kept(_at: usize, _len: usize) -> Vec<Direct> {
    Vec::new()
}

pub fn open(_at: usize, _end: usize) {}

pub fn told(_at: usize, _len: usize) {}
