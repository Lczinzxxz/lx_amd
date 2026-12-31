use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use pengvin_probe::Mutex;

use super::hook::{hook_vtable_slot, read32, read64};
use super::menu::PAGE_BASE;

const VT_ACCOUNT_PICKER_RVA: usize = 0x62e_c3c0;
const SLOT_UPDATE: usize = 14;
const FN_UPDATE_RVA: usize = 0x27e_d280;
const FN_SIGNED_IN_USER_RVA: usize = 0x27e_d730;
const FN_MAIN_PAD_RVA: usize = 0x526_8610;
const USERS_RVA: usize = 0x9ab_3020;
const USERS_FIND: usize = 0x30;
const USERS_SEAT: usize = 0x38;
const GAMERTAG_ROOM: usize = 256;

const LINK: usize = 0x18;
const USER: usize = 0x78;
const PICKER_OPEN: usize = 0x80;
const PROFILE_ASKED: usize = 0x81;
const STAY: u32 = 0;
const TO_BOOT_SCREEN: u32 = 0x89c0_9bec;
const PROFILE_SELECTED: u32 = 0x3cca_f19b;

const PROFILE_WAIT: Duration = Duration::from_millis(500);
const START_WAIT: Duration = Duration::from_secs(3);

#[derive(Clone, Copy)]
enum Way {
    Unasked,
    Held(Instant),
    Over,
}

enum Step {
    Wait,
    Start,
    Show(&'static str),
}

static ORIG_UPDATE: AtomicUsize = AtomicUsize::new(0);
static WAY: Mutex<Way> = Mutex::new(Way::Unasked);
static SETTLED: AtomicBool = AtomicBool::new(false);

pub(super) fn is_settled() -> bool {
    SETTLED.load(Ordering::Relaxed)
}

fn wanted() -> bool {
    let settings = crate::settings::get();
    settings.title.skip_press_play
        && settings.dev.script.benchmark_flight.is_none()
        && settings.dev.keys.always.is_none()
}

pub(super) fn install(base: usize) {
    hook_vtable_slot(
        "StateAccountPicker::Update",
        base + VT_ACCOUNT_PICKER_RVA,
        SLOT_UPDATE,
        base + FN_UPDATE_RVA,
        hk_update as *const () as usize,
        &ORIG_UPDATE,
    );
}

unsafe extern "win64" fn hk_update(state: usize) {
    let orig: extern "win64" fn(usize) = unsafe { std::mem::transmute(ORIG_UPDATE.load(Ordering::Acquire)) };
    orig(state);
    let since = {
        let mut way = WAY.lock().unwrap_or_else(|e| e.into_inner());
        match *way {
            Way::Over => return,
            Way::Held(since) => since,
            Way::Unasked => {
                if read32(state + LINK) != Some(TO_BOOT_SCREEN) {
                    return;
                }
                if !wanted() {
                    *way = Way::Over;
                    return;
                }
                let now = Instant::now();
                *way = Way::Held(now);
                now
            }
        }
    };
    let waited = since.elapsed();
    let link = match step(state, waited) {
        Step::Wait => STAY,
        Step::Start => {
            SETTLED.store(true, Ordering::Relaxed);
            pengvin_hle::boot_screen_passed();
            tracing::info!(waited_ms = waited.as_millis() as u64, "boot screen: passed unseen, straight to the story save");
            PROFILE_SELECTED
        }
        Step::Show(why) => {
            tracing::info!(why, waited_ms = waited.as_millis() as u64, "boot screen: shown");
            TO_BOOT_SCREEN
        }
    };
    if link != STAY {
        *WAY.lock().unwrap_or_else(|e| e.into_inner()) = Way::Over;
    }
    unsafe { ((state + LINK) as *mut u32).write_volatile(link) };
}

fn step(state: usize, waited: Duration) -> Step {
    if pengvin_hle::input_held() {
        SETTLED.store(true, Ordering::Relaxed);
        return Step::Show("a key is held");
    }
    if waited > START_WAIT {
        return Step::Show("the save or its player was not ready");
    }
    match pengvin_hle::modules::xgamesave::launch_save() {
        None => return Step::Wait,
        Some(false) => {
            SETTLED.store(true, Ordering::Relaxed);
            return Step::Show("no story save");
        }
        Some(true) => {}
    }
    let byte = |at: usize| read32(state + at).map(|word| word as u8);
    let has_profile = read64(state + USER).is_some_and(|user| user != 0) && byte(PROFILE_ASKED) == Some(0);
    let is_ready = byte(PICKER_OPEN) == Some(0) && (has_profile || waited >= PROFILE_WAIT);
    if is_ready && seat_player(state) { Step::Start } else { Step::Wait }
}

fn seat_player(state: usize) -> bool {
    let base = PAGE_BASE.load(Ordering::Relaxed);
    let (signed_in, main_pad) = unsafe {
        (
            std::mem::transmute::<usize, extern "win64" fn() -> u64>(base + FN_SIGNED_IN_USER_RVA),
            std::mem::transmute::<usize, extern "win64" fn() -> u32>(base + FN_MAIN_PAD_RVA),
        )
    };
    if signed_in() != 0 {
        return true;
    }
    let users = base + USERS_RVA;
    let (Some(user), Some(table)) = (read64(state + USER).filter(|&user| user != 0), read64(users)) else {
        return false;
    };
    let (Some(find), Some(seat)) = (read64(table + USERS_FIND), read64(table + USERS_SEAT)) else {
        return false;
    };
    let (find, seat) = unsafe {
        (
            std::mem::transmute::<usize, extern "win64" fn(usize, usize, *mut usize, *mut u8) -> u8>(find),
            std::mem::transmute::<usize, extern "win64" fn(usize, u32, usize, u8)>(seat),
        )
    };
    let mut found = 0;
    let mut gamertag = [0; GAMERTAG_ROOM];
    if find(users, user, &raw mut found, gamertag.as_mut_ptr()) == 0 || found != user {
        return false;
    }
    seat(users, main_pad(), user, 1);
    true
}
