//! Take Off Everything, Stay Undressed and persistent Off rows, live side (owner 12-19; pure part undress_logic.rs).
//!
//! THIRD-PARTY (method): Kerosene v0.14.0-alpha `wardrobe.cpp` (MIT, Copyright 2026 ACDevkit and the Kerosene
//! contributors; see NOTICE.md): Take Off Everything, Stay Undressed (a watcher) and Wearing Now's Off rows.
//!
//! Nothing new touches the game: the clothes come off through the Wear job (`player_wear`, source "undress"): the
//! played lead's live worn list minus the clothing that must be off is the look, the wardrobe and the live ped follow
//! it as for any Wear. The watcher runs on the script thread, about once a second while something must stay off, never
//! while the menu is open (the menu dresses a copy) or the game is busy, and switches itself off when the game keeps
//! dressing the character (undress_logic `Guard`). The state is kept in `villain-wear-undressed.txt`, so it holds
//! after a load and a restart. Windows and Linux share all of it.
//!
//! UNVERIFIED in game: the strip itself runs the Wear job, whose live part is checked; how soon the watcher notices the
//! game's re-dress, and whether a mission outfit fights back, is not.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::Mutex;

use crate::undress_logic::{self as ul, Guard, State};

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// Take Off Everything asked (taken by the next tick that may act).
static ONCE: AtomicBool = AtomicBool::new(false);
/// Not before this time (`preview_copy::now_ms`).
static NEXT: AtomicU64 = AtomicU64::new(0);
static GUARD: Mutex<Guard> = Mutex::new(Guard::new());
/// Items removed in the menu since the last Wear: their categories become Off rows when the Wear leaves them empty.
static REMOVED: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn say(s: &str, good: bool) {
    crate::player_wear::note(s, good);
}

fn emit(ev: &str, kv: &[(&str, String)]) {
    crate::probe_live::emit_ext(ev, kv);
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let st = g.get_or_insert_with(|| crate::read_beside(ul::STATE_FILE, 64 * 1024).and_then(Result::ok).map(|t| State::parse(&t)).unwrap_or_default());
    f(st)
}

fn save(st: &State) {
    if !crate::write_beside_atomic(ul::STATE_FILE, &st.text()) {
        crate::log(&format!("undress: {} could not be written", ul::STATE_FILE));
    }
}

/// The catalog's category, else the one of the slot the piece goes in.
fn category(item: u32) -> Option<String> {
    crate::catalog().and_then(|c| c.get(item)).map(|it| it.category.clone()).or_else(|| crate::player_wear::slot_category(item).map(str::to_string))
}

/// Stay Undressed is on (the menu button's state).
pub fn stay_on() -> bool {
    with_state(|s| s.stay)
}

/// UI thread: Take Off Everything.
pub fn take_off_everything() {
    crate::dress_gate::clear();
    ONCE.store(true, Release);
    emit("undress_requested", &[("what", "everything".into())]);
}

/// UI thread: Stay Undressed on or off. On takes the clothes off now.
pub fn toggle_stay() {
    crate::dress_gate::clear();
    let on = with_state(|s| {
        s.stay = !s.stay;
        save(s);
        s.stay
    });
    emit("undress_stay", &[("on", on.to_string())]);
    if on {
        ONCE.store(true, Release);
        say("Stay Undressed on: clothes stay off.", true);
    } else {
        say("Stay Undressed off. Clothes you wear now stay on.", true);
    }
}

/// The pieces removed in the menu since the last Wear (Remove Kit takes them off the live character).
pub(crate) fn removed_now() -> Vec<u32> {
    REMOVED.lock().map(|r| r.clone()).unwrap_or_default()
}

/// UI thread: a worn piece was taken off in the menu (a removable card).
pub fn note_removed(item: u32) {
    crate::dress_gate::clear();
    if let Ok(mut r) = REMOVED.lock() {
        if r.len() < 64 && !r.contains(&item) {
            r.push(item);
        }
    }
}

/// Script thread, a Wear through the menu starts with `look`: what was removed and is not worn again is an Off row, what
/// is worn is not.
pub(crate) fn on_wear(look: &[u32]) {
    let removed: Vec<String> = REMOVED.lock().map(|mut r| std::mem::take(&mut *r)).unwrap_or_default().into_iter().filter_map(category).collect();
    let worn: Vec<String> = look.iter().filter_map(|&i| category(i)).collect();
    let (changed, stay_off) = with_state(|s| {
        // dressing in something on purpose ends Stay Undressed (the watcher would take it straight off again)
        let stay_off = s.stay && worn.iter().any(|c| ul::is_clothing(c));
        if stay_off {
            s.stay = false;
        }
        let c = ul::after_wear(s, &removed, &worn);
        if c || stay_off {
            save(s);
        }
        (c, stay_off)
    });
    if stay_off {
        say("Stay Undressed off: you dressed.", true);
    }
    if changed {
        emit("undress_off_rows", &[("rows", with_state(|s| s.off.iter().cloned().collect::<Vec<_>>().join("|")))]);
    }
}

/// A Restore (the session's own outfit goes back): nothing stays off.
pub(crate) fn clear() {
    crate::dress_gate::clear();
    let changed = with_state(|s| {
        let c = s.active();
        *s = State::default();
        if c {
            save(s);
        }
        c
    });
    if changed {
        emit("undress_cleared", &[]);
    }
}

/// A save load: the watcher starts over (the state itself is kept).
pub fn on_save_load() {
    crate::dress_gate::clear();
    NEXT.store(0, Relaxed);
    ONCE.store(false, Relaxed);
    if let Ok(mut r) = REMOVED.lock() {
        r.clear();
    }
}

/// Script thread, every tick.
pub fn tick() {
    let once = ONCE.load(Acquire);
    let (state, active) = with_state(|s| (s.clone(), s.active()));
    if !once && !active {
        return;
    }
    let now = crate::preview_copy::now_ms();
    if !once && now < NEXT.load(Relaxed) {
        return;
    }
    // the menu dresses a copy; a Wear job or the game's own dressing in flight is waited for
    if (!once && crate::preview_copy::WANT.load(Relaxed)) || crate::player_wear::busy() {
        return;
    }
    NEXT.store(now + 1_000, Relaxed);
    let Some(me) = crate::preview_copy::player() else { return };
    if crate::player_wear::blocked(me).is_some() {
        return;
    }
    // only the played lead: with the other lead or a person edited, the Wear job would dress them instead
    if crate::target::status().kind.is_some_and(|k| k != crate::target::Kind::Me) {
        if once {
            ONCE.store(false, Release);
            say("Take Off Everything: only for the lead you play.", false);
        }
        return;
    }
    // a look from Wear Their Look / Keep It On is on: its clothes stay and Stay Undressed gives way instead of fighting
    // the look's watcher (Kerosene wardrobe.cpp 4918-4945)
    let look_on = crate::appearance::menu_state().is_some_and(|(on, _)| on);
    match ul::watch_gate(&state, once, look_on) {
        ul::Watch::Run => {}
        ul::Watch::HoldLookOn => return,
        ul::Watch::StayOffLookOn => {
            with_state(|s| {
                s.stay = false;
                save(s);
            });
            emit("undress_off", &[("why", "a look is on".into())]);
            say("Stay Undressed off: a look is on.", true);
            return;
        }
    }
    let Some(worn) = crate::player_wear::live_worn_items() else { return };
    let keep = crate::player_wear::is_body_piece;
    let everything = |c: &str| ul::is_clothing(c);
    let kept = |c: &str| state.is_off(c);
    let off: &dyn Fn(&str) -> bool = if once { &everything } else { &kept };
    let Some(look) = ul::strip_look(&worn, &category, off, &keep) else {
        if once {
            ONCE.store(false, Release);
            say("Nothing to take off.", true);
        }
        return;
    };
    ONCE.store(false, Release);
    if !GUARD.lock().map(|mut g| g.hit(now)).unwrap_or(false) {
        with_state(|s| {
            s.stay = false;
            s.off.clear();
            save(s);
        });
        emit("undress_off", &[("why", "the game keeps putting them back".into())]);
        say("Stay Undressed off: the game keeps putting the clothes back.", false);
        return;
    }
    if once {
        // the look before Take Off Everything is recoverable (Kerosene failsafe::beforeChange)
        crate::restore_points::snapshot(crate::controls::active_lead_gender());
    }
    emit("undress_strip", &[("worn", worn.len().to_string()), ("left", look.len().to_string()), ("manual", once.to_string())]);
    crate::player_wear::request_undress(look);
    if once {
        say("Clothes off.", true);
    }
}
