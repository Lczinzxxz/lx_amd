//! The collector beside the title is Linux only (shared memory, /proc, ptrace-style reads). On
//! Windows the title process writes its own report (`crash_report_windows.rs`), so nothing here is
//! ever made: `prepare` refuses and the type has no value.

use std::convert::Infallible;
use std::path::PathBuf;
use std::time::Duration;

use pengvin_core::diagnostics::crash::{Crash, Kind};

use crate::run::RawFd;

#[allow(dead_code)]
pub struct Options {
    pub exe: PathBuf,
    pub title_dir: PathBuf,
    pub providers: Vec<PathBuf>,
    pub mods: Option<PathBuf>,
    pub mod_names: Option<std::collections::HashMap<String, String>>,
    pub dumps: Option<PathBuf>,
    pub fast_simulation: bool,
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Ended {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub requested: bool,
    pub gpu: bool,
    pub oom: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub kind: Kind,
    pub crash: Option<Crash>,
    pub minidump: Option<PathBuf>,
    pub detail: String,
}

pub struct Collector {
    never: Infallible,
}

impl Collector {
    pub fn prepare(_options: Options) -> std::io::Result<Self> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    pub fn fd(&self) -> RawFd {
        match self.never {}
    }

    pub fn observe_startup(&self) {
        match self.never {}
    }

    pub fn first_frame_ms(&self) -> Option<u32> {
        match self.never {}
    }

    pub fn attach(&self, _pid: i32) {
        match self.never {}
    }

    pub fn interrupted(&self, _code: i32) -> Option<bool> {
        match self.never {}
    }

    pub fn exiting(&self) -> bool {
        match self.never {}
    }

    pub fn serve(&self, _wait: Duration) -> bool {
        match self.never {}
    }

    pub fn hang(&self, _gpu: bool) -> bool {
        match self.never {}
    }

    pub fn overdue(&self, _stalled: Option<bool>) {
        match self.never {}
    }

    pub fn stopped(&self, _stall: &pengvin_core::diagnostics::perf::Stall) -> bool {
        match self.never {}
    }

    pub fn resumed(&self, _after: Duration) {
        match self.never {}
    }

    pub fn stops(&self) -> Vec<String> {
        match self.never {}
    }

    pub fn recovered(&self) {
        match self.never {}
    }

    pub fn finish(&self, _ended: &Ended) -> Report {
        match self.never {}
    }
}
