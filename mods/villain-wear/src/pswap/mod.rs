//! Protagonist Swap 2.2 (alpha-2.2 + Villain Wear's `wardrobe = always` patch), built into Villain Wear (owner 12-12:
//! "take everything we need from protag-swap to make our model switching work the way it was intended"). The
//! look hooks, story-cast roster, settings and lead-state research run unchanged from the mod's source
//! (protag-swap-vw, GPL-3.0-or-later; its LICENSE and credits apply to this module). Left
//! out: the mod's own menu (ui.rs; Villain Wear's model menu, studio controls and Settings page set it instead), its key
//! hiding (iat.rs), its winmm exports and DllMain. Its settings are `story_` lines of villain-wear-settings.txt (an old
//! protagonist-swap.ini is read into them once); its log lines go to villain-wear.log, prefixed "pswap: ".

#![allow(non_snake_case, static_mut_refs, clippy::all)]

pub(crate) mod hook;
mod menu;
pub(crate) mod mem;
pub(crate) mod roster;
pub(crate) mod settings;
pub(crate) mod wears;

use std::path::PathBuf;
use std::sync::{Condvar, Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Data directory of the settings file (and of an old `protagonist-swap.ini`).
pub(crate) static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();
/// The hooks went in.
pub static INSTALLED: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);
static RELOAD_THREAD: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
static RELOAD_WAKE_LOCK: Mutex<bool> = Mutex::new(false);
static RELOAD_WAKE_CV: Condvar = Condvar::new();

fn wake_reload() {
    if let Ok(mut stopped) = RELOAD_WAKE_LOCK.try_lock() {
        *stopped = true;
    }
    RELOAD_WAKE_CV.notify_all();
}

fn sleep_or_stop(dur: Duration) -> bool {
    if STOP.load(Acquire) || crate::stopping() {
        return true;
    }
    let Ok(guard) = RELOAD_WAKE_LOCK.lock() else {
        std::thread::sleep(dur);
        return STOP.load(Acquire) || crate::stopping();
    };
    if *guard || STOP.load(Acquire) || crate::stopping() {
        return true;
    }
    let _ = RELOAD_WAKE_CV.wait_timeout(guard, dur);
    STOP.load(Acquire) || crate::stopping()
}

/// Goes to the crate's own log (`villain-wear.log`), prefixed.
pub(crate) fn log(line: &str) {
    crate::log(&format!("pswap: {line}"));
}

/// Installs Protagonist Swap hooks synchronously before title threads start, then starts
/// the settings-reload loop thread. True when another mod already holds the swap's places in the title: ours then
/// stays off, and its settings are never read, so nobody counts as swapped by us.
pub fn start(data_dir: PathBuf, game: usize) -> bool {
    if STOP.load(Acquire) || DATA_DIR.get().is_some() {
        return false;
    }
    let load = || {
        let _ = DATA_DIR.set(data_dir);
        if let Some(line) = settings::reload() {
            log(&line);
        }
    };
    log(&format!("Protagonist Swap 2.2 (built into Villain Wear) started; game at 0x{game:X}"));
    // On Windows the hooks run at once, so the settings come first. PengVIn only notes them down until the title starts.
    let mut load = Some(load);
    if cfg!(windows) {
        load.take().into_iter().for_each(|l| l());
    }
    if wears::code_ready(game) {
        match wears::install(game) {
            Ok(()) => INSTALLED.store(true, Release),
            Err(e) => {
                log(&format!("the hooks were NOT placed, the swap stays off: {e}"));
                return cfg!(not(windows));
            }
        }
    } else {
        log("the game's code did not look as this build has it: the swap stays off");
        return false;
    }
    load.take().into_iter().for_each(|l| l());
    menu::show();
    if let Ok(handle) = std::thread::Builder::new()
        .name("pswap-reload".to_owned())
        .spawn(move || {
            while !STOP.load(Acquire) && !crate::stopping() {
                if let Some(line) = settings::reload() {
                    log(&line);
                    menu::show();
                }
                if STOP.load(Acquire) || crate::stopping() {
                    return;
                }
                wears::body_give_back(None, true);
                for _ in 0..10 {
                    if STOP.load(Acquire) || crate::stopping() {
                        return;
                    }
                    menu::apply();
                    if sleep_or_stop(Duration::from_millis(100)) {
                        return;
                    }
                }
            }
        })
    {
        if let Ok(mut slot) = RELOAD_THREAD.lock() {
            if !STOP.load(Acquire) {
                *slot = Some(handle);
            }
        }
    }
    false
}

/// Stops the reload thread, restores Protagonist Swap's hooks, and joins the reload thread if it exits promptly.
pub fn unload() {
    STOP.store(true, Release);
    INSTALLED.store(false, Release);
    wake_reload();
    wears::unload();
    if let Ok(mut slot) = RELOAD_THREAD.try_lock() {
        if let Some(handle) = slot.take() {
            let deadline = Instant::now() + Duration::from_millis(50);
            while !handle.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
    }
}
