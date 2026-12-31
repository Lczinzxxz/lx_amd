//! Input interception with explicit focus ownership.
//!
//! Every hook asks `Focus::verdict` first and obeys it. With the game owning input (the default) the verdict is
//! `Pass`, and the whole behaviour is "call the real function, return its result": no allocation, no lock, no
//! logging. Only while the studio owns input do the hooks hide input from the game and feed the studio's
//! `InputSink` from the same calls.
//!
//! Chaining: `iat::patch` returns whatever the import slot held before (it may be Menyoo's thunk); that is the
//! "real" function every hook calls. Nothing here assumes the slot held the Windows function.
//!
//! Status of every behaviour below: compiled only, never run. See findings/U-input.md for how each shows itself
//! on the first run.

use std::ffi::{c_char, c_void, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering::*};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use cac_input_pure::{raw, xinput, Action};
use cac_render::{Call, Focus, Verdict};
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::UI::WindowsAndMessaging::GetClipCursor;

pub use cac_input_pure::InputSink;

// ------------------------------------------------------------------ state

static FOCUS: OnceLock<&'static Focus> = OnceLock::new();
static SINK: OnceLock<&'static InputSink> = OnceLock::new();
static CLOCK: OnceLock<Instant> = OnceLock::new();

/// Monotonic milliseconds since `install`. The worker must stamp `Focus::open/heartbeat` with THIS clock.
/// Do-not-disturb's phone cancel (dnd.rs, owner 12-11: a call rang through the menu): until this time (`now_ms`) the
/// game reads the cancel inputs as held: pad B (XInput and SDL "east"), and Backspace through GetAsyncKeyState. Only
/// what the GAME reads is changed; the studio's own input is not. UNVERIFIED that the phone script takes any of them.
static CANCEL: cac_input_pure::hostside::CancelWindow = cac_input_pure::hostside::CancelWindow::new();
const XINPUT_B: u16 = 0x2000;
const SDL_BUTTON_EAST: i32 = 1;
const VK_BACK: i32 = 0x08;

/// Holds the game's cancel inputs for `ms` from now.
pub fn inject_cancel(ms: u64) {
    CANCEL.hold(now_ms(), ms);
}

fn injecting(now: u64) -> bool {
    CANCEL.active(now)
}

pub fn now_ms() -> u64 {
    CLOCK.get().map_or(0, |c| c.elapsed().as_millis() as u64)
}

/// The function each hook chains to (0 = not set).
static REAL_ASYNC: AtomicUsize = AtomicUsize::new(0);
static REAL_KEYSTATE: AtomicUsize = AtomicUsize::new(0);
static REAL_KBSTATE: AtomicUsize = AtomicUsize::new(0);
static REAL_RAW_DATA: AtomicUsize = AtomicUsize::new(0);
static REAL_RAW_BUFFER: AtomicUsize = AtomicUsize::new(0);
static REAL_GETCURSORPOS: AtomicUsize = AtomicUsize::new(0);
static REAL_SETCURSORPOS: AtomicUsize = AtomicUsize::new(0);
static REAL_CLIP: AtomicUsize = AtomicUsize::new(0);
static REAL_SHOWCURSOR: AtomicUsize = AtomicUsize::new(0);
static REAL_XINPUT: AtomicUsize = AtomicUsize::new(0);
static REAL_GPA: AtomicUsize = AtomicUsize::new(0);
static REAL_SDL_BUTTON: AtomicUsize = AtomicUsize::new(0);
static REAL_SDL_AXIS: AtomicUsize = AtomicUsize::new(0);
/// What GetAsyncKeyState / GetRawInputData / XInputGetState chained to at install, kept when `rechain` moves the
/// "real" one: a hook re-entered on its own thread (the chain looped back to us) calls this (cac_input_pure::chained).
static FIRST_ASYNC: AtomicUsize = AtomicUsize::new(0);
static FIRST_RAW_DATA: AtomicUsize = AtomicUsize::new(0);
static FIRST_XINPUT: AtomicUsize = AtomicUsize::new(0);
/// mouse_block on|off probe edges.
static MOUSE_BLOCK: cac_input_pure::BlockEdge = cac_input_pure::BlockEdge::new();

const IN_ASYNC: u8 = 1;
const IN_RAW: u8 = 2;
const IN_XINPUT: u8 = 4;
thread_local! {
    /// Which of the re-chained hooks this thread is inside now (bits IN_*).
    static INSIDE: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

/// Marks this thread as inside one hook until dropped. `enter` is None when the thread is already inside it: the chain
/// came back to us, and the caller must call its install-time function instead of the chain.
struct Inside(u8);

impl Inside {
    fn enter(bit: u8) -> Option<Inside> {
        INSIDE
            .try_with(|c| {
                if c.get() & bit != 0 {
                    None
                } else {
                    c.set(c.get() | bit);
                    Some(Inside(bit))
                }
            })
            // no thread-local storage (thread exiting): no loop can be told apart, go on as before
            .unwrap_or(Some(Inside(0)))
    }
}

impl Drop for Inside {
    fn drop(&mut self) {
        let bit = self.0;
        let _ = INSIDE.try_with(|c| c.set(c.get() & !bit));
    }
}

/// The re-entered path of a re-chained hook: its install-time function.
fn first_of(real: &AtomicUsize, first: &AtomicUsize) -> usize {
    cac_input_pure::chained(true, real.load(Relaxed), first.load(Relaxed))
}
/// Mouse buttons held when the studio closed (see `cac_input_pure::HeldAtClose`).
static HELD_AT_CLOSE: cac_input_pure::HeldAtClose = cac_input_pure::HeldAtClose::new();
/// A GetAsyncKeyState to poll the open key with even if the game does not import it (resolved from user32).
static POLL_ASYNC: AtomicUsize = AtomicUsize::new(0);

/// The last rect the game asked `ClipCursor` for (left, top, right, bottom) and whether it is set.
static CLIP: [AtomicI32; 4] = [const { AtomicI32::new(0) }; 4];
static CLIP_SET: AtomicU32 = AtomicU32::new(0);

/// Per-hook counters of calls answered with something other than a plain pass (for `stats_line`).
static HIDDEN: [AtomicU32; 8] = [const { AtomicU32::new(0) }; 8];
const H_ASYNC: usize = 0;
const H_KEYSTATE: usize = 1;
const H_RAW: usize = 2;
const H_XINPUT: usize = 3;
const H_SDL: usize = 4;
const H_CLIP: usize = 5;
const H_SETPOS: usize = 6;
const H_OTHER: usize = 7;
/// Plain observed calls of the observe-only hooks.
static SEEN_GETCURSORPOS: AtomicU32 = AtomicU32::new(0);
static SEEN_SHOWCURSOR: AtomicU32 = AtomicU32::new(0);

fn hide(i: usize) {
    HIDDEN[i].fetch_add(1, Relaxed);
}

/// Loads a chained function; `None` if the slot was not set (then the hook answers a safe default).
macro_rules! real {
    ($slot:expr, $ty:ty) => {{
        let p = $slot.load(Relaxed);
        if p == 0 {
            None
        } else {
            // SAFETY: the slot holds the address `iat::patch` returned for exactly this import, whose
            // signature is `$ty` (the Win32 prototype).
            Some(unsafe { std::mem::transmute::<usize, $ty>(p) })
        }
    }};
}

/// The focus and sink, once installed.
fn ctx() -> Option<(&'static Focus, &'static InputSink)> {
    Some((*FOCUS.get()?, *SINK.get()?))
}

// ------------------------------------------------------------------ the open key and the pad chord

type AsyncFn = unsafe extern "system" fn(i32) -> i16;

/// Reads the REAL open-key state (rate limited) and raises the toggle request on a press. Safe from any thread.
fn observe_open_key(sink: &InputSink, now: u64) {
    if !sink.poll_due(now) {
        return;
    }
    if let Some(f) = real!(POLL_ASYNC, AsyncFn) {
        // SAFETY: a documented Win32 call with a plain integer argument.
        let s = unsafe { f(sink.open_vk() as i32) };
        sink.observe_open_key(s < 0, now);
    }
}

/// The REAL state of key `vk` (the unhooked GetAsyncKeyState from user32), whoever owns input. For the animation
/// wheel's held key and its move watch. false before `install`.
pub fn real_key_down(vk: u16) -> bool {
    let Some(f) = real!(POLL_ASYNC, AsyncFn) else { return false };
    // SAFETY: a documented Win32 call with a plain integer argument.
    catch_unwind(AssertUnwindSafe(|| unsafe { f(i32::from(vk)) } < 0)).unwrap_or(false)
}

/// The animation wheel is on screen: the right stick is the wheel's too (while the studio menu is open it keeps
/// turning the game camera).
pub static WHEEL_STICKS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn wheel_open() -> bool {
    WHEEL_STICKS.load(Relaxed)
}

/// For the worker: polls the open key now (rate limited) in case the game never asks for it. Cheap.
pub fn poll_toggle() {
    if let Some((_, sink)) = ctx() {
        observe_open_key(sink, now_ms());
    }
}

/// A chord edge: with the studio open it closes it (the only thing a hook ever does to the focus); otherwise
/// it asks the worker to open it.
fn chord_pressed(focus: &Focus, sink: &InputSink, neutral: bool, now: u64) {
    if neutral {
        if sink.close_allowed(now) {
            focus.close();
        }
    } else {
        sink.request_toggle(now);
    }
}

// ------------------------------------------------------------------ keyboard

unsafe extern "system" fn h_async_key_state(vk: i32) -> i16 {
    let Some(real) = real!(REAL_ASYNC, AsyncFn) else { return 0 };
    let Some(_inside) = Inside::enter(IN_ASYNC) else {
        // SAFETY: an address this slot held (`install` / `rechain`), GetAsyncKeyState's signature.
        return unsafe { std::mem::transmute::<usize, AsyncFn>(first_of(&REAL_ASYNC, &FIRST_ASYNC))(vk) };
    };
    let Some((focus, sink)) = ctx() else { return unsafe { real(vk) } };
    let now = now_ms();
    if focus.verdict(Call::AsyncKeyState, now) == Verdict::Pass {
        let r = unsafe { real(vk) };
        // a mouse button still held from when the studio closed reads as up until it is released once
        if !HELD_AT_CLOSE.allows_down(vk, r < 0) {
            hide(H_ASYNC);
            return 0;
        }
        let _ = catch_unwind(AssertUnwindSafe(|| {
            if vk == sink.open_vk() as i32 {
                sink.observe_open_key(r < 0, now);
            } else {
                observe_open_key(sink, now);
            }
        }));
        return r;
    }
    // Neutral: the key reads as up. The open key and the studio's keys come from the real state.
    let r = catch_unwind(AssertUnwindSafe(|| {
        hide(H_ASYNC);
        observe_open_key(sink, now);
        // the real state is the whole desktop's: keys typed into another program are not the studio's
        if IN_FRONT.load(Relaxed) && !sink.raw_keyboard_fresh(now) {
            // SAFETY: the same documented call; `real` is the chained GetAsyncKeyState.
            sink.scan_keys(now, |k| unsafe { real(k as i32) } < 0);
        }
    }));
    let _ = r; // a panic here only costs this frame's studio input
    if vk == VK_BACK && injecting(now) {
        return i16::MIN; // down
    }
    0
}

unsafe extern "system" fn h_key_state(vk: i32) -> i16 {
    let Some(real) = real!(REAL_KEYSTATE, AsyncFn) else { return 0 };
    let Some((focus, _)) = ctx() else { return unsafe { real(vk) } };
    if focus.verdict(Call::KeyState, now_ms()) == Verdict::Pass {
        let r = unsafe { real(vk) };
        // a mouse button still held from when the studio closed reads as up here too, until the real (async) state
        // sees it released once; the toggle bit is kept
        if HELD_AT_CLOSE.hides(vk, || real_key_down(vk as u16)) {
            hide(H_KEYSTATE);
            return r & 1;
        }
        return r;
    }
    hide(H_KEYSTATE);
    0
}

type KbStateFn = unsafe extern "system" fn(*mut u8) -> i32;

unsafe extern "system" fn h_keyboard_state(buf: *mut u8) -> i32 {
    let Some(real) = real!(REAL_KBSTATE, KbStateFn) else { return 0 };
    let Some((focus, sink)) = ctx() else { return unsafe { real(buf) } };
    let now = now_ms();
    let v = focus.verdict(Call::KeyboardState, now);
    let r = unsafe { real(buf) };
    if v == Verdict::Pass {
        // observe only: the real key array carries the open key (0x80 = down)
        if r != 0 && !buf.is_null() {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                // SAFETY: a successful GetKeyboardState filled all 256 bytes.
                let down = unsafe { *buf.add(sink.open_vk() as usize & 0xFF) } & 0x80 != 0;
                sink.observe_open_key(down, now);
            }));
        }
        return r;
    }
    if r != 0 && !buf.is_null() {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            hide(H_KEYSTATE);
            // SAFETY: as above; the caller's buffer is 256 bytes by contract.
            let down = unsafe { *buf.add(sink.open_vk() as usize & 0xFF) } & 0x80 != 0;
            sink.observe_open_key(down, now);
            unsafe { std::ptr::write_bytes(buf, 0, 256) };
        }));
    }
    r
}

// ------------------------------------------------------------------ raw input

const RID_INPUT: u32 = 0x1000_0003;
type RawDataFn = unsafe extern "system" fn(*mut c_void, u32, *mut c_void, *mut u32, u32) -> u32;
type RawBufferFn = unsafe extern "system" fn(*mut c_void, *mut u32, u32) -> u32;

unsafe extern "system" fn h_raw_input_data(h: *mut c_void, cmd: u32, data: *mut c_void, size: *mut u32, hdr: u32) -> u32 {
    let Some(real) = real!(REAL_RAW_DATA, RawDataFn) else { return u32::MAX };
    let Some(_inside) = Inside::enter(IN_RAW) else {
        // SAFETY: as in h_async_key_state, GetRawInputData's signature.
        return unsafe { std::mem::transmute::<usize, RawDataFn>(first_of(&REAL_RAW_DATA, &FIRST_RAW_DATA))(h, cmd, data, size, hdr) };
    };
    let Some((focus, sink)) = ctx() else { return unsafe { real(h, cmd, data, size, hdr) } };
    let now = now_ms();
    // The mouse and keyboard verdicts are the same by construction (both Pass or both Neutral).
    if focus.verdict(Call::RawInputMouse, now) == Verdict::Pass {
        return unsafe { real(h, cmd, data, size, hdr) };
    }
    let r = unsafe { real(h, cmd, data, size, hdr) };
    // r = bytes copied, or u32::MAX on error; only a full RID_INPUT item is touched.
    if cmd == RID_INPUT && !data.is_null() && r != u32::MAX && r as usize >= raw::HEADER {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            hide(H_RAW);
            // SAFETY: the OS just wrote `r` bytes at `data`.
            let b = unsafe { std::slice::from_raw_parts_mut(data as *mut u8, r as usize) };
            if let Some(ev) = raw::apply(b, Action::Neutral) {
                sink.feed_raw(ev, now);
            }
        }));
    }
    r
}

unsafe extern "system" fn h_raw_input_buffer(data: *mut c_void, size: *mut u32, hdr: u32) -> u32 {
    let Some(real) = real!(REAL_RAW_BUFFER, RawBufferFn) else { return u32::MAX };
    let Some((focus, sink)) = ctx() else { return unsafe { real(data, size, hdr) } };
    let now = now_ms();
    if focus.verdict(Call::RawInputMouse, now) == Verdict::Pass {
        return unsafe { real(data, size, hdr) };
    }
    // the buffer length is read before the call (with a buffer it is an input only)
    let len = if data.is_null() || size.is_null() { 0 } else { (unsafe { *size }) as usize };
    let r = unsafe { real(data, size, hdr) };
    // r = number of items; 0 = none, u32::MAX = error. A size query (data null) is left alone.
    if len != 0 && r != 0 && r != u32::MAX {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            hide(H_RAW);
            // SAFETY: `data` is the caller's buffer of `len` bytes, now holding `r` items.
            let b = unsafe { std::slice::from_raw_parts_mut(data as *mut u8, len) };
            raw::apply_buffer(b, r, Action::Neutral, |ev| sink.feed_raw(ev, now));
        }));
    }
    r
}

// ------------------------------------------------------------------ pad

type XInputFn = unsafe extern "system" fn(u32, *mut u8) -> u32;

unsafe extern "system" fn h_xinput_get_state(user: u32, state: *mut u8) -> u32 {
    let Some(real) = real!(REAL_XINPUT, XInputFn) else { return 0x48F /* ERROR_DEVICE_NOT_CONNECTED */ };
    let Some(_inside) = Inside::enter(IN_XINPUT) else {
        // SAFETY: as in h_async_key_state, XInputGetState's signature.
        return unsafe { std::mem::transmute::<usize, XInputFn>(first_of(&REAL_XINPUT, &FIRST_XINPUT))(user, state) };
    };
    let Some((focus, sink)) = ctx() else { return unsafe { real(user, state) } };
    let now = now_ms();
    let neutral = focus.verdict(Call::XInputState, now) != Verdict::Pass;
    // the REAL state is read first, before anything is neutralised
    let r = unsafe { real(user, state) };
    if r == 0 && !state.is_null() && user == 0 {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: a successful XInputGetState filled the 16-byte XINPUT_STATE.
            let b = unsafe { std::slice::from_raw_parts_mut(state, xinput::STATE_SIZE) };
            let action = if neutral { Action::Neutral } else { Action::Pass };
            if let Some(s) = xinput::apply(b, action) {
                if neutral {
                    hide(H_XINPUT);
                }
                // also while the game owns input: the animation wheel's chord and move watch read it (the state was
                // read before anything was neutralised)
                sink.set_pad(s);
                if sink.chord_edge(s.buttons) {
                    chord_pressed(focus, sink, neutral, now);
                }
                if !neutral {
                    // anim_wheel_mode = game_wheel: LB / RB track the game wheel's tab; our page's buttons are hidden
                    crate::anim_wheel::game_pad_read(1, 0x0100 | 0x0200, s.buttons);
                    crate::anim_wheel::game_filter_xinput(b);
                }
            }
        }));
    } else if r == 0 && !state.is_null() && neutral {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            hide(H_XINPUT);
            // SAFETY: as above.
            let b = unsafe { std::slice::from_raw_parts_mut(state, xinput::STATE_SIZE) };
            xinput::apply(b, Action::Neutral);
        }));
    }
    if r == 0 && !state.is_null() && injecting(now) {
        // XINPUT_STATE: dwPacketNumber (u32), then wButtons (u16) at +4; a new packet number so the change is seen
        let _ = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: a successful XInputGetState filled the 16-byte XINPUT_STATE.
            let b = unsafe { std::slice::from_raw_parts_mut(state, xinput::STATE_SIZE) };
            let buttons = u16::from_le_bytes([b[4], b[5]]) | XINPUT_B;
            b[4..6].copy_from_slice(&buttons.to_le_bytes());
            let pk = u32::from_le_bytes([b[0], b[1], b[2], b[3]]).wrapping_add(1);
            b[0..4].copy_from_slice(&pk.to_le_bytes());
        }));
    }
    r
}

// SDL3 gamepad reads. UNPROVEN: they only take effect if larp resolves the two functions through the kernel32
// GetProcAddress import AFTER `install` ran (see `h_get_proc_address`).
type SdlButtonFn = unsafe extern "C" fn(*mut c_void, i32) -> bool;
type SdlAxisFn = unsafe extern "C" fn(*mut c_void, i32) -> i16;
const SDL_AXIS_RIGHTX: i32 = 2;
const SDL_AXIS_RIGHTY: i32 = 3;

/// The pad's USB vendor (SDL_GetGamepadVendor), read once per pad: 0 = not read yet. Bit 16 marks "read".
static PAD_VENDOR: AtomicU32 = AtomicU32::new(0);
static PAD_SEEN: AtomicUsize = AtomicUsize::new(0);
const SONY_VENDOR: u32 = 0x054C;
type SdlVendorFn = unsafe extern "C" fn(*mut c_void) -> u16;

/// Reads the vendor of the pad the game polls (once per pad pointer), so the studio names buttons the way the pad
/// prints them. SDL_GetGamepadVendor is resolved from the SDL3.dll the game loaded; absent, the style stays Xbox.
fn note_pad_vendor(pad: *mut c_void) {
    if pad.is_null() || PAD_SEEN.swap(pad as usize, Relaxed) == pad as usize {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: documented calls with static NUL-terminated names.
        let sdl = unsafe { GetModuleHandleW(SDL3_W.as_ptr()) };
        if sdl.is_null() {
            return;
        }
        let Some(f) = (unsafe { GetProcAddress(sdl, b"SDL_GetGamepadVendor\0".as_ptr()) }) else { return };
        // SAFETY: SDL_GetGamepadVendor(SDL_Gamepad*) -> Uint16, given the pad pointer the game itself just polled.
        let v = unsafe { std::mem::transmute::<_, SdlVendorFn>(f)(pad) } as u32;
        PAD_VENDOR.store(v | 0x1_0000, Relaxed);
    }));
}

/// The pad in use is a PlayStation controller (Sony's USB vendor id).
pub fn pad_is_playstation() -> bool {
    PAD_VENDOR.load(Relaxed) & 0xFFFF == SONY_VENDOR
}

/// For the UI thread, every studio tick while it is open: reads the pad the game polls through SDL directly (the real
/// SDL functions, not our hooks), so the studio sees every button and axis even when the game asks for only a few
/// of them (owner 2026-12-10: the D-pad only half worked in the studio). Does nothing before the game polled a pad.
pub fn poll_sdl_pad() {
    let (Some(btn), Some(axis)) = (real!(REAL_SDL_BUTTON, SdlButtonFn), real!(REAL_SDL_AXIS, SdlAxisFn)) else { return };
    let Some((focus, sink)) = ctx() else { return };
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // every open pad, OR-ed: the game polls more than one SDL pad, and our per-call writes from its polling
        // flickered between them (owner 2026-12-10: D-pad, LB and RB needed several presses)
        let mut pads = open_sdl_pads();
        if pads.is_empty() {
            let seen = PAD_SEEN.load(Relaxed) as *mut c_void;
            if seen.is_null() {
                return;
            }
            pads.push(seen);
        }
        let mut mask = 0u32;
        let mut axes = [0i16; 6];
        for &pad in &pads {
            for b in 0..=14 {
                // SAFETY: SDL_GetGamepadButton(SDL_Gamepad*, button) on a pad SDL lists as open.
                if unsafe { btn(pad, b) } {
                    mask |= 1 << b;
                }
            }
            for (a, slot) in axes.iter_mut().enumerate() {
                // SAFETY: SDL_GetGamepadAxis(SDL_Gamepad*, axis), same pad.
                let v = unsafe { axis(pad, a as i32) };
                if v.unsigned_abs() > slot.unsigned_abs() {
                    *slot = v;
                }
            }
        }
        sink.set_sdl_mask(mask);
        for (a, v) in axes.iter().enumerate() {
            sink.set_sdl_axis(a as i32, *v);
        }
        if sink.chord_edge_sdl(mask) {
            // the studio open: the chord closes it. Closed (the animation wheel polls too): the chord asks to open it,
            // as the game's own SDL read would have (this poll may take the edge first)
            let now = now_ms();
            let neutral = focus.verdict(Call::SdlGamepadButton, now) != Verdict::Pass;
            chord_pressed(focus, sink, neutral, now);
        }
    }));
}

type SdlGetGamepadsFn = unsafe extern "C" fn(*mut i32) -> *mut u32;
type SdlGamepadFromIdFn = unsafe extern "C" fn(u32) -> *mut c_void;
type SdlFreeFn = unsafe extern "C" fn(*mut c_void);

/// The SDL pads the game has open (SDL_GetGamepads + SDL_GetGamepadFromID, which only returns opened pads).
fn open_sdl_pads() -> Vec<*mut c_void> {
    let mut out = Vec::new();
    // SAFETY: documented calls with static NUL-terminated names.
    let sdl = unsafe { GetModuleHandleW(SDL3_W.as_ptr()) };
    if sdl.is_null() {
        return out;
    }
    let f = |n: &[u8]| unsafe { GetProcAddress(sdl, n.as_ptr()) };
    let (Some(list), Some(from), Some(free)) = (f(b"SDL_GetGamepads\0"), f(b"SDL_GetGamepadFromID\0"), f(b"SDL_free\0")) else { return out };
    // SAFETY: SDL3 signatures; the id array is SDL-allocated and freed with SDL_free.
    unsafe {
        let (list, from, free) = (
            std::mem::transmute::<_, SdlGetGamepadsFn>(list),
            std::mem::transmute::<_, SdlGamepadFromIdFn>(from),
            std::mem::transmute::<_, SdlFreeFn>(free),
        );
        let mut n = 0i32;
        let ids = list(&mut n);
        if ids.is_null() {
            return out;
        }
        for i in 0..n.clamp(0, 16) as usize {
            let pad = from(*ids.add(i));
            if !pad.is_null() {
                out.push(pad);
            }
        }
        free(ids as *mut c_void);
    }
    out
}

unsafe extern "C" fn h_sdl_button(pad: *mut c_void, button: i32) -> bool {
    let Some(real) = real!(REAL_SDL_BUTTON, SdlButtonFn) else { return false };
    let Some((focus, sink)) = ctx() else { return unsafe { real(pad, button) } };
    let now = now_ms();
    let neutral = focus.verdict(Call::SdlGamepadButton, now) != Verdict::Pass;
    let r = unsafe { real(pad, button) };
    note_pad_vendor(pad);
    if neutral {
        // open: the studio polls every pad itself (`poll_sdl_pad`), the close chord included
        hide(H_SDL);
        return button == SDL_BUTTON_EAST && injecting(now);
    }
    let hidden = catch_unwind(AssertUnwindSafe(|| {
        let bits = sink.set_sdl_button(button, r);
        if sink.chord_edge_sdl(bits) {
            chord_pressed(focus, sink, neutral, now);
        }
        // anim_wheel_mode = game_wheel: LB / RB per pad track the game wheel's tab; our page's buttons are hidden
        let bit = if (0..32).contains(&button) { cac_input_pure::sdl_to_xinput(1 << button) } else { 0 };
        crate::anim_wheel::game_pad_read(pad as usize, bit, if r { bit } else { 0 });
        bit != 0 && crate::anim_wheel::game_hidden_buttons() & bit != 0
    }))
    .unwrap_or(false);
    if hidden {
        return false;
    }
    if neutral {
        hide(H_SDL);
        return false;
    }
    r || (button == SDL_BUTTON_EAST && injecting(now))
}

unsafe extern "C" fn h_sdl_axis(pad: *mut c_void, axis: i32) -> i16 {
    let Some(real) = real!(REAL_SDL_AXIS, SdlAxisFn) else { return 0 };
    let Some((focus, sink)) = ctx() else { return unsafe { real(pad, axis) } };
    let neutral = focus.verdict(Call::SdlGamepadAxis, now_ms()) != Verdict::Pass;
    let r = unsafe { real(pad, axis) };
    if neutral {
        let _ = catch_unwind(AssertUnwindSafe(|| sink.set_sdl_axis(axis, r)));
        // the right stick (SDL_GAMEPAD_AXIS_RIGHTX / RIGHTY) keeps turning the game camera while the studio is open;
        // the left stick, the triggers and every button stay the studio's
        if matches!(axis, SDL_AXIS_RIGHTX | SDL_AXIS_RIGHTY) && !WHEEL_STICKS.load(Relaxed) {
            return r;
        }
        hide(H_SDL);
        return 0;
    }
    if crate::anim_wheel::game_axes_hidden() {
        // the game wheel's Animations page: its wheel must not move under ours
        return 0;
    }
    r
}

const fn wide<const N: usize>(s: &[u8; N]) -> [u16; N] {
    let mut o = [0u16; N];
    let mut i = 0;
    while i < N {
        o[i] = s[i] as u16;
        i += 1;
    }
    o
}
const SDL3_W: [u16; 9] = wide(b"SDL3.dll\0");

type GpaFn = unsafe extern "system" fn(*mut c_void, *const c_char) -> *mut c_void;

unsafe extern "system" fn h_get_proc_address(module: *mut c_void, name: *const c_char) -> *mut c_void {
    let Some(real) = real!(REAL_GPA, GpaFn) else { return std::ptr::null_mut() };
    let p = unsafe { real(module, name) };
    // ordinals (high word zero) and failures pass straight through
    if p.is_null() || (name as usize) < 0x1_0000 {
        return p;
    }
    let out = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: GetProcAddress itself would have faulted on a bad name; it is a NUL-terminated string.
        let n = unsafe { CStr::from_ptr(name) }.to_bytes();
        let (slot, ours): (&AtomicUsize, usize) = match n {
            b"SDL_GetGamepadButton" => (&REAL_SDL_BUTTON, h_sdl_button as SdlButtonFn as usize),
            b"SDL_GetGamepadAxis" => (&REAL_SDL_AXIS, h_sdl_axis as SdlAxisFn as usize),
            _ => return p,
        };
        // SAFETY: a documented call with a static NUL-terminated wide name.
        let sdl = unsafe { GetModuleHandleW(SDL3_W.as_ptr()) };
        if sdl as usize != module as usize || p as usize == ours {
            return p;
        }
        slot.store(p as usize, Relaxed);
        ours as *mut c_void
    }));
    out.unwrap_or(p)
}

// ------------------------------------------------------------------ cursor

type GetCursorPosFn = unsafe extern "system" fn(*mut c_void) -> i32;
type SetCursorPosFn = unsafe extern "system" fn(i32, i32) -> i32;
type ClipFn = unsafe extern "system" fn(*const RECT) -> i32;
type ShowCursorFn = unsafe extern "system" fn(i32) -> i32;

unsafe extern "system" fn h_get_cursor_pos(p: *mut c_void) -> i32 {
    let Some(real) = real!(REAL_GETCURSORPOS, GetCursorPosFn) else { return 0 };
    SEEN_GETCURSORPOS.fetch_add(1, Relaxed);
    unsafe { real(p) }
}

static CURSOR_SHOW_BUMPS: AtomicI32 = AtomicI32::new(0);
static CURSOR_ENSURED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Asks (posted WM_SETCURSOR) for the native cursor while the studio is open and it is hidden (owner 12-19).
static CURSOR_NUDGE: cac_input_pure::hostside::CursorNudge = cac_input_pure::hostside::CursorNudge::new();
static OWN_POINTER: cac_input_pure::hostside::OwnPointer = cac_input_pure::hostside::OwnPointer::new();
/// The window's raw mouse has moved the studio pointer at least once (deltas reach the sink).
static RAW_MOTION_SEEN: AtomicBool = AtomicBool::new(false);

/// Whether the confinement `confine_cursor` applied is ours to lift. While the studio draws its own
/// pointer the OS cursor must stay inside the game window: left unconfined it keeps travelling past
/// the canvas edge the drawn pointer clamps at, onto another monitor, and a click there steals
/// focus (owner report 2026-12-22 on v0.2.21-beta.1: drawn and real cursor apart, real cursor
/// leaving the game screen).
static CONFINED_SET: AtomicBool = AtomicBool::new(false);

/// Evidence for whether the OS cursor moves freely while the studio is open. Free (the unclip in `on_open`
/// took, nothing recentres it): the drawn pointer is placed from the OS cursor's absolute
/// position every frame, so the two can never drift apart. Held (a launcher recentres or clips
/// it anyway): summed deltas drive the pointer, as before.
static EVIDENCE: Mutex<Option<cac_input_pure::hostside::CursorEvidence>> = Mutex::new(None);
/// Starts true: the native cursor is exposed first (confinement, arrow and
/// ShowCursor bumps undo the engine's capture from the mod side), and the
/// movement evidence demotes to the drawn pointer only if the cursor still
/// does not move once released.
static CURSOR_FREE: AtomicBool = AtomicBool::new(true);

/// The title's window was in front in the last studio frame. While it is not, the mouse and the keys belong to another
/// program: they move nothing in the studio, and that program's cursor says nothing about ours.
static IN_FRONT: AtomicBool = AtomicBool::new(true);

/// Whether the title is in front: a window of this process is, or the one the guarded window sits in.
fn title_in_front() -> bool {
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, GetForegroundWindow, GetWindowThreadProcessId, GA_ROOT};
    let hwnd = GUARD_HWND.load(Acquire);
    if hwnd == 0 {
        return true;
    }
    // SAFETY: plain queries; a null or closed window just gives 0.
    unsafe {
        let fg = GetForegroundWindow();
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, &mut pid);
        !fg.is_null() && (pid == GetCurrentProcessId() || GetAncestor(hwnd as _, GA_ROOT) == fg)
    }
}

/// UI thread, every studio frame: follows the title's window leaving the front and coming back. Returns whether the
/// studio may use the mouse and keys this frame.
fn follow_front(sink: &InputSink, p: &mut cac_render::cursor::Pointer) -> bool {
    let front = title_in_front();
    let was = IN_FRONT.swap(front, AcqRel);
    if front && was {
        return true;
    }
    // Away, and in the first frame back: nothing done in another program counts, and a button or key whose release went
    // there is not held any more.
    sink.clear();
    p.release_all();
    RIGHT_DRAG.reset();
    LL_DX.store(0, Relaxed);
    LL_DY.store(0, Relaxed);
    crate::hotkeys::forget_held();
    *EVIDENCE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    if !front {
        if was {
            crate::log("input: the title's window left the front; the menu waits for it");
        }
        confine_cursor(); // lets the cursor go
        return false;
    }
    // Back: what `on_open` sets up is set up again, another mod may have taken its place on the way.
    let _ = catch_unwind(AssertUnwindSafe(refront_window_guard));
    let _ = catch_unwind(AssertUnwindSafe(guard_raw_target));
    OWN_POINTER.resume();
    HIDE_CURSOR_NEXT_MS.store(0, Relaxed);
    CURSOR_REPORTED.store(false, Relaxed);
    CURSOR_REPORT_T0.store(0, Relaxed);
    // SAFETY: plain query.
    let fg = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() } as usize;
    let guard = GUARD_HWND.load(Acquire);
    crate::log(&format!(
        "input: the title is in front again (window {fg:#x}, {})",
        if fg == guard { "the guarded one".to_string() } else { format!("the guarded one is {guard:#x}") }
    ));
    true
}

/// Keeps the OS cursor inside the game window's client area while the studio is open.
/// Re-asserted every studio frame (the game or launcher may lift it); released when the window
/// is not in front, so alt-tabbing away never traps the cursor. `on_close` gives the game's own
/// clip back, which supersedes this one.
fn confine_cursor() {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetForegroundWindow};
    let Some(real) = real!(REAL_CLIP, ClipFn) else { return };
    let release = |real: ClipFn| {
        if CONFINED_SET.swap(false, AcqRel) {
            // SAFETY: ClipCursor(NULL) removes the clip.
            unsafe { real(std::ptr::null()) };
        }
    };
    let hwnd = GUARD_HWND.load(Acquire);
    // SAFETY: plain query.
    if hwnd == 0 || unsafe { GetForegroundWindow() } as usize != hwnd {
        release(real);
        return;
    }
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: documented call with a valid out pointer and the game's own window handle.
    if unsafe { GetClientRect(hwnd as _, &mut rc) } == 0 || rc.right <= rc.left || rc.bottom <= rc.top {
        return;
    }
    let (mut tl, mut br) = (POINT { x: rc.left, y: rc.top }, POINT { x: rc.right, y: rc.bottom });
    // SAFETY: documented calls with valid in/out points.
    if unsafe { ClientToScreen(hwnd as _, &mut tl) } == 0 || unsafe { ClientToScreen(hwnd as _, &mut br) } == 0 {
        return;
    }
    let want = RECT { left: tl.x, top: tl.y, right: br.x, bottom: br.y };
    let mut cur = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: documented call with a valid out pointer.
    if unsafe { GetClipCursor(&mut cur) } != 0
        && cur.left == want.left
        && cur.top == want.top
        && cur.right == want.right
        && cur.bottom == want.bottom
    {
        CONFINED_SET.store(true, Release);
        return;
    }
    // SAFETY: a valid RECT for the call.
    if unsafe { real(&want) } != 0 {
        CONFINED_SET.store(true, Release);
    }
}

// ---- the own pointer's mouse: a low-level mouse hook on a thread of ours
//
// staxx 12-19 (VODKA, Windows): with our own pointer drawn it "still wiggles but no moving around". The native cursor
// is held in place and the game reads its raw mouse without WM_INPUT reaching the window procedure (about 30 hidden
// messages a second while the mouse moved), so neither source moves the pointer. A WH_MOUSE_LL hook sees every move
// before the system cursor moves: the move's point less the cursor's place is the move, however the cursor is held.
// Hooked only while our pointer is drawn; the hook thread ends itself on the first move after the studio closes.

/// Screen pixels moved since the last studio frame, summed by the hook.
static LL_DX: AtomicI32 = AtomicI32::new(0);
static LL_DY: AtomicI32 = AtomicI32::new(0);
/// A move came through the hook since it was placed: it is then the pointer's only source of motion.
static LL_SEEN: AtomicBool = AtomicBool::new(false);
/// A hook thread is starting or running.
static LL_RUNNING: AtomicBool = AtomicBool::new(false);
/// The hook thread's id once its hook is placed (0 otherwise), for the quit message.
static LL_TID: AtomicU32 = AtomicU32::new(0);
/// Moves seen by the hook, and by the windows' raw input, since the hook was placed: which one moves the pointer is
/// chosen from them once the hook has seen `LL_CHOOSE_AFTER` moves (raw input when it carries at least half as many).
static LL_MOVES: AtomicU32 = AtomicU32::new(0);
static RAW_MOVES: AtomicU32 = AtomicU32::new(0);
const LL_CHOOSE_AFTER: u32 = 200;
/// 0 not chosen yet, `BY_HOOK`, `BY_RAW` (kept for the session; the hook is not placed again once raw input won).
static LL_CHOICE: AtomicU32 = AtomicU32::new(0);
const BY_HOOK: u32 = 1;
const BY_RAW: u32 = 2;

unsafe extern "system" fn h_ll_mouse(code: i32, wp: usize, lp: isize) -> isize {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{CallNextHookEx, GetCursorPos, PostQuitMessage, MSLLHOOKSTRUCT, WM_MOUSEMOVE};
    if code == 0 && wp as u32 == WM_MOUSEMOVE && lp != 0 {
        let open = catch_unwind(AssertUnwindSafe(|| {
            ctx().is_some_and(|(focus, _)| focus.verdict(Call::RawInputMouse, now_ms()) != Verdict::Pass)
        }))
        .unwrap_or(false);
        if open && !IN_FRONT.load(Relaxed) {
            // the move belongs to the program in front
        } else if open {
            // SAFETY: for HC_ACTION the system passes an MSLLHOOKSTRUCT in `lp`.
            let m = unsafe { &*(lp as *const MSLLHOOKSTRUCT) };
            let mut cur = POINT { x: 0, y: 0 };
            // SAFETY: a documented call with a valid out pointer (our own import, not a hooked one).
            if unsafe { GetCursorPos(&mut cur) } != 0 {
                let (dx, dy) = (m.pt.x.wrapping_sub(cur.x), m.pt.y.wrapping_sub(cur.y));
                if dx != 0 || dy != 0 {
                    LL_DX.fetch_add(dx, Relaxed);
                    LL_DY.fetch_add(dy, Relaxed);
                    LL_MOVES.fetch_add(1, Relaxed);
                    LL_SEEN.store(true, Relaxed);
                }
            }
        } else {
            // the studio closed: this thread's loop ends and the hook comes off
            // SAFETY: posts WM_QUIT to this (the hook's own) thread.
            unsafe { PostQuitMessage(0) };
        }
    }
    // SAFETY: passes the event on as documented.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wp, lp) }
}

static LL_STOP_WANTED: AtomicBool = AtomicBool::new(false);

/// Places the low-level mouse hook on a thread of ours (once while running).
fn ll_mouse_start() {
    if LL_CHOICE.load(Relaxed) == BY_RAW || LL_RUNNING.compare_exchange(false, true, AcqRel, Acquire).is_err() {
        return;
    }
    LL_STOP_WANTED.store(false, Release);
    LL_SEEN.store(false, Relaxed);
    LL_MOVES.store(0, Relaxed);
    RAW_MOVES.store(0, Relaxed);
    LL_DX.store(0, Relaxed);
    LL_DY.store(0, Relaxed);
    let spawned = std::thread::Builder::new().name("vw-pointer-mouse".into()).spawn(|| {
        use windows_sys::Win32::System::Threading::GetCurrentThreadId;
        use windows_sys::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetMessageW, SetWindowsHookExW, UnhookWindowsHookEx, MSG, WH_MOUSE_LL};
        // The hook gets unscaled screen coordinates. The title is display-scaled, so without this GetCursorPos gives this
        // thread scaled ones, and their difference (staxx 12-23, 125 %) throws the pointer into the corner on every move.
        // SAFETY: a documented call; it affects this thread only.
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        // SAFETY: a low-level hook runs on this thread's message loop below; the module handle is only a label for it.
        let hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(h_ll_mouse), GetModuleHandleW(std::ptr::null()), 0) };
        if hook.is_null() {
            crate::log("input: the pointer's mouse hook could not be placed; the pointer moves by window raw input only");
            LL_RUNNING.store(false, Release);
            return;
        }
        // SAFETY: plain query.
        LL_TID.store(unsafe { GetCurrentThreadId() }, Release);
        if LL_STOP_WANTED.swap(false, AcqRel) {
            unsafe { UnhookWindowsHookEx(hook) };
            LL_TID.store(0, Release);
            LL_SEEN.store(false, Relaxed);
            LL_RUNNING.store(false, Release);
            return;
        }
        crate::log("input: the pointer's mouse hook is placed (moves read before the held cursor)");
        // SAFETY: zeroed MSG is a valid out buffer.
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        // SAFETY: this thread's own queue; ends on WM_QUIT (0) or an error (-1).
        while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {}
        // SAFETY: the hook placed above, on this thread.
        unsafe { UnhookWindowsHookEx(hook) };
        LL_TID.store(0, Release);
        LL_SEEN.store(false, Relaxed);
        LL_RUNNING.store(false, Release);
    });
    if spawned.is_err() {
        LL_RUNNING.store(false, Release);
    }
}

/// Takes the hook off (when our pointer is no longer drawn).
fn ll_mouse_stop() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
    LL_STOP_WANTED.store(true, Release);
    let tid = LL_TID.load(Acquire);
    if tid != 0 {
        // SAFETY: a message to our own hook thread's queue.
        unsafe { PostThreadMessageW(tid, WM_QUIT, 0, 0) };
    }
}
/// WM_SETCURSOR messages our window procedure handled while the studio was open, this opening (ours + the title's).
static SETCURSOR_SEEN: AtomicU32 = AtomicU32::new(0);
/// The cursor-state line was logged this opening.
static CURSOR_SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The cursor-decision line was logged this opening (`report_cursor`), and when the opening was first seen there.
static CURSOR_REPORTED: AtomicBool = AtomicBool::new(false);
static CURSOR_REPORT_T0: AtomicU64 = AtomicU64::new(0);
/// Where the pointer's last move came from: 0 held native cursor position, 1 window raw input, 2 mouse hook.
static POINTER_SOURCE: AtomicU8 = AtomicU8::new(0);

/// The native cursor's state: (showing with a shape, CURSORINFO flags, cursor handle). None when it cannot be read.
fn native_cursor() -> Option<(bool, u32, usize)> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorInfo, CURSORINFO, CURSOR_SHOWING};
    let mut ci = CURSORINFO { cbSize: std::mem::size_of::<CURSORINFO>() as u32, ..Default::default() };
    // SAFETY: documented call with cbSize set and a valid out pointer.
    if unsafe { GetCursorInfo(&mut ci) } == 0 {
        return None;
    }
    Some((ci.flags & CURSOR_SHOWING != 0 && !ci.hCursor.is_null(), ci.flags, ci.hCursor as usize))
}

/// Next timestamp (ms) we may nudge the game window with WM_SETCURSOR to clear a re-shown native cursor.
static HIDE_CURSOR_NEXT_MS: AtomicU64 = AtomicU64::new(0);

/// The stock arrow cursor handle, loaded once (0 = not loaded yet).
static ARROW_CURSOR: AtomicUsize = AtomicUsize::new(0);

/// The stock Windows arrow, for showing the native cursor as the studio pointer.
fn arrow_cursor() -> *mut c_void {
    use windows_sys::Win32::UI::WindowsAndMessaging::{LoadCursorW, IDC_ARROW};
    let cached = ARROW_CURSOR.load(Acquire);
    if cached != 0 {
        return cached as *mut c_void;
    }
    // SAFETY: documented call; NULL instance with a stock cursor id.
    let h = unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) };
    if !h.is_null() {
        ARROW_CURSOR.store(h as usize, Release);
    }
    h as *mut c_void
}

/// UI thread, every studio frame: keep exactly one cursor on screen. When the OS cursor moves
/// freely it IS the studio pointer (owner request 2026-12-23: use the native Windows mouse and
/// expose it while the menu is up), so make sure it shows; when a launcher holds it, the studio
/// draws its own pointer and the native one stays hidden (staxx / 9070xt 12-22).
fn sync_native_cursor() {
    if CURSOR_FREE.load(Relaxed) {
        show_native_cursor();
    } else {
        hide_native_cursor();
    }
}

/// Nudges the game window with WM_SETCURSOR so the subclass applies the arrow shape, and bumps
/// the ShowCursor display counter if it is below zero. Bumps are counted in
/// `CURSOR_SHOW_BUMPS` and given back when the studio closes.
fn show_native_cursor() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, HTCLIENT, WM_MOUSEMOVE, WM_SETCURSOR};
    let hwnd = GUARD_HWND.load(Acquire);
    if hwnd == 0 {
        return;
    }
    let Some((showing, _, _)) = native_cursor() else { return };
    if showing {
        return;
    }
    let now = now_ms();
    let next = HIDE_CURSOR_NEXT_MS.load(Relaxed);
    if now < next {
        return;
    }
    HIDE_CURSOR_NEXT_MS.store(now + 250, Relaxed);
    // The ShowCursor display counter belongs to the game window's thread
    // queue, where the engine drove it negative capturing the cursor, so
    // the bumps that undo it must run there too: nudge WM_SETCURSOR and
    // let the subclass handler do them (it also sets the arrow shape).
    // SAFETY: a plain message with no pointers, to the game window our procedure is subclassed on.
    unsafe { PostMessageW(hwnd as _, WM_SETCURSOR, hwnd, ((WM_MOUSEMOVE << 16) | HTCLIENT) as isize) };
}

fn hide_native_cursor() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, HTCLIENT, WM_MOUSEMOVE, WM_SETCURSOR};
    let hwnd = GUARD_HWND.load(Acquire);
    if hwnd == 0 {
        return;
    }
    let Some((showing, flags, shape)) = native_cursor() else { return };
    if !showing {
        return;
    }
    let now = now_ms();
    let next = HIDE_CURSOR_NEXT_MS.load(Relaxed);
    if now < next {
        return;
    }
    HIDE_CURSOR_NEXT_MS.store(now + 250, Relaxed);
    // SAFETY: a plain message with no pointers, to the game window our procedure is subclassed on.
    let posted = unsafe { PostMessageW(hwnd as _, WM_SETCURSOR, hwnd, ((WM_MOUSEMOVE << 16) | HTCLIENT) as isize) } != 0;
    if !CURSOR_SAID.swap(true, Relaxed) {
        crate::log(&format!(
            "input: native cursor visible while own pointer is active (flags={flags:#x} shape={shape:#x} wm_setcursor_seen={}); clearing via WM_SETCURSOR (posted={posted})",
            SETCURSOR_SEEN.load(Relaxed),
        ));
    }
}

/// UI thread, every studio frame: whether the studio draws its own pointer because the native cursor stays hidden
/// (GetCursorInfo: count below 0 or no shape; an unreadable state counts as hidden, a second pointer beats none).
pub fn draw_own_pointer() -> bool {
    if !IN_FRONT.load(Relaxed) {
        // the cursor on screen is another program's: no reason to change ours
        return cac_input_pure::hostside::pointer_drawn(CURSOR_FREE.load(Relaxed), OWN_POINTER.drawn());
    }
    let native = native_cursor();
    let showing = native.is_some_and(|n| n.0);
    let before = OWN_POINTER.engaged();
    let drawn = OWN_POINTER.update(now_ms(), showing);
    // the mouse hook is placed whatever the native cursor shows: the pointer's moves come from raw motion always
    // (a held or clipped native cursor does not move, and its state cannot be trusted)
    ll_mouse_start();
    if OWN_POINTER.engaged() != before {
        let (flags, shape) = native.map_or((0, 0), |n| (n.1, n.2));
        crate::log(&format!(
            "input: native cursor still hidden after {} ms (flags={flags:#x} shape={shape:#x} guard_window={} asks={}); the studio draws its own pointer",
            cac_input_pure::hostside::OWN_POINTER_AFTER_MS,
            GUARD_HWND.load(Acquire) != 0,
            CURSOR_NUDGE.posted()
        ));
    }
    // A cursor that moves freely is the pointer and ours stays away (owner request 2026-12-23), but only while it shows:
    // it can be free and hidden at once (staxx 12-23, until alt-tab), and then ours is the only one to see.
    cac_input_pure::hostside::pointer_drawn(CURSOR_FREE.load(Relaxed), drawn)
}

/// UI thread, every studio frame: logs the cursor decision once per opening, so one tester log is conclusive.
pub fn report_cursor(pos: Option<(f32, f32)>, canvas: (f32, f32), target: Option<(u32, u32)>) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;
    if CURSOR_REPORTED.load(Relaxed) || !IN_FRONT.load(Relaxed) {
        return;
    }
    let now = now_ms();
    let t0 = CURSOR_REPORT_T0.load(Relaxed);
    if t0 == 0 {
        CURSOR_REPORT_T0.store(now.max(1), Relaxed);
        return;
    }
    // after the hidden-cursor wait, so the decision is the settled one
    if now.saturating_sub(t0) < cac_input_pure::hostside::OWN_POINTER_AFTER_MS + 300 {
        return;
    }
    CURSOR_REPORTED.store(true, Relaxed);
    let native = native_cursor();
    let hwnd = GUARD_HWND.load(Acquire);
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: documented call with a valid out pointer; a null window just fails.
    let ok = hwnd != 0 && unsafe { GetClientRect(hwnd as _, &mut rc) } != 0;
    let win = if ok { format!("{}x{}", rc.right - rc.left, rc.bottom - rc.top) } else { "unknown".into() };
    // whose procedure gets the window's messages first: one in front of ours can keep WM_SETCURSOR from us
    let front = {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, GWLP_WNDPROC};
        // SAFETY: a plain query; a null window just gives 0.
        let cur = unsafe { GetWindowLongPtrW(hwnd as _, GWLP_WNDPROC) } as usize;
        if cur == h_window_proc as WndProcFn as usize { "ours".to_string() } else { format!("{cur:#x} of {}", crate::render::dxgi_hook::owner_name(cur)) }
    };
    let source = match POINTER_SOURCE.load(Relaxed) {
        1 => "window raw input",
        2 => "low-level mouse hook",
        _ => "native cursor position",
    };
    crate::log(&format!(
        "input: cursor decision: native {} (flags={:#x} shape={:#x}), own pointer drawn={}, native-is-pointer={}, hidden-state engaged={}, source={source} (hook moves {}, raw moves {}), pointer {}, window {win}, canvas {}x{}, back buffer {}, window procedure {front}, WM_SETCURSOR seen {}",
        match native {
            Some((true, ..)) => "visible",
            Some(_) => "hidden",
            None => "unreadable",
        },
        native.map_or(0, |n| n.1),
        native.map_or(0, |n| n.2),
        cac_input_pure::hostside::pointer_drawn(CURSOR_FREE.load(Relaxed), OWN_POINTER.drawn()),
        CURSOR_FREE.load(Relaxed),
        OWN_POINTER.drawn(),
        LL_MOVES.load(Relaxed),
        RAW_MOVES.load(Relaxed),
        pos.map_or("none (inactive)".to_string(), |p| format!("at {:.0},{:.0}", p.0, p.1)),
        canvas.0,
        canvas.1,
        target.map_or("unknown".to_string(), |t| format!("{}x{}", t.0, t.1)),
        SETCURSOR_SEEN.load(Relaxed),
    ));
}

unsafe extern "system" fn h_show_cursor(show: i32) -> i32 {
    let Some(real) = real!(REAL_SHOWCURSOR, ShowCursorFn) else { return 0 };
    SEEN_SHOWCURSOR.fetch_add(1, Relaxed);
    // While the studio is open the mod owns cursor visibility (exposed as
    // the pointer, or hidden under the drawn one): swallow the game's
    // toggles so its capture state machine cannot re-hide or unbalance the
    // display counter our bumps are counted against. The return values
    // keep the engine's `while ShowCursor(0) >= 0 {}` capture loop and
    // `while ShowCursor(1) < 0 {}` release loop terminating at once.
    if ctx().is_some_and(|(focus, _)| focus.owner(now_ms()) == cac_render::Owner::Studio) {
        return if show == 0 { -1 } else { 0 };
    }
    unsafe { real(show) }
}

unsafe extern "system" fn h_set_cursor_pos(x: i32, y: i32) -> i32 {
    let Some(real) = real!(REAL_SETCURSORPOS, SetCursorPosFn) else { return 1 };
    let Some((focus, _)) = ctx() else { return unsafe { real(x, y) } };
    if focus.verdict(Call::SetCursorPos, now_ms()) == Verdict::Swallow {
        hide(H_SETPOS);
        return 1; // TRUE, the cursor did not move
    }
    unsafe { real(x, y) }
}

unsafe extern "system" fn h_clip_cursor(rect: *const RECT) -> i32 {
    let Some(real) = real!(REAL_CLIP, ClipFn) else { return 1 };
    let Some((focus, _)) = ctx() else { return unsafe { real(rect) } };
    let v = focus.verdict(Call::ClipCursor { clear: rect.is_null() }, now_ms());
    // what the game asked for is remembered either way, so `on_close` can give it back
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if rect.is_null() {
            CLIP_SET.store(0, Release);
        } else {
            // SAFETY: a non-null RECT pointer from the caller, valid for the call.
            let r = unsafe { std::ptr::read_unaligned(rect) };
            store_clip(&r);
        }
    }));
    if focus.owner(now_ms()) == cac_render::Owner::Studio {
        // While the studio is open the OS cursor stays confined to the game window (see
        // `confine_cursor`): applying the game's clip, or its ClipCursor(NULL), would lift the
        // confinement between UI frames and let the cursor escape onto another monitor in
        // borderless fullscreen (owner report 2026-12-23). The game's ask is remembered above
        // and given back by `on_close`.
        hide(H_CLIP);
        let _ = v;
        confine_cursor();
        return 1;
    }
    unsafe { real(rect) }
}

fn store_clip(r: &RECT) {
    CLIP[0].store(r.left, Relaxed);
    CLIP[1].store(r.top, Relaxed);
    CLIP[2].store(r.right, Relaxed);
    CLIP[3].store(r.bottom, Relaxed);
    CLIP_SET.store(1, Release);
}

/// Called by the worker right AFTER `focus.open` succeeded: remembers the clip the game has in force (if it
/// never told us) and confines the OS cursor to the game window; drops anything pending in the sink.
pub fn on_open() {
    crate::truekeys_compat::on_open();
    // run 38: another mod's import hook had cut ours out of the chain; put them back in front before the studio
    // relies on them (the game's GetAsyncKeyState mouse-button reads are what must read "up" now)
    let rechained = catch_unwind(AssertUnwindSafe(rechain)).unwrap_or_default();
    for line in &rechained {
        crate::log(&format!("input hooks: {line}"));
    }
    // Whoever is in front, not only TrueKeys: JF PC Native Controls (native_input.dll) answers WM_SETCURSOR with no
    // cursor while it holds the look and does not pass it on, so the Windows cursor never came back (staxx 12-23).
    let _ = catch_unwind(AssertUnwindSafe(refront_window_guard));
    let _ = catch_unwind(AssertUnwindSafe(guard_raw_target));
    if MOUSE_BLOCK.set(true) {
        crate::probe_live::emit_ext("mouse_block", &[("state", "on".into()), ("rechained", rechained.len().to_string())]);
    }
    HELD_AT_CLOSE.clear();
    RIGHT_DRAG.reset();
    IN_FRONT.store(true, Release);
    CURSOR_ENSURED.store(false, Release);
    CURSOR_NUDGE.reset();
    HIDE_CURSOR_NEXT_MS.store(0, Relaxed);
    SETCURSOR_SEEN.store(0, Relaxed);
    CURSOR_SAID.store(false, Relaxed);
    CURSOR_REPORTED.store(false, Relaxed);
    CURSOR_REPORT_T0.store(0, Relaxed);
    *EVIDENCE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    // CURSOR_FREE deliberately survives the opening: a setup proven free last time starts in
    // native-cursor mode at once, and the evidence above flips it back within a few moves if a
    // launcher is holding the cursor this time.
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, HTCLIENT, WM_MOUSEMOVE, WM_SETCURSOR};
        let hwnd = GUARD_HWND.load(Acquire);
        if hwnd != 0 {
            // Hide the native OS cursor immediately over the client area so only our overlay arrow shows.
            unsafe { PostMessageW(hwnd as _, WM_SETCURSOR, hwnd, ((WM_MOUSEMOVE << 16) | HTCLIENT) as isize) };
        }
    }
    if let Some((_, sink)) = ctx() {
        sink.clear();
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if CLIP_SET.load(Acquire) == 0 {
            let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            // SAFETY: a valid out pointer.
            if unsafe { GetClipCursor(&mut r) } != 0 && (r.right > r.left && r.bottom > r.top) {
                store_clip(&r);
            }
        }
    }));
    // Not unclipped outright: the OS cursor is confined to the game window instead, so it cannot
    // wander onto another monitor while the drawn pointer is clamped to the canvas. Re-asserted
    // every frame in `drain_into_pointer`; `on_close` restores the game's clip remembered above.
    confine_cursor();
}

/// Called by the worker right AFTER `focus.close`: re-applies once the last clip rect the game asked for, so
/// mouse look resumes cleanly. SetCursorPos needs nothing: the game's own recentring resumes by itself.
pub fn on_close() {
    // the game's clip restored below supersedes our confinement; it is no longer ours to lift
    CONFINED_SET.store(false, Release);
    crate::truekeys_compat::on_close();
    if MOUSE_BLOCK.set(false) {
        crate::probe_live::emit_ext("mouse_block", &[("state", "off".into())]);
    }
    RIGHT_DRAG.reset();
    ll_mouse_stop();
    // Let the game window restore its normal cursor shape immediately on close.
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, HTCLIENT, WM_MOUSEMOVE, WM_SETCURSOR};
        let hwnd = GUARD_HWND.load(Acquire);
        if hwnd != 0 {
            // SAFETY: a plain message with no pointers, to the game window our procedure is subclassed on.
            unsafe { PostMessageW(hwnd as _, WM_SETCURSOR, hwnd, ((WM_MOUSEMOVE << 16) | HTCLIENT) as isize) };
            if crate::truekeys_compat::detected() || FRONT_PREV_WNDPROC.load(Acquire) != 0 {
                // Wake TrueKeys's window thread immediately so it resyncs focus (if deferred) and re-pins the cursor.
                unsafe { PostMessageW(hwnd as _, crate::truekeys_compat_logic::WM_APP_SYNC_CURSOR, 0, 0) };
            }
        }
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if let Some(f) = real!(POLL_ASYNC, AsyncFn) {
            // SAFETY: a documented Win32 call with a plain integer argument.
            HELD_AT_CLOSE.capture(|vk| unsafe { f(vk) } < 0);
        }
    }));
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(real) = real!(REAL_CLIP, ClipFn) else { return };
        if CLIP_SET.load(Acquire) == 0 {
            // The game had no clip of its own: lift our confinement outright,
            // or it would outlive the studio into gameplay.
            // SAFETY: ClipCursor(NULL) removes the clip.
            unsafe { real(std::ptr::null()) };
            return;
        }
        let r = RECT { left: CLIP[0].load(Relaxed), top: CLIP[1].load(Relaxed), right: CLIP[2].load(Relaxed), bottom: CLIP[3].load(Relaxed) };
        // SAFETY: a valid RECT for the call.
        unsafe { real(&r) };
        // A capture pin (the engine's 1x1 centre lock) is restored with the
        // cursor wherever the studio left it: put it back inside the pin,
        // or the first mouse move teleports it there.
        if r.right - r.left <= 2 && r.bottom - r.top <= 2 {
            if let Some(set_pos) = real!(REAL_SETCURSORPOS, SetCursorPosFn) {
                // SAFETY: documented call with plain coordinates.
                unsafe { set_pos((r.left + r.right) / 2, (r.top + r.bottom) / 2) };
            }
        }
    }));
}

// ------------------------------------------------------------------ the game window's mouse messages

/// The game window we sit in front of, and the procedure that was there before us (the larp host's, which
/// itself chains to the title's). 0 = not installed.
static GUARD_HWND: AtomicUsize = AtomicUsize::new(0);
/// Mouse buttons (1 left, 2 right, 4 middle, 8 X buttons) whose window press was hidden from the game: their release is
/// hidden too, so a click that closes the studio (Wear, Just exit) never reaches the title.
static HIDDEN_DOWN: cac_input_pure::hostside::HiddenButtons = cac_input_pure::hostside::HiddenButtons::new();

/// The `HIDDEN_DOWN` bit of a window mouse press message (button down or double click); 0 for any other message.
fn press_bit(msg: u32) -> u32 {
    match msg {
        0x0201 | 0x0203 => 1,
        0x0204 | 0x0206 => 2,
        0x0207 | 0x0209 => 4,
        0x020B | 0x020D => 8,
        _ => 0,
    }
}

/// The `HIDDEN_DOWN` bit of a window mouse release message; 0 for any other message.
fn release_bit(msg: u32) -> u32 {
    match msg {
        0x0202 => 1,
        0x0205 => 2,
        0x0208 => 4,
        0x020C => 8,
        _ => 0,
    }
}
static PREV_WNDPROC: AtomicUsize = AtomicUsize::new(0);
/// A subclass procedure placed in front of `h_window_proc` after `guard_window` ran (e.g. TrueKeys's
/// `wheel_wndproc`), restored behind `h_window_proc` by `refront_window_guard()` on open.
static FRONT_PREV_WNDPROC: AtomicUsize = AtomicUsize::new(0);
/// True when a focus-gain message (`WM_SETFOCUS` / active `WM_ACTIVATE`) arrived while the studio was open
/// and was withheld from `FRONT_PREV_WNDPROC`, so it is replayed cleanly on close.
static DEFERRED_FOCUS_SYNC: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The window and message this thread is forwarding through `FRONT_PREV_WNDPROC`, whose own chain calls back into
    /// `h_window_proc` with it; that call goes straight to `PREV_WNDPROC`. Any other message sent meanwhile is a new one.
    static IN_WNDPROC: std::cell::Cell<Option<(usize, u32)>> = const { std::cell::Cell::new(None) };
    /// True during a synthetic `WM_SETFOCUS` replay to `FRONT_PREV_WNDPROC` so the chained call back to
    /// `h_window_proc` returns `0` without double-delivering `WM_SETFOCUS` to `PREV_WNDPROC`.
    static SWALLOW_REENTRY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

struct WndProcGuard(Option<(usize, u32)>);

impl WndProcGuard {
    fn enter(hwnd: *mut c_void, msg: u32) -> Self {
        let prev = IN_WNDPROC.try_with(|c| c.replace(Some((hwnd as usize, msg)))).unwrap_or(None);
        Self(prev)
    }
}

impl Drop for WndProcGuard {
    fn drop(&mut self) {
        let _ = IN_WNDPROC.try_with(|c| c.set(self.0));
    }
}

struct SwallowReentryGuard(bool);

impl SwallowReentryGuard {
    fn enter() -> Self {
        let prev = SWALLOW_REENTRY.try_with(|c| c.replace(true)).unwrap_or(false);
        Self(prev)
    }
}

impl Drop for SwallowReentryGuard {
    fn drop(&mut self) {
        let _ = SWALLOW_REENTRY.try_with(|c| c.set(self.0));
    }
}

type WndProcFn = unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize;

unsafe extern "system" fn h_window_proc(hwnd: *mut c_void, msg: u32, wp: usize, lp: isize) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, DefWindowProcW, GetForegroundWindow, SetWindowLongPtrW, GWLP_WNDPROC, WM_NCDESTROY,
    };
    let prev = PREV_WNDPROC.load(Acquire);
    if prev == 0 {
        // SAFETY: the system's default procedure, called as the system would.
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    if SWALLOW_REENTRY.try_with(std::cell::Cell::get).unwrap_or(false) {
        return 0;
    }
    if IN_WNDPROC.try_with(|c| crate::truekeys_compat_logic::take_reentry(c, hwnd as usize, msg)).unwrap_or(false) {
        // Inner re-entry from `FRONT_PREV_WNDPROC` chaining back to us: continue straight to `prev`.
        // SAFETY: `prev` is the procedure GetWindowLongPtrW returned for this window before we replaced it.
        return unsafe { CallWindowProcW(Some(std::mem::transmute::<usize, WndProcFn>(prev)), hwnd, msg, wp, lp) };
    }
    let front = FRONT_PREV_WNDPROC.load(Acquire);
    if msg == WM_NCDESTROY {
        // the window is going: put the previous procedure back before passing the message on
        let restore = if front != 0 { front } else { prev };
        // SAFETY: our own subclass of this window, undone on its last message.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, restore as isize) };
        GUARD_HWND.store(0, Release);
        FRONT_PREV_WNDPROC.store(0, Release);
        DEFERRED_FOCUS_SYNC.store(false, Release);
    } else if crate::truekeys_compat_logic::is_truekeys_sync_cursor_msg(msg) {
        let open = catch_unwind(AssertUnwindSafe(|| {
            ctx().is_some_and(|(focus, _)| focus.verdict(Call::RawInputMouse, now_ms()) != Verdict::Pass)
        }))
        .unwrap_or(false);
        if open {
            hide(H_OTHER);
            return 0;
        }
        if front != 0 && DEFERRED_FOCUS_SYNC.swap(false, AcqRel) && unsafe { GetForegroundWindow() } == hwnd {
            let _swallow = SwallowReentryGuard::enter();
            // SAFETY: replays WM_SETFOCUS only to `front` (e.g. TrueKeys) after focus returned while open.
            let _ = unsafe { CallWindowProcW(Some(std::mem::transmute::<usize, WndProcFn>(front)), hwnd, 0x0007, 0, 0) };
        }
    } else if msg == WM_INPUT {
        // the larp host turns its camera from WM_INPUT in this very procedure (its own GetRawInputData, which no
        // import hook sees): while the studio is open the item is read here first and routed (`RightDrag`)
        let pass = catch_unwind(AssertUnwindSafe(|| route_window_raw(lp))).unwrap_or(true);
        if !pass {
            hide(H_OTHER);
            // handled: the system frees the raw input item in DefWindowProc
            // SAFETY: the system's default procedure, called as the system would.
            return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
        }
    } else if msg == 0x0020 && (lp & 0xFFFF) as u32 == 1 {
        // WM_SETCURSOR over the client area: while the studio is open, Villain Wear always draws its own overlay
        // pointer on Windows, so clear the OS cursor with SetCursor(NULL) to avoid showing two arrows (never touches
        // the ShowCursor display counter, and restores cleanly when closed or outside the client area).
        let open = catch_unwind(AssertUnwindSafe(|| {
            ctx().is_some_and(|(focus, _)| focus.verdict(Call::RawInputMouse, now_ms()) != Verdict::Pass)
        }))
        .unwrap_or(false);
        if open {
            use windows_sys::Win32::UI::WindowsAndMessaging::SetCursor;
            SETCURSOR_SEEN.fetch_add(1, Relaxed);
            if CURSOR_FREE.load(Relaxed) {
                // The native cursor is the studio pointer. Undo the engine's
                // capture hide on this thread, where its display counter
                // lives, and give the cursor the stock arrow shape. Bumps
                // are counted and given back when the studio closes.
                if !native_cursor().is_some_and(|n| n.0) {
                    use windows_sys::Win32::UI::WindowsAndMessaging::ShowCursor;
                    let show_fn: ShowCursorFn = real!(REAL_SHOWCURSOR, ShowCursorFn).unwrap_or(ShowCursor);
                    for _ in 0..32 {
                        // SAFETY: documented call; returns the previous display counter.
                        let prev = unsafe { show_fn(1) };
                        CURSOR_SHOW_BUMPS.fetch_add(1, Relaxed);
                        if prev >= 0 {
                            break;
                        }
                    }
                }
                // SAFETY: a stock cursor handle from LoadCursorW.
                unsafe { SetCursor(arrow_cursor() as _) };
            } else {
                // SAFETY: NULL hides the cursor over this client area without altering ShowCursor count.
                unsafe { SetCursor(std::ptr::null_mut()) };
            }
            return 1;
        } else {
            CURSOR_ENSURED.store(false, Release);
            let bumps = CURSOR_SHOW_BUMPS.swap(0, std::sync::atomic::Ordering::AcqRel);
            if bumps > 0 {
                use windows_sys::Win32::UI::WindowsAndMessaging::ShowCursor;
                let show_fn: ShowCursorFn = real!(REAL_SHOWCURSOR, ShowCursorFn).unwrap_or(ShowCursor);
                for _ in 0..bumps.min(32) {
                    unsafe { show_fn(0) };
                }
            }
        }
    } else if cac_input_pure::window_key_hidden(msg, wp) {
        let hidden = catch_unwind(AssertUnwindSafe(|| {
            ctx().is_some_and(|(focus, _)| focus.verdict(Call::RawInputMouse, now_ms()) != Verdict::Pass)
        }))
        .unwrap_or(false);
        if hidden {
            hide(H_OTHER);
            if msg == 0x0100 && wp == 0x08 {
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    if let Some((_, sink)) = ctx() {
                        sink.feed_wm_backspace();
                    }
                }));
            }
            if msg == 0x0102 {
                // WM_CHAR: the studio's typed text (owner 2026-12-10: the model search took no letters)
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    if let Some((_, sink)) = ctx() {
                        sink.feed_wm_char(wp as u32);
                    }
                }));
            }
            return 0;
        }
    } else if release_bit(msg) != 0 {
        // WM_L/R/MBUTTONUP: while the studio is open the left one is also the studio's release when raw input carries no
        // buttons (`left_button_message`). A release whose press we hid is hidden too (live r18e 07:25: a menu click
        // and the call it answered); a release of a press the game saw (made before the menu opened) still reaches it
        let bit = release_bit(msg);
        let open = catch_unwind(AssertUnwindSafe(|| {
            let Some((focus, sink)) = ctx() else { return false };
            let open = focus.verdict(Call::RawInputMouse, now_ms()) != Verdict::Pass;
            if open && msg == 0x0202 {
                sink.left_button_message(msg);
            }
            open
        }))
        .unwrap_or(false);
        let _ = open;
        if HIDDEN_DOWN.release(bit) {
            hide(H_OTHER);
            return 0;
        }
    } else if cac_input_pure::window_message_hidden(msg) {
        // a panic must not unwind into the system's message dispatch: on one, the message passes
        let hidden = catch_unwind(AssertUnwindSafe(|| {
            ctx().is_some_and(|(focus, _)| focus.verdict(Call::RawInputMouse, now_ms()) != Verdict::Pass)
        }))
        .unwrap_or(false);
        if hidden {
            hide(H_OTHER);
            if msg == 0x020A {
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    if let Some((_, sink)) = ctx() {
                        sink.wheel_message(i32::from((wp >> 16) as u16 as i16), now_ms());
                    }
                }));
            }
            // the release of this press is hidden too (the WM_*BUTTONUP branch above)
            HIDDEN_DOWN.hide(press_bit(msg));
            if msg == 0x0201 || msg == 0x0203 {
                // the studio's left press when raw input carries no buttons (Wine; owner run 12: clicks dead)
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    if let Some((_, sink)) = ctx() {
                        sink.left_button_message(msg);
                    }
                }));
            }
            // handled: 0 for button and wheel messages, TRUE for the X buttons (as documented)
            return if msg == 0x020B || msg == 0x020D { 1 } else { 0 };
        }
    }
    let tk = crate::truekeys_compat::detected();
    let open = (front != 0 || tk)
        && catch_unwind(AssertUnwindSafe(|| {
            ctx().is_some_and(|(focus, _)| focus.verdict(Call::RawInputMouse, now_ms()) != Verdict::Pass)
        }))
        .unwrap_or(false);
    if open && tk {
        if front != 0 && crate::truekeys_compat_logic::is_focus_gain_msg(msg, wp) {
            DEFERRED_FOCUS_SYNC.store(true, Release);
        }
        // Fallback if TrueKeys subclassed `hwnd` before `guard_window` ran (`prev` is `wheel_wndproc`):
        // swallow WM_MOUSEMOVE while open so `confine::after` does not re-pin on every move.
        if front == 0 && msg == 0x0200 {
            hide(H_OTHER);
            return 0;
        }
    }
    if front != 0 && crate::truekeys_compat_logic::should_forward_to_front_wndproc(open, tk, msg, wp) {
        let _guard = WndProcGuard::enter(hwnd, msg);
        // SAFETY: `front` is the procedure that subclassed `hwnd` after us; `IN_WNDPROC` prevents recursion.
        return unsafe { CallWindowProcW(Some(std::mem::transmute::<usize, WndProcFn>(front)), hwnd, msg, wp, lp) };
    }
    // SAFETY: `prev` is the procedure GetWindowLongPtrW returned for this window before we replaced it.
    unsafe { CallWindowProcW(Some(std::mem::transmute::<usize, WndProcFn>(prev)), hwnd, msg, wp, lp) }
}

/// If another mod (TrueKeys's `wheel_wndproc`, JF PC Native Controls) subclassed the game window after `guard_window`,
/// puts `h_window_proc` back in front and records the displaced procedure in `FRONT_PREV_WNDPROC`
/// (leaving `PREV_WNDPROC` untouched because the displaced procedure already chains to `h_window_proc`).
fn refront_window_guard() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, SetWindowLongPtrW, GWLP_WNDPROC};
    let hwnd = GUARD_HWND.load(Acquire);
    if hwnd == 0 || PREV_WNDPROC.load(Acquire) == 0 {
        return;
    }
    let ours = h_window_proc as WndProcFn as usize;
    // SAFETY: a window of this process previously guarded by `guard_window`.
    let cur = unsafe { GetWindowLongPtrW(hwnd as *mut c_void, GWLP_WNDPROC) } as usize;
    if cur == 0 || cur == ours {
        return;
    }
    let existing = FRONT_PREV_WNDPROC.load(Acquire);
    if existing != 0 && cur != existing {
        return;
    }
    FRONT_PREV_WNDPROC.store(cur, Release);
    // SAFETY: puts our existing subclass back at the head of the WndProc chain.
    let was = unsafe { SetWindowLongPtrW(hwnd as *mut c_void, GWLP_WNDPROC, ours as isize) } as usize;
    if was == 0 {
        FRONT_PREV_WNDPROC.store(existing, Release);
        return;
    }
    if was != cur && was != ours {
        FRONT_PREV_WNDPROC.store(was, Release);
    }
    crate::log(&format!(
        "window guard: {hwnd:#x} put back in front of {was:#x} (chained behind ours -> {:#x})",
        PREV_WNDPROC.load(Acquire)
    ));
}

const WM_INPUT: u32 = 0x00FF;

/// Right-button drags of the window's raw mouse input (see `cac_input_pure::RightDrag`).
static RIGHT_DRAG: cac_input_pure::RightDrag = cac_input_pure::RightDrag::new();

/// Reads the WM_INPUT item `lp` while the studio is open and feeds the studio's sink; true = the game gets the
/// message too (the studio is closed, the item is not a mouse item, or a right drag turns the camera).
fn route_window_raw(lp: isize) -> bool {
    use windows_sys::Win32::UI::Input::{GetRawInputData, HRAWINPUT, RID_INPUT};
    let Some((focus, sink)) = ctx() else { return true };
    let now = now_ms();
    if focus.verdict(Call::RawInputMouse, now) == Verdict::Pass {
        RIGHT_DRAG.reset();
        return true;
    }
    // RAWINPUT with a RAWMOUSE is 48 bytes on x64; 8-byte aligned for the pointers in its header
    let mut buf = [0u64; 16];
    let mut size = std::mem::size_of_val(&buf) as u32;
    // SAFETY: a documented call with a valid out buffer of `size` bytes; our own import, not the hooked one.
    let r = unsafe { GetRawInputData(lp as HRAWINPUT, RID_INPUT, buf.as_mut_ptr().cast(), &mut size, raw::HEADER as u32) };
    if r == u32::MAX || (r as usize) < raw::HEADER {
        return true;
    }
    // SAFETY: the OS wrote `r` bytes (at most the buffer's 128) into `buf`.
    let b = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), (r as usize).min(128)) };
    let Some(ev) = raw::parse(b) else { return true };
    // keyboard items: the studio's; the game gets only releases (WASD walked the character behind the menu)
    if let raw::RawEvent::Key { down, .. } = ev {
        sink.feed_raw(ev, now);
        return !down;
    }
    if let raw::RawEvent::Mouse { dx, dy, absolute: false, .. } = ev {
        if dx != 0 || dy != 0 {
            RAW_MOVES.fetch_add(1, Relaxed);
        }
    }
    // TrueKeys turns its own camera from this input
    if crate::truekeys_compat::detected() {
        sink.feed_raw(ev, now);
        return false;
    }
    let (feed, pass) = RIGHT_DRAG.route(ev);
    if let Some(f) = feed {
        sink.feed_raw(f, now);
    }
    pass
}

/// Puts `h_window_proc` in front of the game window's procedure, once (called when the swapchain for
/// `hwnd` is created). Only with the input hooks installed (canvas mode); otherwise the window is untouched.
/// Returns a line for the log, or None when nothing was to be done.
pub fn guard_window(hwnd: usize) -> Option<String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, SetWindowLongPtrW, GWLP_WNDPROC};
    if hwnd == 0 || ctx().is_none() || GUARD_HWND.load(Acquire) == hwnd {
        return None;
    }
    if GUARD_HWND.compare_exchange(0, hwnd, AcqRel, Acquire).is_err() {
        return Some(format!("window guard: already on another window, {hwnd:#x} left alone"));
    }
    let ours = h_window_proc as WndProcFn as usize;
    // SAFETY: a window of this process; the previous procedure is stored before ours can run.
    let prev = unsafe { GetWindowLongPtrW(hwnd as *mut c_void, GWLP_WNDPROC) } as usize;
    if prev == 0 || prev == ours {
        GUARD_HWND.store(0, Release);
        return Some(format!("window guard: {hwnd:#x} procedure {prev:#x}, not installed"));
    }
    PREV_WNDPROC.store(prev, Release);
    // SAFETY: as above.
    let was = unsafe { SetWindowLongPtrW(hwnd as *mut c_void, GWLP_WNDPROC, ours as isize) } as usize;
    if was == 0 {
        // the call failed and ours is not in place
        GUARD_HWND.store(0, Release);
        return Some(format!("window guard: SetWindowLongPtrW on {hwnd:#x} failed, not installed"));
    }
    if was != prev {
        // someone changed it between our read and write: chain to what was really there
        PREV_WNDPROC.store(was, Release);
    }
    Some(format!("window guard: {hwnd:#x} procedure in front of {was:#x} (mouse presses and wheel hidden while the studio is open)"))
}

/// Windows that the process's raw mouse input is registered to when not the game window (VODKA and
/// TrueKeys's `TruekeysRawMouseInput` message window may each register their own target), paired with
/// the procedure ours sits in front of. Up to 4 independent targets are tracked.
const MAX_RAW_TARGETS: usize = 4;
static RAW_TARGETS: [(AtomicUsize, AtomicUsize); MAX_RAW_TARGETS] =
    [const { (AtomicUsize::new(0), AtomicUsize::new(0)) }; MAX_RAW_TARGETS];
/// The last registration logged (target + flags + 1), so each one is said once.
static RAW_TARGET_SAID: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn h_raw_target_proc(hwnd: *mut c_void, msg: u32, wp: usize, lp: isize) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::{CallWindowProcW, DefWindowProcW, SetWindowLongPtrW, GWLP_WNDPROC, WM_NCDESTROY};
    let target = hwnd as usize;
    let slot = RAW_TARGETS.iter().find(|(h, _)| h.load(Acquire) == target);
    let prev = slot.map_or(0, |(_, p)| p.load(Acquire));
    if prev == 0 {
        // SAFETY: the system's default procedure, called as the system would.
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    if msg == WM_NCDESTROY {
        // SAFETY: our own subclass of this window, undone on its last message.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, prev as isize) };
        if let Some((h, p)) = slot {
            h.store(0, Release);
            p.store(0, Release);
        }
    } else if msg == WM_INPUT {
        // the same routing as the game window's: the studio's while it is open, the host's otherwise
        let pass = catch_unwind(AssertUnwindSafe(|| route_window_raw(lp))).unwrap_or(true);
        if !pass {
            hide(H_OTHER);
            // SAFETY: the system's default procedure, called as the system would (it frees the raw input item).
            return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
        }
    }
    // SAFETY: `prev` is the procedure this window had before ours.
    unsafe { CallWindowProcW(Some(std::mem::transmute::<usize, WndProcFn>(prev)), hwnd, msg, wp, lp) }
}

/// When the studio opens: finds the window the raw mouse is registered to and, if it is another window of this
/// process, puts `h_raw_target_proc` in front of it (once per window, up to `MAX_RAW_TARGETS`). Logs each
/// registration found once.
fn guard_raw_target() {
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::Input::{GetRegisteredRawInputDevices, RAWINPUTDEVICE};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, GetWindowThreadProcessId, SetWindowLongPtrW, GWLP_WNDPROC};
    let say = |key: usize, line: String| {
        if RAW_TARGET_SAID.swap(key, Relaxed) != key {
            crate::log(&line);
        }
    };
    // SAFETY: zeroed RAWINPUTDEVICE entries are valid out buffers.
    let mut devs: [RAWINPUTDEVICE; 16] = unsafe { std::mem::zeroed() };
    let mut n = devs.len() as u32;
    // SAFETY: a documented query with a buffer of `n` entries of the stated size.
    let got = unsafe { GetRegisteredRawInputDevices(devs.as_mut_ptr(), &mut n, std::mem::size_of::<RAWINPUTDEVICE>() as u32) };
    if got == u32::MAX {
        say(1, format!("raw mouse: registrations unreadable ({n} registered)"));
        return;
    }
    let Some(m) = devs[..(got as usize).min(devs.len())].iter().find(|d| d.usUsagePage == 1 && d.usUsage == 2) else {
        say(2, "raw mouse: none registered in this process".into());
        return;
    };
    let (t, flags) = (m.hwndTarget as usize, m.dwFlags);
    let game = GUARD_HWND.load(Acquire);
    let key = t.wrapping_add(flags as usize).wrapping_add(3);
    if t == 0 || t == game {
        say(key, format!("raw mouse: registered to {} (flags {flags:#x})", if t == 0 { "the focus window" } else { "the game window" }));
        return;
    }
    if RAW_TARGETS.iter().any(|(h, _)| h.load(Acquire) == t) {
        return;
    }
    let mut pid = 0u32;
    // SAFETY: plain queries on a window handle.
    unsafe { GetWindowThreadProcessId(t as _, &mut pid) };
    if pid != unsafe { GetCurrentProcessId() } {
        say(key, format!("raw mouse: registered to {t:#x} of another process (flags {flags:#x}), left alone"));
        return;
    }
    let ours = h_raw_target_proc as WndProcFn as usize;
    // SAFETY: a window of this process; the previous procedure is stored before ours can run.
    let prev = unsafe { GetWindowLongPtrW(t as _, GWLP_WNDPROC) } as usize;
    if prev == 0 || prev == ours {
        say(key, format!("raw mouse: registered to {t:#x} (flags {flags:#x}), procedure {prev:#x}, not guarded"));
        return;
    }
    let Some((slot_h, slot_p)) = RAW_TARGETS.iter().find(|(h, _)| h.load(Acquire) == 0) else {
        say(key, format!("raw mouse: registered to {t:#x} (flags {flags:#x}), all {MAX_RAW_TARGETS} raw-target slots full"));
        return;
    };
    slot_p.store(prev, Release);
    if slot_h.compare_exchange(0, t, AcqRel, Acquire).is_err() {
        return;
    }
    // SAFETY: as above; `(t, prev)` is visible before `h_raw_target_proc` can be called.
    let was = unsafe { SetWindowLongPtrW(t as _, GWLP_WNDPROC, ours as isize) } as usize;
    if was == 0 {
        slot_h.store(0, Release);
        slot_p.store(0, Release);
        say(key, format!("raw mouse: registered to {t:#x} (flags {flags:#x}), SetWindowLongPtrW failed"));
        return;
    }
    if was != prev && was != ours {
        slot_p.store(was, Release);
    }
    say(key, format!("raw mouse: registered to its own window {t:#x} (flags {flags:#x}, game window {game:#x}); its raw input is routed while the studio is open"));
}

// ------------------------------------------------------------------ installation

/// Reads the slot's current value into `store` (so the hook can never run with an empty "real"), patches it,
/// and reports. A missing import is skipped, not an error.
fn hook(base: usize, dll: &str, name: &str, ours: usize, store: &AtomicUsize, report: &mut Vec<String>) {
    let Some(slot) = crate::iat::import_slot(base, dll, name) else {
        report.push(format!("{dll}!{name}: not imported, skipped"));
        return;
    };
    // SAFETY: `slot` is inside the exe's own import table.
    let before = unsafe { std::ptr::read_volatile(slot as *const usize) };
    if before == 0 || before == ours {
        report.push(format!("{dll}!{name}: slot empty or already ours, skipped"));
        return;
    }
    store.store(before, Release);
    match crate::iat::patch(base, dll, name, ours) {
        Some(old) => {
            store.store(old, Release);
            report.push(format!("{dll}!{name}: hooked, chained to {old:#x}"));
        }
        None => report.push(format!("{dll}!{name}: patch refused")),
    }
}

/// Installs every hook. Called once by the worker thread, never from DllMain. Returns the report for the log.
/// The caller must stamp `Focus::open/heartbeat` with `now_ms()` from this module.
pub fn install(focus: &'static Focus, sink: &'static InputSink) -> Result<String, String> {
    let base = crate::iat::host_base();
    if base == 0 {
        return Err("no host module".into());
    }
    if FOCUS.set(focus).is_err() || SINK.set(sink).is_err() {
        return Err("input hooks already installed".into());
    }
    let _ = CLOCK.set(Instant::now());
    let mut rep = Vec::new();

    // A GetAsyncKeyState to poll the open key with, even if the game does not import it.
    // SAFETY: documented calls with static NUL-terminated names.
    unsafe {
        let user32 = GetModuleHandleW(wide(b"user32.dll\0").as_ptr());
        if !user32.is_null() {
            if let Some(f) = GetProcAddress(user32, b"GetAsyncKeyState\0".as_ptr()) {
                POLL_ASYNC.store(f as usize, Release);
            }
        }
        rep.push(format!("SDL3.dll loaded at install: {}", !GetModuleHandleW(SDL3_W.as_ptr()).is_null()));
    }

    let u = "user32.dll";
    hook(base, u, "GetAsyncKeyState", h_async_key_state as AsyncFn as usize, &REAL_ASYNC, &mut rep);
    hook(base, u, "GetKeyState", h_key_state as AsyncFn as usize, &REAL_KEYSTATE, &mut rep);
    hook(base, u, "GetKeyboardState", h_keyboard_state as KbStateFn as usize, &REAL_KBSTATE, &mut rep);
    hook(base, u, "GetRawInputData", h_raw_input_data as RawDataFn as usize, &REAL_RAW_DATA, &mut rep);
    hook(base, u, "GetRawInputBuffer", h_raw_input_buffer as RawBufferFn as usize, &REAL_RAW_BUFFER, &mut rep);
    hook(base, u, "GetCursorPos", h_get_cursor_pos as GetCursorPosFn as usize, &REAL_GETCURSORPOS, &mut rep);
    hook(base, u, "SetCursorPos", h_set_cursor_pos as SetCursorPosFn as usize, &REAL_SETCURSORPOS, &mut rep);
    hook(base, u, "ClipCursor", h_clip_cursor as ClipFn as usize, &REAL_CLIP, &mut rep);
    hook(base, u, "ShowCursor", h_show_cursor as ShowCursorFn as usize, &REAL_SHOWCURSOR, &mut rep);
    hook(base, "xinput1_4.dll", "XInputGetState", h_xinput_get_state as XInputFn as usize, &REAL_XINPUT, &mut rep);
    hook(base, "kernel32.dll", "GetProcAddress", h_get_proc_address as GpaFn as usize, &REAL_GPA, &mut rep);
    FIRST_ASYNC.store(REAL_ASYNC.load(Acquire), Release);
    FIRST_RAW_DATA.store(REAL_RAW_DATA.load(Acquire), Release);
    FIRST_XINPUT.store(REAL_XINPUT.load(Acquire), Release);
    Ok(rep.join("\n"))
}

/// The hooks another import hook can cut out (run 38: protagonist-swap.dll patched these three slots with what it read
/// before ours was written). Returns a line per slot put back in front; empty when every slot still points at us.
pub fn rechain() -> Vec<String> {
    let base = crate::iat::host_base();
    let mut out = Vec::new();
    if base == 0 || FOCUS.get().is_none() {
        return out;
    }
    let slots: [(&str, &str, usize, &AtomicUsize); 3] = [
        ("user32.dll", "GetAsyncKeyState", h_async_key_state as AsyncFn as usize, &REAL_ASYNC),
        ("user32.dll", "GetRawInputData", h_raw_input_data as RawDataFn as usize, &REAL_RAW_DATA),
        ("xinput1_4.dll", "XInputGetState", h_xinput_get_state as XInputFn as usize, &REAL_XINPUT),
    ];
    for (dll, name, ours, real) in slots {
        // only a slot we hooked at install (a missing import stays skipped)
        if real.load(Acquire) == 0 {
            continue;
        }
        let Some(slot) = crate::iat::import_slot(base, dll, name) else { continue };
        // SAFETY: `slot` is inside the exe's own import table.
        let cur = unsafe { std::ptr::read_volatile(slot as *const usize) };
        let Some(target) = cac_input_pure::rechain_target(cur, ours) else { continue };
        // the chain is set before the slot points at us, so the hook never runs with a stale one
        let was = real.swap(target, AcqRel);
        match crate::iat::patch(base, dll, name, ours) {
            Some(old) => {
                real.store(old, Release);
                out.push(format!("{dll}!{name}: slot held {old:#x} (our chain was {was:#x}), we are in front again, chained to it"));
            }
            None => {
                real.store(was, Release);
                out.push(format!("{dll}!{name}: slot held {cur:#x}, re-patch refused, left as it was"));
            }
        }
    }
    out
}

/// One line of counters for the worker's periodic log.
pub fn stats_line() -> String {
    let h = |i: usize| HIDDEN[i].load(Relaxed);
    format!(
        "input: hidden_calls async={} keystate={} raw={} xinput={} sdl={} clip={} setpos={} other={}; seen getcursorpos={} showcursor={} setcursor_open={} cursor_asks={}; dropped={}",
        h(H_ASYNC),
        h(H_KEYSTATE),
        h(H_RAW),
        h(H_XINPUT),
        h(H_SDL),
        h(H_CLIP),
        h(H_SETPOS),
        h(H_OTHER),
        SEEN_GETCURSORPOS.load(Relaxed),
        SEEN_SHOWCURSOR.load(Relaxed),
        SETCURSOR_SEEN.load(Relaxed),
        CURSOR_NUDGE.posted(),
        SINK.get().map_or(0, |s| s.dropped())
    )
}

// ------------------------------------------------------------------ UI side

/// Drains the sink into the studio's pointer (call once per UI frame while open). Keys are read by the UI
/// itself with `sink.pop_key()`.
/// The system cursor in the guarded game window: (x, y) in client pixels and the client size;
/// None without a window or a reading. The position may sit outside the client area.
fn cursor_client() -> Option<(i32, i32, i32, i32)> {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetCursorPos};
    let hwnd = GUARD_HWND.load(Acquire);
    if hwnd == 0 {
        return None;
    }
    let mut pt = POINT { x: 0, y: 0 };
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: documented calls with valid out pointers and the game's own window handle.
    let ok = unsafe { GetCursorPos(&mut pt) != 0 && ScreenToClient(hwnd as _, &mut pt) != 0 && GetClientRect(hwnd as _, &mut rc) != 0 };
    let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
    (ok && w > 0 && h > 0).then_some((pt.x, pt.y, w, h))
}

/// Returns whether the title's window is in front; while it is not, nothing is taken and held keys are to be dropped.
pub fn drain_into_pointer(sink: &InputSink, p: &mut cac_render::cursor::Pointer) -> bool {
    use cac_input_pure::{BTN_LEFT, BTN_MIDDLE, BTN_RIGHT};
    use cac_render::cursor::Button;
    if !follow_front(sink, p) {
        return false;
    }
    let d = sink.drain();
    sync_native_cursor();
    // the system cursor's place in the game window when it can be read; summed deltas only as the fallback. While the
    // native cursor stays hidden its place is held (staxx 12-19 with our own pointer: it "barely wiggles"), so the
    // window's raw mouse moves our pointer once any have come in
    if d.dx != 0 || d.dy != 0 {
        RAW_MOTION_SEEN.store(true, Relaxed);
    }
    // the mouse hook's moves when it has seen any (staxx 12-19: window raw input barely arrives), else the window's
    let (lx, ly) = (LL_DX.swap(0, Relaxed), LL_DY.swap(0, Relaxed));
    let by_hook = match LL_CHOICE.load(Relaxed) {
        BY_HOOK => true,
        BY_RAW => false,
        _ => {
            let (l, r) = (LL_MOVES.load(Relaxed), RAW_MOVES.load(Relaxed));
            if l >= LL_CHOOSE_AFTER {
                let hook = r.saturating_mul(2) < l;
                LL_CHOICE.store(if hook { BY_HOOK } else { BY_RAW }, Relaxed);
                crate::log(&format!(
                    "input: the pointer moves by {} ({l} moves through the mouse hook, {r} through window raw input)",
                    if hook { "the mouse hook" } else { "window raw input; the mouse hook comes off" }
                ));
                if !hook {
                    ll_mouse_stop();
                }
                hook
            } else {
                LL_SEEN.load(Relaxed)
            }
        }
    };
    let (mx, my) = if by_hook { (lx, ly) } else { (d.dx, d.dy) };
    let by_raw = by_hook || RAW_MOTION_SEEN.load(Relaxed);
    // the OS cursor stays inside the game window while the studio is open, whoever lifted the clip
    confine_cursor();
    let abs = cursor_client();
    let verdict = abs.and_then(|(x, y, w, h)| {
        let mut e = EVIDENCE.lock().unwrap_or_else(|e| e.into_inner());
        e.get_or_insert_default().step(now_ms(), (mx, my), (x, y), (w, h))
    });
    if let Some(free) = verdict {
        if CURSOR_FREE.swap(free, Relaxed) != free {
            HIDE_CURSOR_NEXT_MS.store(0, Relaxed);
            crate::log(if free { "input: the Windows cursor moves freely; it is the pointer" } else { "input: something holds the Windows cursor; the drawn pointer takes over" });
        }
    }
    // Free OS cursor: place the drawn pointer from its absolute position, so the two line up by
    // construction (summed deltas drifted apart from it, and past the canvas edge the OS cursor
    // kept travelling onto another monitor). Held OS cursor: deltas drive, as before. Before any
    // raw motion the absolute place stands either way, as before.
    match abs {
        Some((x, y, w, h)) if CURSOR_FREE.load(Relaxed) || !by_raw => {
            POINTER_SOURCE.store(0, Relaxed);
            p.place(x as f32 / w as f32, y as f32 / h as f32)
        }
        _ => {
            POINTER_SOURCE.store(if by_hook { 2 } else { 1 }, Relaxed);
            p.motion(mx, my)
        }
    }
    for (bit, b) in [(BTN_LEFT, Button::Left), (BTN_RIGHT, Button::Right), (BTN_MIDDLE, Button::Middle)] {
        if d.down & bit != 0 {
            p.button(b, true);
        }
        if d.up & bit != 0 {
            p.button(b, false);
        }
    }
    // a button the real state says is up is up, even if its release event was dropped (a stuck drag otherwise)
    let held = sink.buttons_held();
    for (bit, b) in [(BTN_LEFT, Button::Left), (BTN_RIGHT, Button::Right), (BTN_MIDDLE, Button::Middle)] {
        if held & bit == 0 {
            p.button(b, false);
        }
    }
    if d.wheel != 0 {
        // a turn away from the user (positive) scrolls the list up (owner 2026-12-10: it went the wrong way)
        p.wheel(cac_input_pure::hostside::menu_wheel_from_raw(d.wheel));
    }
    while let Some(c) = sink.pop_char() {
        p.typed(c);
    }
    true
}

pub fn studio_open() -> bool {
    FOCUS.get().is_some_and(|f| f.owner(now_ms()) == cac_render::Owner::Studio)
}

#[cfg(test)]
mod button_bit_tests {
    use super::{press_bit, release_bit};

    #[test]
    fn every_hidden_press_has_a_release_with_the_same_bit() {
        for (down, dbl, up) in [(0x0201, 0x0203, 0x0202), (0x0204, 0x0206, 0x0205), (0x0207, 0x0209, 0x0208), (0x020B, 0x020D, 0x020C)] {
            assert_ne!(press_bit(down), 0);
            assert_eq!(press_bit(down), press_bit(dbl));
            assert_eq!(press_bit(down), release_bit(up));
        }
    }

    #[test]
    fn other_messages_have_no_bit() {
        for m in [0x0200, 0x020A, 0x020E, 0x0100, 0] {
            assert_eq!((press_bit(m), release_bit(m)), (0, 0));
        }
    }
}

/// Shift as the sink saw it (PengVIn asks the host's key state).
pub fn shift_held(sink: &InputSink) -> bool {
    sink.shift()
}

/// Title input is blocked by the hooked imports themselves while the studio owns focus; nothing to renew per frame.
pub fn block_title_if_open() {}

/// The pointer diagnostic line of the PengVIn input path; the Windows hooks have none.
pub fn pointer_debug() -> String {
    String::new()
}

/// The pointer for the animation wheel's own mouse tracking: the Windows sink already gives deltas.
pub fn pointer_pos() -> Option<(f32, f32)> {
    None
}

/// The mouse buttons held, for the wheel's edge tracking: the Windows sink already gives presses.
pub fn mouse_buttons() -> u8 {
    0
}

/// The wheel's mouse input since the last call: (dx, dy, left press, right press, wheel).
pub fn poll_wheel_mouse(_prev_pos: &mut Option<(f32, f32)>, _prev_buttons: &mut u8, sink: &InputSink) -> (i32, i32, bool, bool, i32) {
    // no host pointer data here: the sink's drain already holds deltas, presses and wheel
    cac_input_pure::hostside::wheel_mouse_sample(&mut None, &mut 0, None, 0, 0, &sink.drain())
}
