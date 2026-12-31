use std::collections::HashMap;
use std::rc::Rc;

use pengvin_gui::locale::en;
use pengvin_gui::{Page, PreviewStage};
use pengvin_linux::drm::{ActiveMode, ConnectorInfo};

use super::reports::Trouble as Report;
use super::view::s;
use super::{Activity, App, Snapshot, post, said};
use crate::diagnostics;
use crate::install::Channel;
use crate::run::clock;
use crate::run::nouveau::{self, Asked};
use crate::run::preview::{self, Stage, Trouble};
use crate::setup::Step;
use crate::setup::firmware::{self, Firmware};
use crate::setup::nouveau::Module;

fn building() {
    post(|app| app.app().set_message(s(en("Building the kernel module. You are logged out when it’s ready."))));
}

const NVIDIA_VENDOR_ID: u16 = 0x10de;
/// Nouveau has no HDMI 2.1 FRL support; HDMI 2.0 TMDS caps at 600 MHz pixel clock.
const NOUVEAU_HDMI_MAX_CLOCK_KHZ: u32 = 600_000;
/// Nouveau has no DisplayPort DSC support; uncompressed DP 1.4 HBR3 (25.92 Gbps) caps at 864 MHz at 10 bpc / HDR
/// (and 1080 MHz at 8 bpc, which 4K 120 Hz at ~1188 MHz also exceeds).
const NOUVEAU_DP_MAX_CLOCK_KHZ: u32 = 864_000;

fn mode_exceeds_nouveau(connector: &ConnectorInfo) -> Option<ActiveMode> {
    if connector.vendor_id.is_some_and(|vendor| vendor != NVIDIA_VENDOR_ID) {
        return None;
    }
    let mode = connector.mode?;
    if mode.width == 0 || mode.height == 0 || mode.clock_khz == 0 {
        return None;
    }
    let limit = if connector.name.starts_with("HDMI-") {
        NOUVEAU_HDMI_MAX_CLOCK_KHZ
    } else if connector.name.starts_with("DP-") || connector.name.starts_with("eDP-") {
        NOUVEAU_DP_MAX_CLOCK_KHZ
    } else {
        return None;
    };
    (mode.clock_khz > limit).then_some(mode)
}

fn driver_switch_mode_warning(
    connectors: &[ConnectorInfo],
    monitor_names: &HashMap<String, String>,
) -> String {
    let mut over: Vec<(&ConnectorInfo, ActiveMode)> = connectors
        .iter()
        .filter_map(|c| mode_exceeds_nouveau(c).map(|m| (c, m)))
        .collect();
    if over.is_empty() {
        return String::new();
    }
    over.sort_by_key(|(_, mode)| std::cmp::Reverse(mode.clock_khz));
    let (conn, mode) = over[0];
    let display = monitor_names.get(&conn.name).map(String::as_str).unwrap_or(&conn.name);
    let size = format!("{}x{}", mode.width, mode.height);
    let hz = mode.refresh_hz.to_string();
    if over.len() == 1 {
        said(
            en("{display} is set to {size} at {hz} Hz. The preview’s driver may lose signal at this refresh rate; lower it in your display settings before switching."),
            &[("display", display), ("size", &size), ("hz", &hz)],
        )
    } else {
        let extra = (over.len() - 1).to_string();
        said(
            en("{display} ({size} at {hz} Hz) and {extra} other display(s) may lose signal on the preview’s driver at these refresh rates; lower them in your display settings before switching."),
            &[("display", display), ("size", &size), ("hz", &hz), ("extra", &extra)],
        )
    }
}

fn shown(stage: Option<Stage>) -> PreviewStage {
    match stage {
        None => PreviewStage::None,
        Some(Stage::Nightly) => PreviewStage::Nightly,
        Some(Stage::Card) => PreviewStage::Card,
        Some(Stage::Kernel) => PreviewStage::Kernel,
        Some(Stage::Firmware) => PreviewStage::Firmware,
        Some(Stage::Setup) => PreviewStage::Setup,
        Some(Stage::Update) => PreviewStage::Update,
        Some(Stage::Switch) => PreviewStage::Driver,
        Some(Stage::Keep) => PreviewStage::Keep,
        Some(Stage::Picked) => PreviewStage::Picked,
        Some(Stage::Ready) => PreviewStage::Ready,
    }
}

impl App {
    fn preview_stage(&self) -> Option<Stage> {
        self.state.borrow().snapshot.as_ref()?.loaded.as_ref().ok()?.preview
    }

    pub(super) fn show_preview(&self, snapshot: &Snapshot) {
        let app = self.app();
        let stage = snapshot.loaded.as_ref().ok().and_then(|loaded| loaded.preview);
        app.set_preview(shown(stage));
        app.set_preview_driver(snapshot.loaded.as_ref().is_ok_and(|loaded| loaded.preview_driver()));
        let trouble = stage.and_then(|_| preview::trouble()).map(|trouble| match trouble {
            Trouble::Card => en("The graphics card stopped in your last session."),
            Trouble::Computer => en("Your PC stopped during your last session."),
        });
        app.set_preview_trouble(s(trouble.unwrap_or_default()));
        let slower = snapshot.loaded.as_ref().ok().and_then(|loaded| loaded.slower_without.as_deref());
        app.set_driver_switch_slower(s(slower.unwrap_or_default()));
        app.set_preview_undone(s(nouveau::undone(stage == Some(Stage::Switch)).unwrap_or_default()));
        let warning = driver_switch_mode_warning(&snapshot.connectors, &self.state.borrow().monitor_names);
        app.set_driver_switch_mode_warning(s(warning));
    }

    pub(super) fn refresh_driver_switch_mode_warning(&self) {
        let state = self.state.borrow();
        let warning = state
            .snapshot
            .as_ref()
            .map(|snapshot| driver_switch_mode_warning(&snapshot.connectors, &state.monitor_names))
            .unwrap_or_default();
        drop(state);
        self.app().set_driver_switch_mode_warning(s(warning));
    }

    /// Once what the player asked to set up is built, the next step comes up by itself.
    pub(super) fn go_on_with_preview(&self) {
        let stage = self.preview_stage();
        if std::mem::take(&mut self.state.borrow_mut().previewing) && stage == Some(Stage::Switch) {
            let app = self.app();
            app.set_setup_open(false);
            app.set_driver_switch_back(false);
            app.set_driver_switch_open(true);
        }
    }

    fn preview_accepted(&self) -> bool {
        self.state.borrow().preferences.nvidia_preview()
            && preview::trouble().is_none()
            && (self.desk.borrow().snapshot.consent.stability
                || diagnostics::snapshot().is_ok_and(|snapshot| snapshot.consent.stability))
    }

    fn play(&self) {
        match self.preview_stage() {
            None => self.start(Activity::Playing),
            Some(Stage::Nightly) => {
                let saved = self.state.borrow_mut().preferences.set_update_channel(Channel::Unstable);
                self.preference_saved(saved);
                self.app().set_page(Page::Updates);
            }
            Some(Stage::Card | Stage::Kernel) => {}
            Some(Stage::Keep) => self.ask_driver(nouveau::keep),
            Some(stage) if self.preview_accepted() => self.preview(stage),
            Some(_) => self.app().set_preview_open(true),
        }
    }

    fn preview(&self, stage: Stage) {
        match stage {
            Stage::Firmware => self.app().set_firmware_open(true),
            Stage::Setup | Stage::Update => {
                self.state.borrow_mut().previewing = true;
                self.start(Activity::SettingUp(Step::Nouveau));
            }
            Stage::Switch => {
                self.app().set_driver_switch_back(false);
                self.app().set_driver_switch_open(true);
            }
            _ => self.start(Activity::Playing),
        }
    }

    fn accept_preview(&self) {
        preview::settled();
        self.app().set_preview_trouble(s(""));
        let saved = self.state.borrow_mut().preferences.accept_nvidia_preview();
        self.preference_saved(saved);
        self.changed_diagnostics(en("Couldn’t save the choice: {error}"), || {
            let snapshot = diagnostics::snapshot().map_err(|error| error.to_string())?;
            diagnostics::save(diagnostics::Consent { stability: true, ..snapshot.consent }, snapshot.epoch)
        });
        if let Some(stage) = self.preview_stage() {
            self.preview(stage);
        }
    }

    fn firmware(&self) -> Option<Firmware> {
        let state = self.state.borrow();
        let loaded = state.snapshot.as_ref()?.loaded.as_ref().ok()?;
        Some(Firmware::of(&loaded.resolved.settings))
    }

    fn accept_firmware(&self) {
        let Some(firmware) = self.firmware() else { return };
        match firmware.license().accept() {
            Ok(()) => self.preview(Stage::Setup),
            Err(error) => self.app().set_message(s(said(en("Couldn’t save the choice: {error}"), &[("error", &error.to_string())]))),
        }
    }

    fn switch_driver(&self, preview: bool) {
        let module = preview.then(|| {
            let state = self.state.borrow();
            let loaded = state.snapshot.as_ref()?.loaded.as_ref().ok()?;
            Some(Module::of(&loaded.resolved.settings))
        });
        let firmware = self.firmware();
        match module {
            Some(None) => {}
            Some(module) => self.ask_driver(move || nouveau::ask(module.as_ref(), firmware.as_ref(), building)),
            None => self.ask_driver(move || nouveau::ask(None, firmware.as_ref(), || {})),
        }
    }

    fn ask_driver(&self, ask: impl FnOnce() -> Asked + Send + 'static) {
        if self.app().get_driver_asking() {
            return;
        }
        self.app().set_driver_asking(true);
        std::thread::spawn(move || {
            let asked = ask();
            post(move |app| {
                app.app().set_driver_asking(false);
                if let Asked::Failed(why) = asked {
                    let log = format!("{}\n{why}\n{}", nouveau::machine(), nouveau::build_log(&why));
                    app.desk.borrow_mut().failed(Report::switch(clock::now() as u64, &log));
                    app.app().set_message(s(said(en("Could not switch the driver: {why}"), &[("why", &said(&why, &[]))])));
                }
                app.refresh();
            });
        });
    }

    pub(super) fn wire_preview(self: &Rc<Self>) {
        let app = self.app();
        let me = self.clone();
        app.on_play(move || me.play());
        let me = self.clone();
        app.on_accept_preview(move || me.accept_preview());
        let me = self.clone();
        app.on_switch_driver(move |preview| me.switch_driver(preview));
        let me = self.clone();
        app.on_accept_firmware(move || me.accept_firmware());
        app.on_open_nvidia_license(|| super::open(firmware::LICENSE));
    }
}
