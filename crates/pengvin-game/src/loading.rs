use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use pengvin_linux::clock;
use pengvin_linux::title::read;
use pengvin_loader::detour;

use crate::frame_rate::Patched;
use crate::resolution::{Site, install_sites, matches};

const FRONTEND: usize = 0x984_8c01;
const SCREEN: usize = 0x745_3ed0;
const LOCAL_PLAYER: usize = 0xab5_6e38;

const SCREEN_WAITS: Site = Site {
    at: 0x12_0530,
    what: "the loading screen's wait for its next frame",
    bytes: &[
        0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x40, 0xc5, 0xf8, 0x29, 0x74, 0x24, 0x30, 0x8b, 0x0d, 0xe9, 0x85, 0xce,
        0x06, 0x65, 0x48, 0x8b, 0x14, 0x25, 0x58, 0x00, 0x00, 0x00,
    ],
};
const SCREEN_WAITS_DISPLACED: usize = 7;
const FILES_AT_ONCE: Site = Site {
    at: 0x544_2d78,
    what: "how many files a load asks for at once",
    bytes: &[0x41, 0xbc, 0x00, 0x04, 0x00, 0x00],
};
const MORE_AT_ONCE: [u8; 6] = [0x41, 0xbc, 0xc0, 0x07, 0x00, 0x00];
const CLOCK: Site = Site {
    at: 0x222_64d0,
    what: "the clock's step",
    bytes: &[
        0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x70, 0xc5, 0x78, 0x29, 0x4c, 0x24, 0x60, 0xc5, 0x78, 0x29, 0x44, 0x24,
        0x50, 0xc5, 0xf8, 0x29, 0x7c, 0x24,
    ],
};
const CLOCK_DISPLACED: usize = 7;
const CLOCK_READ: usize = 0x744_6270;
const CONSOLE_STEP: i64 = pengvin_win32::time::QPC_FREQUENCY / 30;
const FIND: Site = Site {
    at: 0x55b_8b50,
    what: "the search of a list from its end",
    bytes: &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x28, 0x48, 0x89, 0xcf, 0x8b, 0x49, 0x2c, 0x48],
};
const FIND_DISPLACED: usize = 5;
const IS_KEY: Site = Site {
    at: 0x2eb_f810,
    what: "the comparison of a list's entry with a key",
    bytes: &[
        0x44, 0x8b, 0x02, 0xb8, 0x01, 0x00, 0x00, 0x00, 0x45, 0x85, 0xc0, 0x74, 0x11, 0x4c, 0x8b, 0x49, 0x08, 0x45,
        0x39, 0x01, 0x75, 0x08, 0x48, 0x8b, 0x01, 0x48, 0x89, 0x10, 0x31, 0xc0, 0xc3,
    ],
};
const DRAWN_EVERY_NS: u64 = 16_600_000;
const LOOKS_AGAIN: Duration = Duration::from_micros(100);

static AWAITS_THE_PLAYER: AtomicBool = AtomicBool::new(false);
static WAITS: AtomicUsize = AtomicUsize::new(0);
static STEP: AtomicUsize = AtomicUsize::new(0);
static SEARCH: AtomicUsize = AtomicUsize::new(0);
static IMAGE: AtomicUsize = AtomicUsize::new(0);
static DRAWN: AtomicU64 = AtomicU64::new(0);

pub fn awaits_the_player(awaits: bool) {
    AWAITS_THE_PLAYER.store(awaits, Ordering::Release);
}

pub(crate) fn in_world(base: usize) -> bool {
    has_player(base) && screen(base) == Some(0) && read(base + FRONTEND) == Some(0u8)
}

fn has_player(base: usize) -> bool {
    read::<u64>(base + LOCAL_PLAYER).is_some_and(|player| player != 0)
}

fn screen(base: usize) -> Option<u32> {
    read(base + SCREEN)
}

pub fn playing() -> bool {
    crate::gate_store::base().is_some_and(in_world)
}

pub fn hurries() -> bool {
    !AWAITS_THE_PLAYER.load(Ordering::Acquire)
        && crate::gate_store::base()
            .is_some_and(|base| screen(base).is_some_and(|screen| screen != 0) || !has_player(base))
}

extern "win64" fn screen_waits() -> u8 {
    if !hurries() {
        let original = unsafe { std::mem::transmute::<usize, extern "win64" fn() -> u8>(WAITS.load(Ordering::Acquire)) };
        return original();
    }
    let now = clock::monotonic().as_nanos() as u64;
    if now.saturating_sub(DRAWN.load(Ordering::Relaxed)) < DRAWN_EVERY_NS {
        clock::sleep(LOOKS_AGAIN);
        return 1;
    }
    DRAWN.store(now, Ordering::Relaxed);
    0
}

#[allow(clippy::missing_safety_doc)]
pub unsafe fn install(base: usize, size: usize) -> Result<(), pengvin_loader::replace::ReplaceError> {
    unsafe { install_sites(base, size, "load queue", &[(&FILES_AT_ONCE, MORE_AT_ONCE.to_vec())]) }?;
    IMAGE.store(base, Ordering::Release);
    unsafe {
        hook(base, size, &SCREEN_WAITS, SCREEN_WAITS_DISPLACED, screen_waits as *const () as usize, &WAITS);
        hook(base, size, &CLOCK, CLOCK_DISPLACED, clock_steps as *const () as usize, &STEP);
        if matches(base, size, &IS_KEY) == Patched::Done {
            hook(base, size, &FIND, FIND_DISPLACED, find_last as *const () as usize, &SEARCH);
        }
    }
    Ok(())
}

unsafe fn hook(base: usize, size: usize, site: &Site, displaced: usize, to: usize, original: &AtomicUsize) {
    let found = unsafe { matches(base, size, site) };
    if found != Patched::Done {
        tracing::warn!(site = site.what, ?found, "a load takes the title's own time");
        return;
    }
    if let Err(error) = unsafe { detour::detour(base + site.at, &site.bytes[..displaced], &[], to, original) } {
        tracing::warn!(site = site.what, %error, "a load takes the title's own time");
    }
}

extern "win64" fn clock_steps() {
    let base = IMAGE.load(Ordering::Acquire);
    if hurries() && has_player(base) {
        let mut now = 0;
        unsafe {
            pengvin_win32::time::QueryPerformanceCounter(&mut now);
            let read = (base + CLOCK_READ) as *mut i64;
            read.write_volatile(read.read_volatile().min(now - CONSOLE_STEP));
        }
    }
    let original = unsafe { std::mem::transmute::<usize, extern "win64" fn()>(STEP.load(Ordering::Acquire)) };
    original();
}

#[repr(C)]
struct Entry {
    key: u32,
    _rest: [u32; 2],
}

unsafe extern "win64" fn find_last(list: usize, wanted: usize) -> u32 {
    const COUNT: usize = 0x2c;
    const ENTRIES: usize = 0x30;
    const TEST: usize = 0x50;
    unsafe {
        if ((wanted + TEST) as *const usize).read() != IMAGE.load(Ordering::Acquire) + IS_KEY.at {
            let original = std::mem::transmute::<usize, unsafe extern "win64" fn(usize, usize) -> u32>(SEARCH.load(Ordering::Acquire));
            return original(list, wanted);
        }
        let count = ((list + COUNT) as *const u32).read() as usize;
        let [found, key] = ((wanted + 0xf & !0xf) as *const [*mut usize; 2]).read();
        let key = key.cast::<u32>().read();
        if count == 0 || key == 0 {
            return 1;
        }
        let entries = std::slice::from_raw_parts(((list + ENTRIES) as *const *const Entry).read(), count);
        match entries.iter().rposition(|entry| entry.key == key) {
            Some(at) => {
                found.write(&raw const entries[at] as usize);
                0
            }
            None => 1,
        }
    }
}
