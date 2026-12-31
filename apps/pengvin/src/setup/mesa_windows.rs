//! Windows runs on the card maker's own Vulkan driver: there is no Mesa to build. The same names as `mesa.rs`.

use std::path::{Path, PathBuf};

use pengvin_core::mesa::Driver;

use crate::run::Reporter;
use crate::run::failure::Failure;
use crate::settings::Settings;

pub struct Mesa {
    driver: Driver,
    place: PathBuf,
}

#[allow(dead_code)]
pub enum Installed {
    Missing,
    Broken { why: String },
    Stale,
    Current,
}

fn none() -> Failure {
    Failure::Requirement("The patched Mesa driver is for Linux; Windows uses the card's own driver".into())
}

impl Mesa {
    pub fn of(settings: &Settings) -> Self {
        Self::for_driver(settings, Driver::Radv)
    }

    pub fn for_driver(settings: &Settings, driver: Driver) -> Self {
        Self { driver, place: settings.paths.deps.join("mesa-inst") }
    }

    pub fn driver(&self) -> Driver {
        self.driver
    }

    pub fn plan(&self) -> Result<String, Failure> {
        Err(none())
    }

    pub fn run(&self, _reporter: &Reporter) -> Result<(), Failure> {
        Err(none())
    }

    pub fn installed(&self) -> Installed {
        Installed::Missing
    }

    pub fn place(&self) -> &Path {
        &self.place
    }

    pub fn removal_plan(&self, _settings: &Settings) -> (Vec<PathBuf>, Option<PathBuf>) {
        (Vec::new(), None)
    }

    pub fn removable(&self, _settings: &Settings) -> bool {
        false
    }

    pub fn remove(&self, _settings: &Settings, _reporter: &Reporter) -> Result<(), Failure> {
        Err(none())
    }

    pub fn title(&self) -> &'static str {
        self.driver.title()
    }

    pub fn runs_this_version(&self) -> bool {
        false
    }
}

/// What this system lacks to build a driver: here it comes ready-made.
pub fn missing(_driver: Driver) -> Option<String> {
    Some("a Linux system".into())
}

pub fn probe_mismatch(_settings: &Settings) -> Option<String> {
    None
}

/// What a driver built by setup came from. Ours comes ready-made, so there is nothing to tell.
pub struct Identity {
    pub pin: String,
    pub current: bool,
}

pub fn identity(_settings: &Settings, _icd: &std::path::Path) -> Option<Identity> {
    None
}

/// Nothing is built on Windows, so nothing is needed for it.
pub(super) const NVK_NEEDS: [super::tool::Need; 0] = [];
