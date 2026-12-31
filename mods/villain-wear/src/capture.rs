//! The seam between the player build and the testkit's card capture and photo session. With the `testkit`
//! feature each function forwards to the driver; without it each is a no-op (the capture is never on), so no
//! call site needs a `cfg` of its own.

#[cfg(feature = "testkit")]
pub(crate) use crate::card_capture::{
    add_outfits, capture_body, facing_override, is_on, owner_input, section_changed_for_menu, set_catalog, takeover_event,
    takeover_seen, ui_tick,
};

/// The section view a testkit driver wants shown instead of the owner's (the tint test's, else the card capture's).
#[cfg(feature = "testkit")]
pub(crate) fn view_override() -> Option<u8> {
    crate::tint_test::view_override().or_else(crate::card_capture::view_override)
}

/// Mod load: reads the testkit's switches from the render config.
#[cfg(feature = "testkit")]
pub(crate) fn configure(cfg: &str) {
    crate::card_capture::configure(cfg);
    crate::photo_spot::configure(cfg);
}

/// Mod load, from the probe configuration: the testkit's recolour, fur, tint, shop camera and native trace tools read
/// their switches. True when one of them writes to the probe log.
#[cfg(feature = "testkit")]
pub(crate) fn configure_tools(base: usize, cfg: &str) -> bool {
    crate::recolor_test::configure(base, cfg);
    crate::fur_probe::configure(base, cfg);
    crate::tint_test::configure(cfg);
    crate::fur_capture::configure(cfg);
    crate::shop_cam_log::configure(cfg);
    crate::native_trace::configure(cfg);
    crate::shop_cam_log::on() || crate::native_trace::on()
}

#[cfg(feature = "testkit")]
pub(crate) fn shutdown() {
    crate::card_capture::shutdown();
}

/// UI thread: the Looks tab's "Set photo spot" press and the photo session's notices.
#[cfg(feature = "testkit")]
pub(crate) fn photo_spot_ui(app: &mut cac_ui::app::App) {
    if app.take_photo_spot() {
        crate::photo_spot::request_set();
    }
    for (text, good) in crate::photo_spot::take_notes() {
        app.show_notice(&text, if good { cac_ui::app::Tone::Good } else { cac_ui::app::Tone::Warn });
    }
}

/// The in-mod scripted test suite (`test_suite = on`): load, event, log line and worn-item feeds, the menu
/// open / close it asks for, and its per-frame step.
#[cfg(feature = "testkit")]
#[allow(unused_imports)] // the Windows lib does not feed the suite its log and config lines yet
pub(crate) use crate::test_suite::{
    configure as test_configure, observe_event as test_event, observe_log as test_log, observe_worn as test_worn,
    ui_tick as test_ui_tick,
};

/// UI thread, beside the menu key: true when the test suite wants the menu toggled from its current state.
#[cfg(feature = "testkit")]
pub(crate) fn test_menu_toggle(open: bool) -> bool {
    match crate::test_suite::take_menu_want() {
        Some(want) => want != open,
        None => false,
    }
}

/// Whether the test suite listens for probe events (so `emit_lazy` builds them without a probe log).
#[cfg(feature = "testkit")]
pub(crate) fn test_on() -> bool {
    crate::test_suite::on()
}

#[cfg(not(feature = "testkit"))]
mod off {
    use crate::probe_logic::TPhase;

    pub(crate) fn add_outfits(_ids: &[u32], _body: u64) {}
    pub(crate) fn capture_body(player: Option<u64>, _copy_model: u64, _copy_is_ours: bool, _parlor: bool) -> Option<u64> {
        player
    }
    pub(crate) fn facing_override() -> Option<f32> {
        None
    }
    pub(crate) fn is_on() -> bool {
        false
    }
    pub(crate) fn owner_input(_raw: &cac_ui::presenter::RawFrame) -> bool {
        false
    }
    /// Without a capture the menu hears of exactly the changes of the wanted view.
    pub(crate) fn section_changed_for_menu(_owner_view: u8, changed: bool) -> bool {
        changed
    }
    pub(crate) fn set_catalog(_catalog: &std::sync::Arc<cac_core::Catalog>) {}
    pub(crate) fn takeover_event(_ev: &str, _kv: &[(&str, String)]) {}
    /// The browser's card cache follows the played body until the overlay sets the edited target's.
    pub(crate) fn takeover_seen(
        _phase: &TPhase,
        _stand_in: Option<(usize, u32, Option<&[u32]>)>,
        _copy: usize,
        body: Option<u64>,
        _parlor: bool,
    ) {
        if let Some(b) = body {
            if cac_ui::capture_cache::body() == 0 {
                cac_ui::capture_cache::set_body(b);
            }
        }
    }
    pub(crate) fn ui_tick(_menu_open: bool, _owner_input: bool) {}
    pub(crate) fn view_override() -> Option<u8> {
        None
    }
    /// Release builds still load read-only HD card packs (`villain-wear-captures-cutout` / `villain-wear-captures`)
    /// when present in the data directory or `villain-wear-assets`, even though live capture writing is compiled out.
    pub(crate) fn configure(cfg_text: &str) {
        use cac_ui::capture_cache as cc;
        let custom_dir = crate::probe_logic::config_value(cfg_text, "card_capture_dir")
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.contains('/') && !s.contains('\\') && !s.contains(".."));
        let dir_name = custom_dir.unwrap_or(cc::DIR);
        let mut try_dirs = Vec::new();
        if let Some(d) = crate::beside(dir_name) {
            try_dirs.push(d);
        }
        if custom_dir.is_none() {
            if let Some(assets_root) = crate::assets_dir() {
                let ext = assets_root.join(cc::DIR);
                if !try_dirs.contains(&ext) {
                    try_dirs.push(ext);
                }
            }
            for root in crate::platform::asset_roots() {
                let ext = root.join(cc::DIR);
                if !try_dirs.contains(&ext) {
                    try_dirs.push(ext);
                }
            }
        }
        for d in &try_dirs {
            match cc::CaptureCache::load_dir(d) {
                Ok((c, ld)) if !c.is_empty() => {
                    crate::log(&format!(
                        "card_capture: {} captures + {} cutouts shown from {} ({} bad lines skipped); capturing off",
                        c.len(),
                        c.cutout_len(),
                        d.display(),
                        ld.bad
                    ));
                    cc::install(Some(std::sync::Arc::new(c)));
                    return;
                }
                Ok(_) => {}
                Err(e) => crate::log(&format!("card_capture: captures not read from {}: {e}", d.display())),
            }
        }
    }
    pub(crate) fn configure_tools(_base: usize, _cfg: &str) -> bool {
        false
    }
    pub(crate) fn shutdown() {
        cac_ui::capture_cache::install(None);
    }
    pub(crate) fn photo_spot_ui(_app: &mut cac_ui::app::App) {}
    pub(crate) fn test_configure(_cfg: &str) {}
    pub(crate) fn test_event(_ev: &str, _kv: &[(&str, String)]) {}
    pub(crate) fn test_log(_line: &str) {}
    pub(crate) fn test_worn(_items: impl IntoIterator<Item = u32>) {}
    pub(crate) fn test_ui_tick(_app: &mut cac_ui::app::App) {}
    pub(crate) fn test_menu_toggle(_open: bool) -> bool {
        false
    }
    pub(crate) fn test_on() -> bool {
        false
    }
}
#[cfg(not(feature = "testkit"))]
pub(crate) use off::*;
