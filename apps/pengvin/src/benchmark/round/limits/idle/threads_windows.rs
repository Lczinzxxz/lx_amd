//! The busiest threads come from Linux's scheduler and perf counters; not read on Windows. The same names as `threads.rs`.

use serde::{Deserialize, Serialize};

pub(super) struct Before;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Thread {
    pub name: String,
    pub ran_ns: u64,
    pub queued_ns: u64,
    pub cycles: Option<u64>,
    pub instructions: Option<u64>,
}

impl Before {
    pub(super) fn now() -> Option<Self> {
        None
    }

    pub(super) fn busiest(self) -> Vec<Thread> {
        Vec::new()
    }
}

impl Thread {
    pub(super) fn rate(&self) -> Option<f64> {
        let cycles = self.cycles.filter(|&cycles| cycles != 0)?;
        Some(self.instructions? as f64 / cycles as f64)
    }
}
