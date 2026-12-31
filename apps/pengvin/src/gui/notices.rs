use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use crate::install::{Channel, Offer};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CheckMode {
    Notify,
    Manual,
    AutoUpdate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    Idle,
    Checking,
    Current,
    /// No newer release is on this computer, and nobody was asked for one.
    Unasked,
    Available(Offer),
    Failed(String),
}

pub struct Notices {
    pub enabled: bool,
    pub channel: Channel,
    /// Where the last check looked; a change checks again.
    pub source: crate::install::UpdateSource,
    pub check_id: u64,
    pub check: Check,
    /// When the last check that asked for new releases ended, whatever it found. Counts on while the PC sleeps.
    pub checked_at: Option<SystemTime>,
    /// Ends the sync that runs in the background.
    pub sync: Option<Arc<AtomicBool>>,
}

impl Notices {
    pub fn end_sync(&mut self) {
        if let Some(ended) = self.sync.take() {
            ended.store(true, Ordering::Relaxed);
        }
    }
}
