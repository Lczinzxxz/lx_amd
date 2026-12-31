//! A deadly hit on an object without the part that remembers it is left out (`1.0.2.1`).
//!
//! What the title knows of an object is in parts, each looked up by the object's number. The function that deals a hit
//! nobody survives needs the part that keeps who hit last. It looks for it, asks for it to be made where it is not there,
//! and looks again; the second answer is used unchecked. The request can be turned down, and the title then died reading
//! 0x520 (`+0x2b83478`). One of its callers, work that was put off, does the same just before and writes to the part.
//!
//! Both now begin with the title's own question, and are left out when there is still no part: the object is not hurt
//! this time. Neither returns anything.
//!
//! By way of KittenSX 0.0.12, from Mandy (1776d902, `missing_part.rs`), GPL-3.0-or-later. `PENGVIN_TITLE_GUARDS=0` leaves it out.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use pengvin_loader::detour::detour;

use crate::frame_rate::Patched;
use crate::resolution::{Site, matches};

const HIT: Site =
    Site { at: 0x2b8_31e0, what: "a deadly hit", bytes: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54] };
const PUT_OFF: Site =
    Site { at: 0x3bb_31a0, what: "a hit that was put off", bytes: &[0x41, 0x57, 0x41, 0x56, 0x56] };
const PART: Site = Site {
    at: 0x504_9640,
    what: "the look-up of an object's part",
    bytes: &[
        0xb8, 0x11, 0x05, 0x00, 0x00, 0x48, 0x8d, 0x15, 0x64, 0x5d, 0xb7, 0x05, 0xc4, 0xe2, 0x78, 0xf7, 0xc1, 0x4c, 0x69,
        0xc0, 0x38, 0x02, 0x00, 0x00,
    ],
};
const ASK: Site = Site {
    at: 0x52_a0c0,
    what: "the request for an object's part",
    bytes: &[
        0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0x58, 0x0a, 0x00, 0x00,
    ],
};
/// `mov rcx, [maker]` in the hit, before its own request.
const ASKED: Site = Site {
    at: 0x2b8_364f,
    what: "what a part is asked of",
    bytes: &[0x48, 0x8b, 0x0d, 0xda, 0x37, 0xfd, 0x07],
};
const MAKER: usize = 0xab5_6e30;
const _: () = assert!(ASKED.at + 7 + 0x7fd_37da == MAKER);

/// In an object: its number, and its kind (16 bits).
const NUMBER_AT: usize = 0x9c;
const KIND_AT: usize = 0xc0;
const THE_PART: u32 = 0x15;

static BASE: AtomicUsize = AtomicUsize::new(0);
static HIT_WAS: AtomicUsize = AtomicUsize::new(0);
static PUT_OFF_WAS: AtomicUsize = AtomicUsize::new(0);
static LEFT_OUT: AtomicU64 = AtomicU64::new(0);

/// `(object, flag, hit)`.
type Hit = unsafe extern "win64" fn(*const u8, u8, *mut u8);
/// What was kept for it: the object comes first in it.
type PutOff = unsafe extern "win64" fn(*const *const u8);
type Part = unsafe extern "win64" fn(u32) -> *const u8;
/// `(maker, object, kind, part, 1, 1, 1, 1, 5)`.
type Ask = unsafe extern "win64" fn(*const u8, *const u8, u32, u32, u8, u8, u8, u8, i32);

/// Whether `object` has the part, which is asked for once if it is not there.
///
/// # Safety
/// `object` is one of the title's, and [`install`] found the title's code.
unsafe fn has_part(object: *const u8) -> bool {
    let base = BASE.load(Ordering::Relaxed);
    // SAFETY: the title's functions, called as the title does at this very point; the number is read again after the
    // request, as there.
    unsafe {
        let part = std::mem::transmute::<usize, Part>(base + PART.at);
        let there = || !part(object.add(NUMBER_AT).cast::<u32>().read()).is_null();
        if there() {
            return true;
        }
        let ask = std::mem::transmute::<usize, Ask>(base + ASK.at);
        let maker = ((base + MAKER) as *const *const u8).read_volatile();
        ask(maker, object, u32::from(object.add(KIND_AT).cast::<u16>().read()), THE_PART, 1, 1, 1, 1, 5);
        there()
    }
}

fn left_out() {
    let times = LEFT_OUT.fetch_add(1, Ordering::Relaxed) + 1;
    if times.is_power_of_two() {
        tracing::warn!(times, "a deadly hit was left out: the object has no part that remembers it, and the title dies of that");
    }
}

unsafe extern "win64" fn hit(object: *const u8, flag: u8, what: *mut u8) {
    // SAFETY: the title's own arguments; the function as it was is stored before this can be reached.
    unsafe {
        if has_part(object) {
            std::mem::transmute::<usize, Hit>(HIT_WAS.load(Ordering::Acquire))(object, flag, what);
        } else {
            left_out();
        }
    }
}

unsafe extern "win64" fn put_off(kept: *const *const u8) {
    // SAFETY: as in `hit`.
    unsafe {
        if has_part(kept.read()) {
            std::mem::transmute::<usize, PutOff>(PUT_OFF_WAS.load(Ordering::Acquire))(kept);
        } else {
            left_out();
        }
    }
}

/// # Safety
/// The image of `size` bytes at `base` stays mapped, and none of its code runs yet.
pub unsafe fn install(base: usize, size: usize) {
    if !crate::title_guards::wanted() {
        return;
    }
    for site in [&HIT, &PUT_OFF, &PART, &ASK, &ASKED] {
        // SAFETY: the caller's.
        if unsafe { matches(base, size, site) } != Patched::Done {
            tracing::warn!(what = site.what, "a deadly hit without its part is not guarded: the title's code is another");
            return;
        }
    }
    BASE.store(base, Ordering::Relaxed);
    for (site, hook, was) in
        [(&HIT, hit as *const () as usize, &HIT_WAS), (&PUT_OFF, put_off as *const () as usize, &PUT_OFF_WAS)]
    {
        // SAFETY: the entry of a function, whole instructions without anything relative; the hook has its signature.
        if let Err(error) = unsafe { detour(base + site.at, site.bytes, &[], hook, was) } {
            tracing::warn!(?error, what = site.what, "not guarded against a missing part");
        }
    }
}
