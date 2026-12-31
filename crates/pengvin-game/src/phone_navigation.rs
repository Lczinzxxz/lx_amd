//! Two HUD rules hide navigation while the phone app is active. The compass
//! (0x58) fades on (phone AND NOT state e7b3d17f). HudDirectionIndicator
//! (0x5c, turn image and distance text) hides on the phone alone. Exempt
//! calls at just those two app predicates. The minimap (0x22) already tests
//! the camera page specifically and keeps the route on the call page.
//!
//! The phone script 17ca1d94 sets script flag 29 on both paths into a call
//! (+2aa116, +2aa23f), before the page is pushed, and clears it at +2ab117.
//! The call page can still be on top as the phone closes.

use std::sync::atomic::Ordering::{Acquire, Relaxed};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize};

const APP_ACTIVE: usize = 0x4f6_5530;
const HUD: usize = 0x78a_eed0;
const SCRIPT_FLAGS: usize = 0xa92_2eb0;
const PHONE: u32 = 0xc44a_10d7;
const CALL_PAGE: u32 = 0xdeec_6e9d;

static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static BASE: AtomicUsize = AtomicUsize::new(0);
static ENABLED: AtomicBool = AtomicBool::new(false);

/// The hook stays installed so the pause menu can switch this during a call.
pub fn set_enabled(enabled: bool) {
    ENABLED.store(enabled, Relaxed);
}

#[repr(C)]
struct App {
    vtable: usize,
    app: u32,
    page: u32,
    top: u8,
    active: u8,
}

#[repr(C)]
struct Group {
    states: [u32; 3],
    id: u32,
    rules: *const *const Rule,
    count: u16,
}

#[repr(C)]
struct Rule {
    state: u32,
    priority: u32,
    condition: *const Terms,
}

#[repr(C)]
struct Terms {
    vtable: usize,
    items: *const *const App,
    count: u16,
}

/// Match by identity in the live HUD tree. No cached pointers across reloads
/// and no edits to the title's shared condition lists or phone state.
unsafe fn navigation(base: usize, app: *const App) -> bool {
    // SAFETY: +4f13990/+4f13a00 dispatch these groups from the controller's
    // table at +0x20. Its rule lists are stable during condition evaluation.
    unsafe {
        let hud = *((base + HUD) as *const usize);
        if hud == 0 {
            return false;
        }
        for (id, rule, state, count, index) in [(0x58, 1, 8, 23, 11), (0x5c, 0, 2, 36, 6)] {
            let group = *((hud + 0x20 + id * 8) as *const *const Group);
            let Some(group) = group.as_ref() else {
                continue;
            };
            if group.id != id as u32 || rule >= usize::from(group.count) {
                continue;
            }
            let rule = &**group.rules.add(rule);
            let any = rule.condition;
            if rule.state != state || (*any).vtable != base + 0x61b_0e60 || (*any).count != count {
                continue;
            }
            let mut term = *(*any).items.add(index);
            if id == 0x58 {
                let both = term.cast::<Terms>();
                if (*both).vtable != base + 0x61b_0cb0 || (*both).count != 2 {
                    continue;
                }
                term = *(*both).items;
            }
            if term == app {
                return true;
            }
        }
        false
    }
}

unsafe extern "win64" fn app_active(app: &App) -> bool {
    // SAFETY: published before the detour becomes reachable. The predicate
    // reads only the fields in App and does not retain its argument.
    let original = unsafe {
        std::mem::transmute::<usize, unsafe extern "win64" fn(&App) -> bool>(ORIGINAL.load(Acquire))
    };
    // SAFETY: the title's own app condition.
    let active = unsafe { original(app) };
    if !active
        || app.app != PHONE
        || !ENABLED.load(Relaxed)
        || (app.page, app.top, app.active) != (0, 1, 1)
    {
        return active;
    }
    let base = BASE.load(Relaxed);
    // SAFETY: aligned first word of the title's script flags, mapped for the process.
    let flags = unsafe { AtomicU32::from_ptr((base + SCRIPT_FLAGS) as *mut u32) };
    let call = App {
        page: CALL_PAGE,
        ..*app
    };
    // SAFETY: same predicate and layout, querying the top page without recursing.
    let calling = flags.load(Relaxed) & (1 << 29) != 0 || unsafe { original(&call) };
    // SAFETY: the title is evaluating this condition with its HUD tree live.
    !(calling && unsafe { navigation(base, app) })
}

/// # Safety
/// `base` maps the supported image of `size` bytes before title execution.
pub unsafe fn install(base: usize, size: usize) {
    let regions = [
        (APP_ACTIVE, 0x9d, 0x92e0_800a_8e57_a1f0),
        (0x4f1_3990, 0x69, 0x84b2_4d4f_9ab7_edf9), // HUD controller
        (0x4f1_3a00, 0x19, 0x2287_fcd2_ed69_3772), // group lookup
        (0x4dd_a0f0, 0x6f, 0xf1c8_a7c7_a304_12b8), // ordered rules
        (0x4dd_a1a0, 0x5a, 0x1e4f_6999_6441_0fc1), // OR
        (0x4dd_a290, 0x4e, 0x4634_3c27_4463_edeb), // AND
        (0x4aa_0390, 0x2f, 0x6bc0_1f52_96b7_5bde), // script flag writer
    ];
    for (at, len, hash) in regions {
        // SAFETY: each function is within the image, checked before reading.
        if SCRIPT_FLAGS + 4 > size
            || at + len > size
            || crate::first_person::fnv(unsafe {
                std::slice::from_raw_parts((base + at) as *const u8, len)
            }) != hash
        {
            tracing::info!("phone navigation: unrecognized title build, leaving HUD unchanged");
            return;
        }
    }
    BASE.store(base, Relaxed);
    // SAFETY: two pushes and a stack adjustment at the checked entry, before execution.
    if let Err(error) = unsafe {
        pengvin_loader::detour::detour(
            base + APP_ACTIVE,
            &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28],
            &[],
            app_active as *const () as usize,
            &ORIGINAL,
        )
    } {
        tracing::warn!(%error, "phone navigation: could not hook the app condition");
        return;
    }
    tracing::info!("phone navigation: installed the optional call visibility hook");
}
