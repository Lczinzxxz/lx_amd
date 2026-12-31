//! Host glue between the studio interface (`App`) and the world machine, in the UI crate so it is host-tested and the DLL
//! only has to call ONE function per tick. It exists so the DLL source never names the machine's inputs, commands or
//! recovery calls (the `wears-pure` audit bans those tokens in `dll/src`).
//!
//! What a tick does, in order, with a world (the read-only adapter's machine, `studio_adapter = on`):
//! 1. drains the panel's actions and turns them into machine inputs through `studio_bridge::apply_panel_actions`, which
//!    sends only Retry and Discard of a KEPT record (never an `Open`; Enter and Leave come back as ignored);
//! 2. assesses facet availability by READS only (`StudioWorld::assess_facets`, at most once a second and only while the
//!    machine is Closed or Off);
//! 3. sets the world status, the entry decision and refusal from core's own gate information;
//! 4. sets `studio_active` ONLY from the machine's real phase being Active, never forced;
//! 5. sets `camera_applied` ONLY when a read-back confirms (none exists today, so it stays false: "requested");
//! 6. sets the camera key hint from the real key map;
//! 7. drains the model browser's actions: `Apply` and `SwitchBack` are answered with `LIVE_OPS_DISABLED` and logged
//!    (bounded); no game call exists on this path; each answer calls `App::set_action_result`, which re-enables the
//!    button (an Apply is idempotent while one is in flight: the widget queues no second one until then). The other
//!    browser actions are bookkeeping for the UI.
//! Without a world (no adapter running) the panel shows the facets as "not assessed" and entry as refused.
//!
//! Nothing here touches the game: it only reads the machine's public getters and the `World`'s read-only gate info.

use cac_core::{Environment, GateInfo, RecordStore, StudioWorld, World, WorldPhase};

use crate::app::{App, Tone};
use crate::keymap;
use crate::model_browser::{BrowserAction, PendingOp};
use crate::studio_bridge::{apply_entry, apply_panel_actions, apply_retry_note, check_entry, env_availability, studio_status, AVAILABILITY_NOT_ASSESSED};
use crate::world_status::{FacetAvail, FacetName, FacetStatusView, WorldStatusView};

/// What a model Apply or Switch back is answered with while no live game operation exists.
pub const LIVE_OPS_DISABLED: &str = "Not available: live game operations are disabled";
/// Facet availability is read again at most this often (milliseconds).
pub const ASSESS_EVERY_MS: u64 = 1000;
/// Log lines this glue returns over a whole run; after that it keeps answering the UI and logs nothing more.
pub const LOG_MAX: usize = 40;

/// What the host READ BACK about the camera. `None` (no read-back path, today's DLL) keeps "requested".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CameraReadBack {
    /// The game's camera, read back, equals what was requested.
    pub matches_request: bool,
}

/// The machine, its world and its record store, as the adapter owns them.
pub struct HostWorld<'a> {
    pub sw: &'a mut StudioWorld,
    pub world: &'a mut dyn World,
    pub store: &'a mut dyn RecordStore,
}

/// What one tick did, for the caller's log and for tests.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HostReport {
    /// Lines for the DLL's log (bounded by `LOG_MAX` over the whole run).
    pub log: Vec<String>,
    /// Model Apply and Switch back requests answered with `LIVE_OPS_DISABLED` this tick.
    pub refused_model_ops: usize,
    /// A Retry or Discard of a kept record was sent to the machine.
    pub recovery_sent: bool,
    /// Panel actions that were not acted on (Enter, Leave, or Retry and Discard with no kept record).
    pub ignored_panel_actions: usize,
}

#[derive(Debug, Default)]
pub struct StudioHost {
    last_assess_ms: Option<u64>,
    logged: usize,
}

impl StudioHost {
    pub fn new() -> StudioHost {
        StudioHost::default()
    }

    fn log(&mut self, r: &mut HostReport, line: String) {
        if self.logged < LOG_MAX {
            self.logged += 1;
            r.log.push(line);
            if self.logged == LOG_MAX {
                r.log.push("studio_ui: log limit reached, no more studio_ui lines (the interface keeps answering)".to_string());
            }
        }
    }

    /// One UI-thread tick. `world` is `None` while no adapter exists; `camera` is `None` while no read-back path exists.
    pub fn tick(&mut self, app: &mut App, world: Option<HostWorld<'_>>, camera: Option<CameraReadBack>, now_ms: u64) -> HostReport {
        let mut rep = HostReport::default();
        // the Character screen offers the studio panel only while a host feeds it
        app.set_studio_entry_enabled(true);
        let selected = app.selected_environment();
        let panel_actions = app.take_panel_actions();
        match world {
            Some(w) => {
                let applied = apply_panel_actions(panel_actions, w.sw, w.world, w.store, now_ms);
                rep.recovery_sent = applied.retried || applied.discarded;
                rep.ignored_panel_actions = applied.ignored.len();
                if !applied.ignored.is_empty() && applied.ignored.iter().any(|a| matches!(a, crate::studio_panel::PanelAction::Enter | crate::studio_panel::PanelAction::Leave)) {
                    app.show_notice("Entering the studio is not available: live game operations are disabled", Tone::Warn);
                }
                let due = self.last_assess_ms.is_none_or(|t| now_ms.saturating_sub(t) >= ASSESS_EVERY_MS);
                if due {
                    self.last_assess_ms = Some(now_ms);
                    let _ = w.sw.assess_facets(w.world);
                }
                let gate: Option<GateInfo> = w.world.gate_info().ok();
                let check = check_entry(gate.as_ref(), selected, None, |e: Environment| e.availability());
                let mut view = studio_status(w.sw);
                apply_entry(&mut view, &check, env_availability(|e: Environment| e.availability(), &[]));
                apply_retry_note(&mut view, &applied);
                app.set_world_status(view);
                app.set_entry_refusal(check.refusal);
                // never forced: only the machine's real phase says the studio is active
                app.set_studio_active(w.sw.phase() == WorldPhase::Active);
            }
            None => {
                // no adapter: nothing was read, so nothing is claimed. Facets are "not assessed", entry is refused
                // (game state not sampled), and a stale studio is switched off.
                if !panel_actions.is_empty() {
                    rep.ignored_panel_actions = panel_actions.len();
                    app.show_notice("Not available: no world is connected (studio_adapter is off)", Tone::Warn);
                }
                let check = check_entry(None, selected, None, |e: Environment| e.availability());
                let mut view = WorldStatusView::closed();
                view.facets = FacetName::ALL.iter().map(|&f| FacetStatusView::new(f, FacetAvail::Unverified(AVAILABILITY_NOT_ASSESSED.to_string()))).collect();
                apply_entry(&mut view, &check, env_availability(|e: Environment| e.availability(), &[]));
                app.set_world_status(view);
                app.set_entry_refusal(check.refusal);
                app.set_studio_active(false);
            }
        }
        // the camera: applied only on a confirming read-back
        app.set_camera_applied(camera.is_some_and(|c| c.matches_request));
        app.set_camera_key_hint(Some(keymap::camera_key_hint()));
        // model operations: nothing reaches the game
        for a in app.take_browser_actions() {
            match a {
                BrowserAction::Apply { key, mechanism, protagonist } => {
                    rep.refused_model_ops += 1;
                    self.log(&mut rep, format!("studio_ui: model Apply {key:#x} ({mechanism:?}, {protagonist:?}) NOT performed: {LIVE_OPS_DISABLED}"));
                    app.show_notice(LIVE_OPS_DISABLED, Tone::Warn);
                    // answered (refused): the Apply button is usable again
                    app.set_action_result(PendingOp::Apply);
                }
                BrowserAction::SwitchBack => {
                    rep.refused_model_ops += 1;
                    self.log(&mut rep, format!("studio_ui: model Switch back NOT performed: {LIVE_OPS_DISABLED}"));
                    app.show_notice(LIVE_OPS_DISABLED, Tone::Warn);
                    app.set_action_result(PendingOp::SwitchBack);
                }
                BrowserAction::Select(_) | BrowserAction::SetMechanism(_) | BrowserAction::ToggleExperimental(_) | BrowserAction::AddBody(_) | BrowserAction::Close => {}
            }
        }
        rep
    }
}
