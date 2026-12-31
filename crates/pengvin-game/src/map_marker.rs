//! From KittenSX 0.0.11 (GPL-3.0-or-later), which has it from Dominatorul (`cb9c7e78`).
//!
//! Where a destination or marker goes that is set on the title's map. Ported from Larp (VODKA, GPL-3.0-or-later).
//!
//! On the press the title asks the GPU what its 3D map shows under the cursor (`+0x22da890`, the cursor in pixels)
//! and reads the answer two frames later (`+0x2a7ec00`), which a console's GPU has written by then. Here the answer
//! can be later: the buffer still holds that of a few presses before, and the marker goes there.
//!
//! So the place is worked out on the press, with the cast that the title makes each frame for what the cursor is on,
//! and given as the answer. The press's own handler, caught as the press begins, gives the camera.

use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use pengvin_loader::detour::{call_site, detour};
use pengvin_probe::Mutex;

#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Vec4([f32; 4]);

/// The request's call in the map's press, and what it calls.
const ASK_SITE: usize = 0x232_4198;
const ASK_CALL: [u8; 5] = [0xe8, 0xf3, 0x66, 0xfb, 0xff];
const ASK: usize = 0x22d_a890;
/// The answer's call in the map's update, and what it calls.
const ANSWER_SITE: usize = 0x232_519e;
const ANSWER_CALL: [u8; 5] = [0xe8, 0x5d, 0x9a, 0x75, 0x00];
const ANSWER: usize = 0x2a7_ec00;
/// The map's press (its handler in `rcx`): `push rsi; push rdi; push rbx; sub rsp, 50h`.
const PRESS: usize = 0x232_4150;
const PRESS_ENTRY: [u8; 7] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x50];
/// The map's camera from its handler's `+0x30`, as the press takes it.
const CAMERA_OF: usize = 0x232_4020;
const CAMERA_OF_ENTRY: [u8; 6] = [0x56, 0x57, 0x48, 0x83, 0xec, 0x28];
/// The cast from the map's pixels to the world at a height.
const CAST: usize = 0x2a7_eb60;
const CAST_ENTRY: [u8; 8] = [0x48, 0x83, 0xec, 0x28, 0xc5, 0xf8, 0x28, 0xda];
/// In the map's camera: its viewport, and the height of the ground it is over.
const VIEWPORT: usize = 0x1c0;
const HEIGHT: usize = 0x308;

type Press = extern "win64" fn(usize, usize, usize, usize) -> usize;
type Ask = extern "win64" fn(usize, *const Vec4) -> u32;
type Answer = extern "win64" fn(usize, *mut Vec4) -> u8;
type Cast = extern "win64" fn(usize, *const Vec4, f32, *mut Vec4);
type CameraOf = extern "win64" fn(usize) -> usize;

static BASE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_PRESS: AtomicUsize = AtomicUsize::new(0);
/// The viewport a place was last asked for, and the place.
static ASKED: Mutex<Option<(usize, Vec4)>> = Mutex::new(None);

thread_local! {
    /// The handler of the press under way on this thread, 0 for none.
    static PRESSING: Cell<usize> = const { Cell::new(0) };
}

/// # Safety
/// The retail image of `size` bytes is mapped at `base` for the process and none of its code runs yet.
pub unsafe fn install(base: usize, size: usize) {
    // SAFETY: the caller's promise.
    match unsafe { place(base, size) } {
        Ok(()) => tracing::info!("map: a marker goes where the cursor is"),
        Err(error) => tracing::warn!(error, "map: a marker may go where an earlier one was set"),
    }
}

/// # Safety
/// As [`install`].
unsafe fn place(base: usize, size: usize) -> Result<(), String> {
    let sites: [(usize, &[u8]); 5] = [
        (ASK_SITE, &ASK_CALL),
        (ANSWER_SITE, &ANSWER_CALL),
        (PRESS, &PRESS_ENTRY),
        (CAMERA_OF, &CAMERA_OF_ENTRY),
        (CAST, &CAST_ENTRY),
    ];
    for (rva, code) in sites {
        // SAFETY: inside the mapped image, checked first.
        if rva + code.len() > size 
            || !pengvin_loader::title_code_matches(unsafe { std::slice::from_raw_parts((base + rva) as *const u8, code.len()) }, code) {
            return Err(format!("title+{rva:#x} is not the expected code"));
        }
    }
    BASE.store(base, Ordering::Release);
    // SAFETY: the caller's promise; all sites were compared. Without a press caught the two calls do what they did.
    unsafe {
        detour(base + PRESS, &PRESS_ENTRY, &[], press as *const () as usize, &ORIGINAL_PRESS).map_err(|e| e.to_string())?;
        call_site(base + ANSWER_SITE, &ANSWER_CALL, answer as *const () as usize).map_err(|e| e.to_string())?;
        call_site(base + ASK_SITE, &ASK_CALL, ask as *const () as usize).map_err(|e| e.to_string())
    }
}

/// In place of the press: its handler is known to [`ask`] while it runs.
extern "win64" fn press(handler: usize, b: usize, c: usize, d: usize) -> usize {
    // SAFETY: the function as it was, stored before this hook could be reached.
    let original: Press = unsafe { std::mem::transmute(ORIGINAL_PRESS.load(Ordering::Acquire)) };
    PRESSING.set(handler);
    let out = original(handler, b, c, d);
    PRESSING.set(0);
    out
}

/// The camera that `viewport` is of, as the press takes it.
///
/// # Safety
/// On the press's thread, within the press; `base` is the title's.
unsafe fn camera_for(base: usize, viewport: usize) -> Option<usize> {
    let handler = PRESSING.take();
    if handler == 0 || viewport == 0 {
        return None;
    }
    // SAFETY: the press's handler, live while it runs; the title's own call, as the press made it just before.
    let camera = unsafe {
        let camera_of: CameraOf = std::mem::transmute(base + CAMERA_OF);
        camera_of(*((handler + 0x30) as *const usize))
    };
    // SAFETY: a camera of the title's, whose viewport it holds there.
    (camera != 0 && unsafe { *((camera + VIEWPORT) as *const usize) } == viewport).then_some(camera)
}

extern "win64" fn ask(viewport: usize, cursor: *const Vec4) -> u32 {
    let base = BASE.load(Ordering::Acquire);
    // SAFETY: the title's own call; and its cast, with this call's viewport and cursor, and the height its open
    // map's camera has.
    let (id, at) = unsafe {
        let ask: Ask = std::mem::transmute(base + ASK);
        let id = ask(viewport, cursor);
        let at = camera_for(base, viewport).map(|camera| {
            let cast: Cast = std::mem::transmute(base + CAST);
            let mut at = Vec4([f32::NAN; 4]);
            cast(viewport, cursor, *((camera + HEIGHT) as *const f32), &mut at);
            at
        });
        (id, at.filter(usable))
    };
    tracing::debug!(at = ?at.map(|v| v.0), "map: a place is asked for under the cursor (none: the title's own answer is used)");
    *ASKED.lock().unwrap_or_else(|e| e.into_inner()) = at.map(|at| (viewport, at));
    id
}

extern "win64" fn answer(viewport: usize, out: *mut Vec4) -> u8 {
    let asked = ASKED.lock().unwrap_or_else(|e| e.into_inner()).take_if(|(of, _)| *of == viewport);
    if let Some((_, at)) = asked {
        // SAFETY: the title's own slot for the answer.
        unsafe { *out = at };
        return 1;
    }
    // SAFETY: the title's own call.
    let answer: Answer = unsafe { std::mem::transmute(BASE.load(Ordering::Acquire) + ANSWER) };
    answer(viewport, out)
}

/// A place on the map: finite, and not the cast's nothing.
fn usable(at: &Vec4) -> bool {
    at.0[..3].iter().all(|v| v.is_finite() && v.abs() < 50_000.0) && at.0[..2] != [0.0; 2]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_calls_go_to_the_functions_named() {
        for (site, call, to) in [(ASK_SITE, ASK_CALL, ASK), (ANSWER_SITE, ANSWER_CALL, ANSWER)] {
            let by = i32::from_le_bytes(call[1..].try_into().unwrap());
            assert_eq!((site + 5).wrapping_add_signed(by as isize), to);
        }
    }

    #[test]
    fn without_a_press_there_is_no_camera() {
        assert!(PRESS + PRESS_ENTRY.len() <= ASK_SITE && ASK_SITE < PRESS + 0x73);
        // SAFETY: nothing is pressed on this thread, so nothing is called or read.
        assert_eq!(unsafe { camera_for(0, 1) }, None);
    }

    #[test]
    fn a_worked_out_place_answers_its_own_viewport_once() {
        let at = Vec4([-2878.0, 2367.0, 6.0, 0.0]);
        *ASKED.lock().unwrap() = Some((0x10, at));
        let mut out = Vec4::default();
        assert_eq!((answer(0x10, &mut out), out), (1, at));
        assert_eq!(*ASKED.lock().unwrap(), None);
    }

    #[test]
    fn only_a_place_is_used() {
        assert!(usable(&Vec4([-2878.0, 2367.0, 6.0, 0.0])));
        assert!(!usable(&Vec4([f32::NAN; 4])) && !usable(&Vec4::default()) && !usable(&Vec4([1e9, 0.0, 0.0, 0.0])));
    }
}
