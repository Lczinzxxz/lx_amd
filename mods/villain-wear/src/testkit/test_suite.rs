//! In-mod scripted test suite, the title side. Pure logic, script format and tests: `test_suite_logic`.
//!
//! `test_suite = on` (default off) in the render config: once the player's body is known and `test_suite_delay_s`
//! (default 5) has passed, the script `villain-wear-tests.txt` beside the config runs on the UI thread and the result
//! goes to `villain-wear-tests-report.txt`. Steps act through the calls the menu itself makes (the takeover pick and
//! commands, the App's zone setters, the Body tab's skin tone swatches, the menu open / close path in overlay.rs); checks read the probe events, the
//! log lines and the worn items the mod already has. A script with a bad line runs nothing and the report lists the
//! bad lines.

use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU8;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Mutex;
use std::time::Instant;

use crate::test_suite_logic::{self as l, Act, Runner};

pub const SCRIPT_FILE: &str = "villain-wear-tests.txt";
pub const REPORT_FILE: &str = "villain-wear-tests-report.txt";
const DEFAULT_DELAY_S: u64 = 5;

static ON: AtomicBool = AtomicBool::new(false);
static DELAY_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(DEFAULT_DELAY_S * 1000);
static RUNNER: Mutex<Option<Runner>> = Mutex::new(None);
static STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
/// What the runner wants of the menu: 0 nothing, 1 open, 2 close (overlay.rs, beside the menu key).
static MENU_WANT: AtomicU8 = AtomicU8::new(0);
/// The body became known at this many ms since start (0 = not yet).
static READY_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Whether the current test changed `body_shape` size away from `own` (`None`) or enabled `experimental_sliders`.
static SIZE_DIRTY: AtomicBool = AtomicBool::new(false);
static EXP_SLIDERS_DIRTY: AtomicBool = AtomicBool::new(false);

fn cleanup_size_if_dirty() {
    let size_dirty = SIZE_DIRTY.swap(false, Relaxed);
    let exp_dirty = EXP_SLIDERS_DIRTY.swap(false, Relaxed);
    if size_dirty {
        let _ = cac_body_pure::shared::ui_set_size(None);
        cac_core::menu_settings::ui_set(cac_core::menu_settings::EXPERIMENTAL_SLIDERS, 0.0);
        let _ = cac_body_pure::set_experimental(false);
        crate::log("test_suite: cleanup reset size=own experimental_sliders=off");
    } else if exp_dirty {
        cac_core::menu_settings::ui_set(cac_core::menu_settings::EXPERIMENTAL_SLIDERS, 0.0);
        let _ = cac_body_pure::set_experimental(false);
        crate::log("test_suite: cleanup reset experimental_sliders=off");
    }
}

fn now_ms() -> u64 {
    STARTED.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// Whether the suite runs (`test_suite = on` and the script parsed).
pub fn on() -> bool {
    ON.load(Relaxed)
}

/// Main thread at load.
pub fn configure(cfg_text: &str) {
    let on = crate::probe_logic::config_value(cfg_text, "test_suite").is_some_and(|v| v.eq_ignore_ascii_case("on"));
    ON.store(on, Relaxed);
    if let Some(s) = crate::probe_logic::config_value(cfg_text, "test_suite_delay_s").and_then(|v| v.parse::<u64>().ok()) {
        DELAY_MS.store(s * 1000, Relaxed);
    }
    if !on {
        return;
    }
    let _ = now_ms();
    let text = crate::beside_read(SCRIPT_FILE).and_then(|p| std::fs::read_to_string(p).ok());
    match text.as_deref().map(l::parse) {
        Some(Ok(tests)) => {
            SIZE_DIRTY.store(false, Relaxed);
            EXP_SLIDERS_DIRTY.store(false, Relaxed);
            crate::log(&format!("test_suite: {} tests from {SCRIPT_FILE}", tests.len()));
            *RUNNER.lock().unwrap_or_else(|e| e.into_inner()) = Some(Runner::new(tests));
        }
        Some(Err(errs)) => {
            write_report(&format!("Villain Wear test suite: script not run\n{}\n", errs.join("\n")));
            ON.store(false, Relaxed);
        }
        None => {
            crate::log(&format!("test_suite: on, but {SCRIPT_FILE} could not be read"));
            ON.store(false, Relaxed);
        }
    }
}

fn write_report(text: &str) {
    match crate::beside(REPORT_FILE).map(|p| std::fs::write(&p, text)) {
        Some(Ok(())) => crate::log(&format!("test_suite: report in {REPORT_FILE}")),
        _ => crate::log(&format!("test_suite: report could not be written:\n{text}")),
    }
}

/// Any thread: a probe event (probe_live::emit). Cheap when the suite is off.
pub fn observe_event(ev: &str, kv: &[(&str, String)]) {
    if !ON.load(Relaxed) {
        return;
    }
    if let Ok(mut g) = RUNNER.lock() {
        if let Some(r) = g.as_mut() {
            r.observe_event(now_ms(), ev, kv);
        }
    }
}

/// Any thread: a log line (crate::log).
pub fn observe_log(line: &str) {
    if !ON.load(Relaxed) || line.starts_with("test_suite:") {
        return;
    }
    if let Ok(mut g) = RUNNER.lock() {
        if let Some(r) = g.as_mut() {
            r.observe_log(now_ms(), line);
        }
    }
}

/// Script thread (body_shape): the preview copy's feet, world height.
pub fn observe_feet(z: Option<f32>) {
    if !ON.load(Relaxed) {
        return;
    }
    if let Ok(mut g) = RUNNER.lock() {
        if let Some(r) = g.as_mut() {
            r.observe_feet(z);
        }
    }
}

/// UI thread: the items the preview copy / player wears now (overlay.rs, where the worn chips are fed).
pub fn observe_worn(items: impl IntoIterator<Item = u32>) {
    if !ON.load(Relaxed) {
        return;
    }
    if let Ok(mut g) = RUNNER.lock() {
        if let Some(r) = g.as_mut() {
            r.observe_worn(items);
        }
    }
}

/// UI thread (overlay.rs, beside the menu key): Some(true) = open the menu now, Some(false) = close it.
pub fn take_menu_want() -> Option<bool> {
    match MENU_WANT.swap(0, Relaxed) {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

/// UI thread, once per frame (overlay.rs): steps the runner and carries out what it asks.
pub fn ui_tick(app: &mut cac_ui::app::App) {
    if !ON.load(Relaxed) {
        return;
    }
    let now = now_ms();
    if crate::probe_logic::PLAYER_BODY.load(Relaxed) == 0
        || !crate::body_shape::world_open()
        || crate::title_pause::title_paused().is_some()
    {
        return;
    }
    let ready = match READY_AT.load(Relaxed) {
        0 => {
            READY_AT.store(now.max(1), Relaxed);
            now.max(1)
        }
        t => t,
    };
    if now < ready + DELAY_MS.load(Relaxed) {
        return;
    }
    let (copy, player) = crate::body_shape::shown_sizes();
    let (acts, test_ended) = {
        let mut g = RUNNER.lock().unwrap_or_else(|e| e.into_inner());
        let Some(r) = g.as_mut() else { return };
        let before = r.outcomes().len();
        r.observe_sizes(copy, player);
        let acts = r.tick(now);
        (acts, r.outcomes().len() > before)
    };
    if test_ended {
        cleanup_size_if_dirty();
    }
    use crate::probe_logic::{push_takeover_cmd, set_takeover_pick, TakeoverCmd as C};
    for a in acts {
        crate::log(&format!("test_suite: {a:?}").chars().take(200).collect::<String>());
        match a {
            Act::Open => MENU_WANT.store(1, Relaxed),
            Act::Close => MENU_WANT.store(2, Relaxed),
            Act::Pick(i) => set_takeover_pick(i),
            Act::Keep(i) => push_takeover_cmd(C::Keep(i)),
            Act::Remove(i) => push_takeover_cmd(C::Remove(i)),
            Act::Undo => push_takeover_cmd(C::Undo),
            Act::Redo => push_takeover_cmd(C::Redo),
            Act::Reset => push_takeover_cmd(C::Reset),
            Act::Refresh => crate::probe_logic::bump_takeover_pick(),
            Act::ZoneRow { item, zone, row } => {
                if !app.pick_zone_row(item, zone, row) {
                    crate::log(&format!("test_suite: zone_row {item:08x} {zone} {row} refused by the menu"));
                }
            }
            Act::ZoneRgb { item, zone, rgb } => {
                if !app.pick_zone_colour(item, zone, rgb) {
                    crate::log(&format!("test_suite: zone_rgb {item:08x} {zone} refused by the menu"));
                }
            }
            Act::ClearColour(i) => {
                let _ = app.clear_colourway(i);
            }
            Act::SkinPreset(p) => {
                if !cac_body_pure::skin::ui_preset(p) {
                    crate::log(&format!("test_suite: skin_preset {} refused (skin tone off or already set)", cac_body_pure::skin::PRESETS[p].name));
                }
            }
            Act::SkinReset => {
                let _ = cac_body_pure::skin::ui_reset();
            }
            Act::Face(i, v) => {
                if !cac_body_pure::face::ui_set(i, v as f32 / 100.0) {
                    crate::log(&format!("test_suite: face {} refused (face sculpt off)", cac_body_pure::face::FACE_CTLS[i].key));
                }
            }
            Act::FaceReset => cac_body_pure::face::ui_reset_all(),
            Act::Action(name) => {
                if !app.run_target_action(&name) {
                    crate::log(&format!("test_suite: action {name} unknown to the menu"));
                }
            }
            Act::Setting(i, on) => {
                if i == cac_core::menu_settings::EXPERIMENTAL_SLIDERS {
                    EXP_SLIDERS_DIRTY.store(on, Relaxed);
                }
                cac_core::menu_settings::ui_set(i, if on { 1.0 } else { 0.0 });
            }
            Act::Size(v) => {
                SIZE_DIRTY.store(v.is_some(), Relaxed);
                if !cac_body_pure::shared::ui_set_size(v.map(|h| h as f32 / 100.0)) {
                    crate::log(&format!("test_suite: size {v:?} refused (body shape not ready)"));
                }
            }
            Act::Report(text) => {
                cleanup_size_if_dirty();
                write_report(&text);
                ON.store(false, Relaxed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_resets_size_and_experimental_sliders_when_dirty() {
        {
            let mut g = cac_body_pure::shared::lock();
            g.enabled = true;
            g.ready = true;
            g.own_size = Some(1.0);
        }
        cac_core::menu_settings::ui_set(cac_core::menu_settings::EXPERIMENTAL_SLIDERS, 1.0);
        let _ = cac_body_pure::set_experimental(true);
        assert!(cac_body_pure::shared::ui_set_size(Some(0.5)));
        assert_eq!(cac_body_pure::shared::lock().ov.size, Some(0.5));
        SIZE_DIRTY.store(true, Relaxed);
        EXP_SLIDERS_DIRTY.store(true, Relaxed);

        cleanup_size_if_dirty();

        assert_eq!(cac_body_pure::shared::lock().ov.size, None);
        assert!(!cac_core::menu_settings::snapshot().0.on(cac_core::menu_settings::EXPERIMENTAL_SLIDERS));
        assert!(!cac_body_pure::experimental());
        assert!(!SIZE_DIRTY.load(Relaxed));
        assert!(!EXP_SLIDERS_DIRTY.load(Relaxed));
    }
}
