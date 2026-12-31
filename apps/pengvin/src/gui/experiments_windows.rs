//! Windows: experiments are Linux only (`pengvin-experiments` confines its runs with Landlock and seccomp and shows
//! them through Wayland). The page is hidden; this is what the rest of the launcher still calls.

use std::rc::Rc;

use pengvin_gui::slint::ComponentHandle;
use pengvin_gui::{Lab, RunFact};

use super::{App, view::s};

#[derive(Default)]
pub(super) struct Studio;

/// There is never one.
pub(super) enum Session {}

impl Session {
    pub(super) fn stop_for_play(&self) {
        match *self {}
    }

    pub(super) fn resume(&self) {
        match *self {}
    }
}

pub(super) fn fact(label: &str, value: impl AsRef<str>) -> RunFact {
    RunFact { label: s(label), value: s(value) }
}

impl App {
    pub(super) fn lab(&self) -> Lab<'_> {
        self.ui.global::<Lab>()
    }
    pub(super) fn wire_experiments(self: &Rc<Self>) {}
    pub(super) fn browse_experiments(&self) {}
    pub(super) fn picked_cards(&self) -> Vec<(u32, u32)> {
        Vec::new()
    }
    pub(super) fn show_lab_cards(&self, _labels: &[String]) {}
    pub(super) fn follow_picked_card(&self) {}
    pub(super) fn close_experiments(&self) {}
    pub(super) fn experiment_command(&self, _kind: &str, _value: &str) {}
    pub(super) fn dismiss_experiment_detail(&self) {}
    pub(super) fn experiment_back(&self, _event: &crate::gui::winit::event::WindowEvent) -> bool {
        false
    }
}
