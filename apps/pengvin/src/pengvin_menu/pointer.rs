//! The title's side of the mouse on its menus and its map ([`pengvin_hle::menu_pointer`]): the row under
//! the pointer is selected, the map's cursor follows the pointer, a drag moves the map and the wheel
//! zooms about the pointer. The bindings then act on what is selected, as they do for the arrow keys.
//!
//! The title's functions, their offsets and its menus' layout are from VODKA's `mouselook.rs`, itself
//! from Darner (GPL-3.0-or-later). Every function is compared with its expected first bytes before it is
//! used; one that differs leaves that part out.

use super::hook::hook_inline_n;
use pengvin_hle::menu_pointer as pointer;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const MAP_MGR: usize = 0x074f_c260;
const MAP_HANDLER_VTABLE: usize = 0x061b_ae50;
const MAP_UPDATE: Known = Known(0x0232_2ea0, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54]);
const MAP_BIND: Known = Known(0x0232_3df0, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x40]);
const MAP_UNBIND: Known = Known(0x0232_2a20, &[0x56, 0x48, 0x83, 0xec, 0x20]);
const MAP_DROP: Known = Known(0x0232_2dc0, &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28]);
/// `call MAP_CAM`, in the map's update.
const MAP_CAM_CALL: usize = 0x0232_2ec3;
const MAP_CAM: usize = 0x0232_4020;
/// `call SET_CURSOR`, where the map puts its cursor back in the middle.
const CENTER_CALL: usize = 0x0232_3392;
const SET_CURSOR: Known = Known(0x0232_46d0, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x50, 0xc5]);
const ADD_PAN: Known = Known(0x022d_aac0, &[0x56, 0x48, 0x83, 0xec, 0x60]);
const ZOOM_AT: Known = Known(0x022d_af20, &[0x48, 0x83, 0xec, 0x28, 0x48, 0x83, 0xb9, 0xc0, 0x01, 0x00, 0x00, 0x00]);
const TO_WORLD: Known = Known(0x022d_a8c0, &[0x56, 0x48, 0x83, 0xec, 0x30, 0x48, 0x89, 0xce]);
const SET_INTERIOR: Known = Known(0x022d_a980, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48]);
const PANNED: Known = Known(0x022c_9be0, &[0x56, 0x48, 0x83, 0xec, 0x40, 0xc4, 0xe2, 0x79]);
const START_CURSOR: Known = Known(0x0232_4060, &[0x56, 0x57, 0x48, 0x83, 0xec, 0x48, 0x48, 0x89]);
const SHOW_CURSOR: Known = Known(0x0232_40c0, &[0x48, 0x81, 0xc1, 0x59, 0x01, 0x00, 0x00, 0x45]);
const MARK_PANNED: Known = Known(0x0232_4120, &[0x38, 0x91, 0x5b, 0x01, 0x00, 0x00, 0x75, 0x01]);
const NOT_IDLE: Known = Known(0x022d_dfc0, &[0xc7, 0x81, 0xb8, 0x04, 0x00, 0x00, 0x00, 0x00]);

/// The menus get an event: `(menus, event)`. Their sets of screens lie in a stack, the one shown last.
const MENUS_EVENT: Known = Known(0x0583_f9b0, &[0x41, 0x57, 0x41, 0x56, 0x56]);
/// A set of screens is opened: `(menus, ..)`.
const MENUS_OPEN: Known = Known(0x0583_fe00, &[0x56, 0x53, 0x48, 0x83, 0xec, 0x28]);
/// The interface's update, once a frame, which hands the menus their events. VODKA and Darner work from
/// the screens taking their focus (0x022b_f310) instead, which the title only does as a set opens.
const UI_UPDATE: Known = Known(0x00ca_b350, &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28]);
const BOUNDS: Known = Known(0x0108_abf0, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x40, 0x48]);
const CAN_FOCUS: Known = Known(0x0232_f250, &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x8d]);
const MANAGER_CAN_FOCUS: Known = Known(0x02a2_95f0, &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x8d]);
const LIST_WIDGET: Known = Known(0x008e_84e0, &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x8d]);
const LIST_ITEM: Known = Known(0x02a2_bc50, &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x89, 0xd6]);
const FOCUS: Known = Known(0x0232_e580, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57]);
const SET_FOCUS: Known = Known(0x0232_f300, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54]);
const MANAGER_FOCUS: Known = Known(0x02a2_8670, &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53]);
const MANAGER_SET_FOCUS: Known = Known(0x02a2_8820, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57]);
/// The highlight behind a list's row that can be chosen; a settings list's headings have none, and
/// choosing one sends the list back to its first row.
const HIGHLIGHT_VTABLE: usize = 0x061a_0f90;

/// The strip of tabs above a page: the map's and its neighbours', the settings' and ours.
const TABS_VTABLE: usize = 0x0631_49a0;
/// One tab of it.
const TAB_VTABLE: usize = 0x0631_4590;
/// The picture of a button or key.
const KEY_VTABLE: usize = 0x0619_d8f0;
/// Where the title's widget classes lie.
const WIDGET_VTABLES: std::ops::Range<usize> = 0x0600_0000..0x0686_0000;
/// In a widget: the one it lies in.
const PARENT: usize = 0x70;
/// A plain box: an option's two arrows are two of these after its value.
const BOX_VTABLE: usize = 0x0631_0470;
/// The frame around a chosen card.
const FRAME_VTABLE: usize = 0x0630_f060;
/// The filled part of a slider's bar.
const BAR_VTABLE: usize = 0x0619_f340;
/// In a strip of tabs: the number of the tab shown.
const TAB_NOW: usize = 0x33c;
/// In a strip of tabs: 2 while it changes to another.
const TAB_CHANGES: usize = 0x34d;
/// `(audio, sound, soundset, 0, 0, level)`: the title's sound player for its menus.
const MENU_SOUND: Known = Known(0x01d2_8d60, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55]);
/// `(strip, tab, forwards)`: what the title's own keys for the next and the previous tab call.
/// A key prompt outside the widgets (the bar at the bottom, the map's column) gets its values: (its row in the title's
/// table of prompts, its picture in the Scaleform movie).
const PROMPT: Known = Known(0x02a5_2be0, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20]);
/// Reads a number of a movie's object by its name.
const NUMBER_OF: Known = Known(0x0059_4b00, &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53, 0x48]);
const CHOOSE_TAB: Known = Known(0x02a2_eb70, &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x38]);
/// Where the title's keys for the next and the previous tab call [`CHOOSE_TAB`].
const TAB_KEY_CALL: usize = 0x02a2_e8f7;
/// The page of the two: a name, with a round arrow beside it, opens that one's page.
const NAME_VTABLE: usize = 0x0631_00a0;
const WORDS_VTABLE: usize = 0x061a_2c90;
const ROUND_VTABLE: usize = 0x061a_7660;
const SIDE_VTABLE: usize = 0x0631_2440;
const KEY_LEFT: u8 = 0x25;
const KEY_RIGHT: u8 = 0x27;
const KEY_UP: u8 = 0x26;
const KEY_DOWN: u8 = 0x28;
const KEY_TAB: u8 = 0x09;
const KEY_ESC: u8 = 0x1b;
const KEY_ENTER: u8 = 0x0d;
/// What the pictures at the map's left edge lie in, and the rows of its list.
const LIST_VTABLE: usize = 0x0631_ad00;
const ROWS_VTABLE: usize = 0x0631_b060;
/// Controls are looked for again this often under a pointer that lies still: the page may have changed.
const LOOK_AGAIN: u32 = 15;

/// The map updated this recently, or it is closed.
const MAP_OPEN_MS: u64 = 250;
const ZOOM_STEP: f32 = 1.24;

/// A function of the title's: its offset and the bytes it starts with.
#[derive(Clone, Copy)]
pub(super) struct Known(pub(super) usize, pub(super) &'static [u8]);

impl Known {
    pub(super) fn there(self, base: usize) -> bool {
        super::sys::peek(base + self.0, self.1.len()).as_deref() == Some(self.1)
    }
}

static BASE: AtomicUsize = AtomicUsize::new(0);
static MAP_HANDLER: AtomicUsize = AtomicUsize::new(0);
static MAP_AT: AtomicU64 = AtomicU64::new(0);
static HELPERS: AtomicBool = AtomicBool::new(false);
/// The last look under the pointer met something that can be selected, there or elsewhere.
static CHOICES: AtomicBool = AtomicBool::new(false);

fn now_ms() -> u64 {
    static START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
    START.elapsed().as_millis() as u64 + 1
}

/// A hook at a function's entry that runs `$run(rcx, rdx)` with every argument register kept, then the
/// title's function.
macro_rules! before {
    ($stub:ident, $original:ident, $run:path) => {
        static $original: AtomicUsize = AtomicUsize::new(0);

        #[unsafe(naked)]
        unsafe extern "win64" fn $stub() {
            core::arch::naked_asm!(
                "push rcx",
                "push rdx",
                "push r8",
                "push r9",
                "sub rsp, 0x68",
                "movups [rsp + 0x20], xmm0",
                "movups [rsp + 0x30], xmm1",
                "movups [rsp + 0x40], xmm2",
                "movups [rsp + 0x50], xmm3",
                "call {run}",
                "movups xmm0, [rsp + 0x20]",
                "movups xmm1, [rsp + 0x30]",
                "movups xmm2, [rsp + 0x40]",
                "movups xmm3, [rsp + 0x50]",
                "add rsp, 0x68",
                "pop r9",
                "pop r8",
                "pop rdx",
                "pop rcx",
                "jmp qword ptr [rip + {original}]",
                run = sym $run,
                original = sym $original,
            )
        }
    };
}

pub(super) use before;

before!(hk_map_update, ORIG_MAP_UPDATE, map_updates);
before!(hk_map_bind, ORIG_MAP_BIND, map_updates);
before!(hk_map_unbind, ORIG_MAP_UNBIND, map_closes);
before!(hk_map_drop, ORIG_MAP_DROP, map_closes);
before!(hk_menus_event, ORIG_MENUS_EVENT, menus_seen);
static ORIG_MENU_SOUND: AtomicUsize = AtomicUsize::new(0);
before!(hk_menus_open, ORIG_MENUS_OPEN, menus_seen);
before!(hk_ui_update, ORIG_UI_UPDATE, ui_updates);
before!(hk_prompt, ORIG_PROMPT, prompt_updates);

/// Reads a word of the title's, None where nothing is mapped.
fn word(at: usize) -> Option<usize> {
    read(at).map(|bytes| u64::from_le_bytes(bytes) as usize).filter(|&word| word >= 0x10000)
}

fn read<const N: usize>(at: usize) -> Option<[u8; N]> {
    if at < 0x10000 {
        return None;
    }
    super::sys::peek(at, N)?.try_into().ok()
}

fn byte(at: usize) -> u8 {
    read::<1>(at).map_or(0, |b| b[0])
}

fn dword(at: usize) -> u32 {
    read(at).map_or(0, u32::from_le_bytes)
}

fn float(at: usize) -> f32 {
    f32::from_bits(dword(at))
}

/// The widget a holder names.
fn held(holder: usize) -> Option<usize> {
    word(holder + 0x10)
}

fn visible(widget: usize) -> bool {
    word(widget).is_some() && dword(widget + 0x148) & 0x400 == 0 && byte(widget + 0x153) == 1 && byte(widget + 0x155) == 1
}

fn bound(base: usize, handler: usize) -> bool {
    word(handler) == Some(base + MAP_HANDLER_VTABLE) && byte(handler + 0x3c) != 0 && word(handler + 0x48).is_some()
}

extern "win64" fn map_updates(handler: usize, _: usize) {
    let base = BASE.load(Ordering::Acquire);
    if bound(base, handler) {
        MAP_HANDLER.store(handler, Ordering::Release);
        MAP_AT.store(now_ms(), Ordering::Release);
    } else {
        map_closes(handler, 0);
    }
}

extern "win64" fn map_closes(handler: usize, _: usize) {
    if handler != 0 && MAP_HANDLER.compare_exchange(handler, 0, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
        MAP_AT.store(0, Ordering::Release);
    }
}

/// The title's map is up and updating.
fn map_open(base: usize) -> bool {
    let at = MAP_AT.load(Ordering::Acquire);
    at != 0 && now_ms().saturating_sub(at) <= MAP_OPEN_MS && bound(base, MAP_HANDLER.load(Ordering::Acquire))
}

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct Vec4([f32; 4]);

/// The map puts its cursor back in the middle: under the pointer instead, while that leads.
extern "win64" fn hk_center(handler: usize, at: *mut [f32; 2]) -> usize {
    let base = BASE.load(Ordering::Acquire);
    // SAFETY: called as the title's own call was, whose second argument is the place on its stack.
    unsafe {
        if pointer::leads_map() && !at.is_null() {
            at.write_unaligned(pointer::position());
            if HELPERS.load(Ordering::Relaxed) && byte(handler + 0x159) == 0 {
                show_cursor(base, handler);
            }
        }
        std::mem::transmute::<usize, extern "win64" fn(usize, *mut [f32; 2]) -> usize>(base + SET_CURSOR.0)(handler, at)
    }
}

unsafe fn show_cursor(base: usize, handler: usize) {
    // SAFETY: the map's live handler on the map's thread, the function compared at install.
    unsafe { std::mem::transmute::<usize, extern "win64" fn(usize, u8)>(base + SHOW_CURSOR.0)(handler, 1) };
}

/// The map's update asks for its camera: the pointer's work is done with it there.
extern "win64" fn hk_map_cam(a: usize, b: usize, c: usize, d: usize) -> usize {
    let base = BASE.load(Ordering::Acquire);
    // SAFETY: the title's own call, with its arguments.
    let cam = unsafe { std::mem::transmute::<usize, extern "win64" fn(usize, usize, usize, usize) -> usize>(base + MAP_CAM)(a, b, c, d) };
    let (drag, wheel) = (pointer::take_drag(), pointer::take_wheel());
    let handler = MAP_HANDLER.load(Ordering::Acquire);
    let ready = cam >= 0x10000 && cam.is_multiple_of(16) && map_open(base) && visible(cam) && word(cam + 0x1c0).is_some()
        // The map is still opening.
        && dword(cam + 0x450) == 0;
    if ready && pointer::leads_map() && HELPERS.load(Ordering::Relaxed) {
        // SAFETY: the map's live handler and camera, on the map's thread; the functions were compared at install.
        unsafe { move_map(base, handler, cam, drag, wheel) };
    }
    cam
}

unsafe fn move_map(base: usize, handler: usize, cam: usize, drag: Option<pointer::Drag>, wheel: i32) {
    // SAFETY: as [`hk_map_cam`] promises.
    unsafe {
        if byte(handler + 0x159) == 0 {
            std::mem::transmute::<usize, extern "win64" fn(usize)>(base + START_CURSOR.0)(handler);
            show_cursor(base, handler);
        }
        // Not pulled to a blip nearby while the pointer says where.
        ((cam + 0x48b) as *mut u8).write_volatile(2);
        let at = Vec4([pointer::position()[0], pointer::position()[1], 0.0, 0.0]);
        std::mem::transmute::<usize, extern "win64" fn(usize, *const Vec4) -> usize>(base + SET_CURSOR.0)(handler, &at);
        show_cursor(base, handler);
        let stop_gliding = || {
            if dword(cam + 0x350) != 0 {
                ((cam + 0x350) as *mut u32).write_volatile(0);
                ((cam + 0x478) as *mut u32).write_volatile(0);
            }
        };
        let done = || {
            std::mem::transmute::<usize, extern "win64" fn(usize)>(base + PANNED.0)(cam);
            if let Some(manager) = word(base + MAP_MGR) {
                std::mem::transmute::<usize, extern "win64" fn(usize)>(base + NOT_IDLE.0)(manager);
            }
            std::mem::transmute::<usize, extern "win64" fn(usize, u8)>(base + MARK_PANNED.0)(handler, 1);
        };
        if let Some([x, y]) = drag.and_then(|drag| world_drag(base, cam, drag)) {
            stop_gliding();
            std::mem::transmute::<usize, extern "win64" fn(usize, *const Vec4) -> u8>(base + ADD_PAN.0)(cam, &Vec4([x, y, 0.0, 0.0]));
            done();
        }
        if wheel == 0 {
            return;
        }
        stop_gliding();
        if byte(cam + 0x3cc) != 0 {
            // The map of a building: the wheel leaves it, unless the title keeps the player in it.
            let kept = word(base + MAP_MGR).is_some_and(|manager| byte(manager + 0x486) != 0);
            if wheel < 0 && !kept {
                std::mem::transmute::<usize, extern "win64" fn(usize, u8, u8)>(base + SET_INTERIOR.0)(cam, 0, 1);
                show_cursor(base, handler);
                done();
            }
        } else {
            let by = ZOOM_STEP.powi(wheel.clamp(-12, 12));
            std::mem::transmute::<usize, extern "win64" fn(usize, f32, *const Vec4) -> u8>(base + ZOOM_AT.0)(cam, by, &at);
            done();
        }
    }
}

/// How far the map moves for a drag: both ends of it on the map's ground, so what was under the pointer
/// stays under it.
unsafe fn world_drag(base: usize, cam: usize, drag: pointer::Drag) -> Option<[f32; 2]> {
    let safe = |p: [f32; 2]| (0.02..=0.98).contains(&p[0]) && (0.12..=0.98).contains(&p[1]);
    // Near the window's edges, where the ground may not be under the pointer, the same way about the middle.
    let (from, to) = if safe(drag.from) && safe(drag.to) {
        (drag.from, drag.to)
    } else {
        let half = [0, 1].map(|i| (drag.to[i] - drag.from[i]).clamp(-0.7, 0.7) / 2.0);
        ([0.5 - half[0], 0.5 - half[1]], [0.5 + half[0], 0.5 + half[1]])
    };
    let view = word(cam + 0x1c0)?;
    let ground = float(cam + 0x308);
    let world = |at: [f32; 2]| {
        let (at, mut out) = (Vec4([at[0], at[1], 0.0, 0.0]), Vec4([f32::NAN; 4]));
        // SAFETY: as [`hk_map_cam`] promises.
        let hit = unsafe {
            std::mem::transmute::<usize, extern "win64" fn(usize, *const Vec4, f32, *mut Vec4) -> u8>(base + TO_WORLD.0)(view, &at, ground, &mut out)
        };
        (hit != 0).then_some(out.0)
    };
    let (from, to) = (world(from)?, world(to)?);
    let by = [from[0] - to[0], from[1] - to[1]];
    (by.iter().all(|v| v.is_finite()) && by != [0.0; 2] && by[0].hypot(by[1]) <= 8000.0).then_some(by)
}

/// What the pointer is on.
#[derive(Clone, Copy)]
enum Hover {
    Widget { manager: bool, root: usize, widget: usize },
    Row { manager: bool, root: usize, list: usize, widget: usize, row: i32 },
}

fn takes_input(node: usize) -> bool {
    word(node + 0x48).is_some_and(|input| byte(input + 0x20) != 0)
}

fn top(mut widget: usize) -> usize {
    for _ in 0..16 {
        match word(widget + PARENT) {
            Some(parent) if parent != widget => widget = parent,
            _ => break,
        }
    }
    widget
}

/// Whether `widget` and all it lies in are widgets: the title's own code does not check.
fn sound(base: usize, mut widget: usize) -> bool {
    for _ in 0..64 {
        if !word(widget).is_some_and(|vtable| WIDGET_VTABLES.contains(&vtable.wrapping_sub(base))) {
            return false;
        }
        match read::<8>(widget + PARENT).map(u64::from_le_bytes) {
            Some(0) => return true,
            Some(parent) => widget = parent as usize,
            None => return false,
        }
    }
    false
}

fn bounds(base: usize, widget: usize) -> Option<[f32; 4]> {
    if !sound(base, widget) {
        return None;
    }
    let mut rect = Vec4([0.0; 4]);
    // SAFETY: a live widget on the menus' thread, the function compared at install.
    unsafe { std::mem::transmute::<usize, extern "win64" fn(usize, *mut Vec4)>(base + BOUNDS.0)(widget, &mut rect) };
    rect.0[1] += super::menu::drawn_below(widget);
    (rect.0.iter().all(|v| v.is_finite()) && rect.0[2] > 1e-4 && rect.0[3] > 1e-4).then_some(rect.0)
}

/// The size of `rect` (x, y, width, height) if `at` is in it.
fn covers([x, y, w, h]: [f32; 4], at: [f32; 2]) -> Option<f32> {
    const SLACK: f32 = 0.001;
    let within = |p: f32, from: f32, size: f32| p >= from - SLACK && p <= from + size + SLACK;
    (within(at[0], x, w) && within(at[1], y, h)).then_some(w * h)
}

/// Whether a row lies in its list's window whole: choosing one that is cut off scrolls the list, and the
/// next row then lies under a pointer nobody moved.
fn whole([x, y, w, h]: [f32; 4], list: Option<[f32; 4]>) -> bool {
    const SLACK: f32 = 2.0;
    list.is_none_or(|[lx, ly, lw, lh]| x >= lx - SLACK && y >= ly - SLACK && x + w <= lx + lw + SLACK && y + h <= ly + lh + SLACK)
}

fn children(widget: usize, at_most: usize) -> Vec<usize> {
    let count = dword(widget + 0x16c) as usize;
    match word(widget + 0x170) {
        // Not every widget has children: another keeps something else there, and only a child names its parent.
        Some(list) if (1..=at_most).contains(&count) => {
            (0..count).filter_map(|i| word(list + 8 * i)).filter(|&child| word(child + PARENT) == Some(widget)).collect()
        }
        _ => Vec::new(),
    }
}

fn can_be_chosen(base: usize, row: usize) -> bool {
    children(row, 64).into_iter().any(|child| word(child) == Some(base + HIGHLIGHT_VTABLE))
}

/// A row, by its number in a list that numbers them, or by its widget in a plain grid (the pause menu's).
#[derive(Clone, Copy)]
enum Row {
    Item(i32),
    Widget(usize),
}

/// The row of a list under `at`, and its size.
fn row_at(base: usize, widget: usize, at: [f32; 2], list: Option<[f32; 4]>, depth: usize) -> Option<(Row, f32)> {
    if depth > 5 || !visible(widget) {
        return None;
    }
    let rows = children(widget, 512);
    if rows.is_empty() {
        return None;
    }
    // SAFETY: a live widget on the menus' thread, the functions compared at install.
    let is_list = unsafe { std::mem::transmute::<usize, extern "win64" fn(usize) -> usize>(base + LIST_WIDGET.0)(widget) } != 0;
    let marked = rows.iter().any(|&row| visible(row) && can_be_chosen(base, row));
    // Cards or tiles: the chosen one has a frame, and each is a choice whole, not the pictures in it.
    let framed = rows.iter().any(|&row| children(row, 64).into_iter().any(|child| is(base, child, FRAME_VTABLE) && visible(child)));
    let count = dword(widget + 0x16c);
    let first = word(widget + 0x170)?;
    let mut best: Option<(Row, f32)> = None;
    let mut keep = |row: Row, size: f32| {
        if best.is_none_or(|(_, smallest)| size < smallest) {
            best = Some((row, size));
        }
    };
    for i in 0..count as usize {
        let Some(child) = word(first + 8 * i).filter(|child| rows.contains(child) && visible(*child)) else { continue };
        if !framed && let Some((row, size)) = row_at(base, child, at, list, depth + 1) {
            keep(row, size);
        }
        if (is_list || marked || framed)
            && (!marked || framed || can_be_chosen(base, child))
            && let Some(rect) = bounds(base, child)
        {
            CHOICES.store(true, Ordering::Relaxed);
            let Some(size) = covers(rect, at).filter(|_| whole(rect, list)) else { continue };
            if !is_list {
                keep(Row::Widget(child), size);
                continue;
            }
            // SAFETY: as above.
            let row = unsafe { std::mem::transmute::<usize, extern "win64" fn(usize, i32) -> i32>(base + LIST_ITEM.0)(widget, i as i32) };
            if row != -1 {
                keep(Row::Item(row), size);
            }
        }
    }
    best
}

/// Goes through a screen's focus tree for the smallest thing under `at`. A focus manager's nodes are laid
/// out a little differently from a focus controller's.
fn search(base: usize, manager: bool, root: usize, node: usize, at: [f32; 2], depth: usize, best: &mut Option<(f32, Hover)>) {
    let (list_of, count_of, rows_of, can_focus) =
        if manager { (0x58, 0x60, 0x198, MANAGER_CAN_FOCUS) } else { (0x60, 0x68, 0x1a8, CAN_FOCUS) };
    if depth > 6 || !takes_input(node) {
        return;
    }
    // It asks the widget, not its focus node (VODKA and Darner hand it the node, which reads astray).
    // SAFETY: a live widget on the menus' thread, the function compared at install.
    let can_focus = |widget: usize| unsafe { std::mem::transmute::<usize, extern "win64" fn(usize) -> u8>(base + can_focus.0)(widget) } != 0;
    let mut keep = |best: &mut Option<(f32, Hover)>, size: f32, hover: Hover| {
        if size > 0.0 && best.is_none_or(|(smallest, _)| size < smallest) {
            *best = Some((size, hover));
        }
    };
    let row = |list: usize, widget: usize| {
        row_at(base, widget, at, bounds(base, widget), 0).map(|(row, size)| {
            let hover = match row {
                Row::Item(row) => Hover::Row { manager, root, list, widget, row },
                Row::Widget(widget) => Hover::Widget { manager, root: list, widget },
            };
            (size, hover)
        })
    };
    let nodes = |node: usize| read::<2>(node + count_of).map_or(0, u16::from_le_bytes) as usize;
    let count = nodes(node);
    if let Some(list) = word(node + list_of).filter(|_| (1..=256).contains(&count)) {
        for child in (0..count).filter_map(|i| word(list + 8 * i)).filter(|&child| takes_input(child)) {
            let Some(widget) = word(child + 0x30).and_then(held).filter(|&widget| visible(widget)) else { continue };
            let under = nodes(child);
            if under > 0 {
                search(base, manager, root, child, at, depth + 1, best);
            }
            if !can_focus(widget) {
                continue;
            }
            if dword(child + rows_of) != 0 {
                if let Some((size, hover)) = row(child, widget) {
                    keep(best, size, hover);
                }
            } else if under == 0
                && let Some(rect) = bounds(base, widget)
            {
                CHOICES.store(true, Ordering::Relaxed);
                let Some(size) = covers(rect, at) else { continue };
                keep(best, size, Hover::Widget { manager, root, widget });
            }
        }
    } else if dword(node + rows_of) != 0
        && let Some(widget) = word(node + 0x30).and_then(held)
        && can_focus(widget)
        && let Some((size, hover)) = row(node, widget)
    {
        keep(best, size, hover);
    }
}

/// A list of rows in the menus shown now, with the row it has chosen.
#[derive(Clone, Copy, Debug)]
struct Listed {
    manager: bool,
    root: usize,
    list: usize,
    widget: usize,
    rows: u32,
    row: i32,
}

fn lists(manager: bool, root: usize, node: usize, depth: usize, found: &mut Vec<Listed>) {
    let (list_of, count_of, rows_of, now) = if manager { (0x58, 0x60, 0x198, 0x190) } else { (0x60, 0x68, 0x1a8, 0x19c) };
    if depth > 6 || found.len() >= 64 {
        return;
    }
    let count = read::<2>(node + count_of).map_or(0, u16::from_le_bytes) as usize;
    if let Some(under) = word(node + list_of).filter(|_| (1..=256).contains(&count)) {
        for child in (0..count).filter_map(|i| word(under + 8 * i)) {
            lists(manager, root, child, depth + 1, found);
        }
    }
    let rows = dword(node + rows_of);
    if (1..=1024).contains(&rows)
        && let Some(widget) = word(node + 0x30).and_then(held).filter(|&widget| visible(widget))
    {
        found.push(Listed { manager, root, list: node, widget, rows, row: dword(node + now) as i32 });
    }
}

fn shown_lists() -> Vec<Listed> {
    let mut found = Vec::new();
    let Some((count, list)) = shown_screens() else { return found };
    for screen in (0..count).filter_map(|i| word(list + 8 * i)) {
        let kind = byte(screen + 8);
        if let Some(root) = word(screen).filter(|_| kind <= 1) {
            lists(kind == 1, root, root, 0, &mut found);
        }
    }
    found
}

/// What the rows' lists hold, for the log.
pub(super) fn tell_lists() {
    for list in shown_lists() {
        tracing::debug!(target: "pengvin_menu", rows = list.rows, row = list.row, manager = list.manager, widget = format_args!("{:#x}", list.widget), "Pause menu: a list");
    }
}

/// The prompts' pictures by their row.
static PROMPTS: pengvin_probe::Mutex<Vec<(usize, usize)>> = pengvin_probe::Mutex::new(Vec::new());
/// Where they were, and when that was last read.
static DRAWN: pengvin_probe::Mutex<(Vec<Prompt>, u64)> = pengvin_probe::Mutex::new((Vec::new(), 0));

/// Reads where the prompts are, ten times a second while the pointer is shown: on the thread that works their movie.
fn prompts_drawn() {
    const EVERY: u64 = 100;
    static LAST: AtomicU64 = AtomicU64::new(0);
    let (base, now) = (BASE.load(Ordering::Acquire), now_ms());
    let last = LAST.load(Ordering::Relaxed);
    if base == 0 || !pointer::shown() || now.saturating_sub(last) < EVERY
        || LAST.compare_exchange(last, now, Ordering::AcqRel, Ordering::Relaxed).is_err()
    {
        return;
    }
    let drawn = read_prompts(base);
    *DRAWN.lock().unwrap_or_else(|e| e.into_inner()) = (drawn, now);
}

/// The prompts drawn now outside the widgets.
fn prompts() -> Vec<Prompt> {
    const OLD: u64 = 500;
    let drawn = DRAWN.lock().unwrap_or_else(|e| e.into_inner());
    if now_ms().saturating_sub(drawn.1) < OLD { drawn.0.clone() } else { Vec::new() }
}

extern "win64" fn prompt_updates(row: usize, icon: usize) {
    let mut kept = PROMPTS.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|&(at, picture)| at != row && picture != icon);
    if kept.len() >= 64 {
        kept.remove(0);
    }
    kept.push((row, icon));
}

/// A key's picture on screen: its place in the title's 3840 by 2160, its key, and whether it can be used now.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Prompt {
    at: [f32; 2],
    key: u8,
    usable: bool,
}

fn read_prompts(base: usize) -> Vec<Prompt> {
    const SIZE: usize = 0x58;
    let kept = PROMPTS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let Some(rows) = word(base + 0x7bc_5dd8).and_then(word) else { return Vec::new() };
    kept.into_iter().filter_map(|(row, icon)| {
        let place = row.checked_sub(rows)? / SIZE;
        // The picture still stands for this row, and the row is drawn and not on its way out.
        if (dword(icon + 0x18) & 0xff_ffff) as usize != place || dword(row + 0x4c) == 0 || dword(row + 0x10) == u32::MAX {
            return None;
        }
        let number = |name: &std::ffi::CStr| {
            let mut value = f64::NAN;
            // SAFETY: the movie's object, which the title checks, on the thread that works its movie; compared at install.
            let known = unsafe {
                std::mem::transmute::<usize, extern "win64" fn(usize, *const std::ffi::c_char, *mut f64) -> u8>(base + NUMBER_OF.0)(icon, name.as_ptr(), &mut value)
            };
            (known != 0 && value.is_finite()).then_some(value as f32)
        };
        // The movie's own mouse never leaves its corner: where that is from the picture says where the picture is.
        let (x, y, by) = (number(c"mouseX")?, number(c"mouseY")?, number(c"scaleX")?);
        Some(Prompt { at: [-x * by, -y * by], key: rico::keyboard_events::key_of_picture(dword(row))?, usable: dword(row + 0x38) & 2 != 0 })
    }).collect()
}

/// The prompt whose key or words before it are at `at`.
fn prompt_at(all: &[Prompt], at: [f32; 2]) -> Option<Prompt> {
    /// A key's picture, and the gap from it to the next words.
    const KEY: f32 = 64.0;
    const GAP: f32 = 24.0;
    /// Words with nothing before them: in a bar, and in a column at the edge.
    const FIRST: f32 = 250.0;
    const COLUMN: f32 = 420.0;
    all.iter().copied().find(|prompt| {
        let [x, y] = prompt.at;
        let before = all.iter().filter(|p| (p.at[1] - y).abs() < 20.0 && p.at[0] < x).map(|p| p.at[0] + KEY + GAP).fold(f32::MIN, f32::max);
        let column = all.iter().any(|p| (p.at[0] - x).abs() < 20.0 && (p.at[1] - y).abs() > KEY);
        let from = before.max(x - if before > f32::MIN { 900.0 } else if column { COLUMN } else { FIRST });
        (from..=x + KEY + 8.0).contains(&at[0]) && (y - 14.0..=y + KEY + 14.0).contains(&at[1])
    })
}

/// The title's menus seen, the last first, and the vtable each had, to know them again. A page has its own: once it
/// closes, those under it get no event before the next key.
static MENUS: pengvin_probe::Mutex<Vec<(usize, usize)>> = pengvin_probe::Mutex::new(Vec::new());
const MENUS_KEPT: usize = 8;

extern "win64" fn menus_seen(menus: usize, _: usize) {
    let Some(vtable) = word(menus) else { return };
    let mut seen = MENUS.lock().unwrap_or_else(|e| e.into_inner());
    if seen.first() != Some(&(menus, vtable)) {
        seen.retain(|&(at, _)| at != menus);
        seen.insert(0, (menus, vtable));
        seen.truncate(MENUS_KEPT);
    }
}

/// The screens shown now: how many, and their list.
fn shown_screens() -> Option<(usize, usize)> {
    let seen = MENUS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    seen.into_iter().find_map(|(menus, vtable)| {
        if word(menus)? != vtable {
            return None;
        }
        let sets = dword(menus + 0x5c) as usize;
        let set = word(word(menus + 0x60).filter(|_| (1..=64).contains(&sets))? + 8 * (sets - 1))?;
        let count = dword(set + 0x2c) as usize;
        Some((count, word(set + 0x30)?)).filter(|_| (1..=64).contains(&count))
    })
}

/// (Diagnosis) `PENGVIN_MENU_TREE=<file>`: the widgets of the screens shown, written whenever the file is not there.
fn tell_tree(base: usize, screens: &[usize]) {
    static FILE: std::sync::LazyLock<Option<std::path::PathBuf>> = std::sync::LazyLock::new(|| std::env::var_os("PENGVIN_MENU_TREE").map(Into::into));
    let Some(file) = FILE.as_ref().filter(|file| !file.exists()) else { return };
    fn tell(base: usize, widget: usize, depth: usize, text: &mut String) {
        use std::fmt::Write;
        let vtable = word(widget).unwrap_or(0).wrapping_sub(base);
        let place = if visible(widget) { bounds(base, widget) } else { None };
        let _ = writeln!(text, "{:depth$}{widget:x} vt={vtable:x} id={:08x} seen={} at={place:.3?}", "", dword(widget + 0x80), visible(widget) as u8);
        if depth < 40 && text.len() < 16 << 20 {
            for child in children(widget, 1024) {
                tell(base, child, depth + 1, text);
            }
        }
    }
    let mut text = format!("prompts: {:?}\n", prompts());
    for &screen in screens {
        let kind = byte(screen + 8);
        text += &format!("screen {screen:x} kind={kind}\n");
        if let Some(widget) = word(screen).and_then(|root| word(root + 0x30)).and_then(held) {
            text += &format!("focus root widget {widget:x}\n");
            tell(base, top(widget), 0, &mut text);
        }
    }
    let _ = std::fs::write(file, text);
}

/// Something a click works by itself.
#[derive(Clone, Copy)]
enum Control {
    Tab { strip: usize, tab: i32 },
    /// A tab above the map or a page beside it: the title changes the page under it only for its own keys.
    PageTab { strip: usize, tab: i32 },
    /// A key's picture or its words: that key is down as long as the button is; none for one greyed out.
    Key(Option<u8>),
    /// A row of the map's list, and the key that opens or marks it.
    MapRow(u8),
    /// One of the pictures at the map's left edge: `at` in their column.
    Category { column: usize, at: usize },
    /// An option's arrows: this key is pressed.
    Arrow(u8),
    /// A slider's bar, where it starts, and how long it is.
    Slider { bar: usize, from: f32, long: f32 },
}

/// The column of pictures at the map's left edge under `widget`: some narrow boxes of one size, one below the other.
fn map_column(base: usize, widget: usize, wide: f32, depth: usize) -> Option<(usize, Vec<(usize, [f32; 4])>)> {
    if depth > 16 || !visible(widget) {
        return None;
    }
    let below = children(widget, 512);
    let boxes: Vec<_> = below.iter().filter(|&&child| visible(child)).filter_map(|&child| Some((child, bounds(base, child)?))).collect();
    if boxes.len() >= 4
        && boxes.iter().all(|(_, [x, _, w, h])| *x < 0.05 * wide && *w < 0.08 * wide && [*w, *h] == [boxes[0].1[2], boxes[0].1[3]] && *x == boxes[0].1[0])
        && boxes.windows(2).all(|two| two[1].1[1] >= two[0].1[1] + two[0].1[3])
    {
        return Some((widget, boxes));
    }
    below.into_iter().find_map(|child| map_column(base, child, wide, depth + 1))
}

/// The column's pictures when it was last seen by itself: beside an open list they are still drawn, but no longer say so.
static COLUMN: pengvin_probe::Mutex<(usize, Vec<(usize, [f32; 4])>)> = pengvin_probe::Mutex::new((0, Vec::new()));

/// The picture of the map's column at `at`.
fn category_at(base: usize, widget: usize, wide: f32, at: [f32; 2]) -> Option<Control> {
    let mut kept = COLUMN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(now) = map_column(base, widget, wide, 0) {
        *kept = now;
    }
    let (column, boxes) = &*kept;
    let place = boxes.iter().position(|(_, rect)| covers(*rect, at).is_some())?;
    let still = is(base, *column, LIST_VTABLE)
        && children(*column, 64).contains(&boxes[place].0)
        && children(boxes[place].0, 16).into_iter().any(visible);
    still.then_some(Control::Category { column: *column, at: place })
}

/// The row of the map's open list at `at`.
fn map_row_at(base: usize, widget: usize, at: [f32; 2], depth: usize) -> Option<Control> {
    if depth > 16 || !visible(widget) || bounds(base, widget).is_some_and(|rect| covers(rect, at).is_none()) {
        return None;
    }
    let below = children(widget, 512);
    if !is(base, widget, ROWS_VTABLE) {
        return below.into_iter().find_map(|child| map_row_at(base, child, at, depth + 1));
    }
    let row = below.into_iter().find(|&row| visible(row) && can_be_chosen(base, row) && bounds(base, row).is_some_and(|rect| covers(rect, at).is_some()))?;
    let [x, _, w, _] = bounds(base, row)?;
    // An arrow, or Tab's picture in its place, at the right: more rows lie under this one.
    fn more(base: usize, widget: usize, from: f32, depth: usize) -> bool {
        visible(widget)
            && (is(base, widget, KEY_VTABLE) && bounds(base, widget).is_some_and(|rect| rect[0] >= from)
                || depth < 4 && children(widget, 16).into_iter().any(|child| more(base, child, from, depth + 1)))
    }
    // Tab, which the row shows, closes an open list: the arrow is what opens the row.
    Some(Control::MapRow(if more(base, row, x + 0.75 * w, 0) { KEY_RIGHT } else { KEY_ENTER }))
}

/// The picture of the column that is chosen while its list is closed: the one with a key beside it.
fn chosen_category(base: usize, column: usize) -> Option<usize> {
    fn has_key(base: usize, widget: usize, depth: usize) -> bool {
        visible(widget) && (is(base, widget, KEY_VTABLE) || depth < 4 && children(widget, 16).into_iter().any(|child| has_key(base, child, depth + 1)))
    }
    children(column, 64).into_iter().filter(|&child| visible(child)).position(|child| has_key(base, child, 0))
}

/// The picture a click chose, since when, and the last key pressed for it: the picture chosen then, and when.
static CATEGORY: pengvin_probe::Mutex<Option<(usize, usize, Instant, Option<(Option<usize>, Instant)>)>> = pengvin_probe::Mutex::new(None);
/// The picture whose list was opened last.
static OPENED: AtomicUsize = AtomicUsize::new(usize::MAX);

/// Presses the map's own keys, one after another, until the list of the picture chosen is open.
fn go_to_category(base: usize) {
    const GIVE_UP: Duration = Duration::from_secs(4);
    const AGAIN: Duration = Duration::from_millis(600);
    let mut goal = CATEGORY.lock().unwrap_or_else(|e| e.into_inner());
    let Some((column, wanted, since, pressed)) = *goal else { return };
    let now = chosen_category(base, column);
    if !is(base, column, LIST_VTABLE) || !map_open(base) || since.elapsed() > GIVE_UP {
        *goal = None;
    } else if !pointer::pressing() && pressed.is_none_or(|(from, at)| from != now || at.elapsed() > AGAIN) {
        let key = match now {
            // Its list is open: closed first, and that is all for a click on the same picture.
            None => KEY_ESC,
            Some(now) if now == wanted => KEY_TAB,
            Some(now) => if wanted > now { KEY_DOWN } else { KEY_UP },
        };
        pointer::press(key, 1);
        let done = key == KEY_TAB || now.is_none() && OPENED.load(Ordering::Relaxed) == wanted;
        if done {
            OPENED.store(if key == KEY_TAB { wanted } else { usize::MAX }, Ordering::Relaxed);
        }
        *goal = (!done).then_some((column, wanted, since, Some((now, Instant::now()))));
    }
}

fn is(base: usize, widget: usize, vtable: usize) -> bool {
    word(widget) == Some(base + vtable)
}

/// The control of `widget`'s own at `at`: one under it is looked for only where `widget` itself is.
fn control_at(base: usize, widget: usize, at: [f32; 2], depth: usize) -> Option<Control> {
    // The last key picture beside the settings' tabs stands out of what it lies in.
    const OUT: f32 = 72.0;
    let near = |[x, y, w, h]: [f32; 4]| covers([x - OUT, y, w + 2.0 * OUT, h], at).is_some();
    if depth > 32 || !visible(widget) || !bounds(base, widget).is_some_and(near) {
        return None;
    }
    if is(base, widget, TABS_VTABLE) {
        return tab_at(base, widget, Vec::new(), at);
    }
    let below = children(widget, 512);
    // The settings' key pictures lie beside the strip, the map's in it.
    if let Some(&strip) = below.iter().find(|&&child| is(base, child, TABS_VTABLE) && visible(child)) {
        return tab_at(base, strip, below.iter().copied().filter(|&child| is(base, child, KEY_VTABLE)).collect(), at);
    }
    if is(base, widget, NAME_VTABLE)
        && let Some(found) = name_at(base, widget, &below, at)
    {
        return Some(found);
    }
    if below.iter().any(|&child| word(child) == Some(base + HIGHLIGHT_VTABLE))
        && let Some(found) = option_of(base, widget, at)
    {
        return Some(found);
    }
    let back = if below.iter().filter(|&&child| is(base, child, SIDE_VTABLE)).count() > 1 { beside_sheet(base, &below, at) } else { None };
    back.or_else(|| below.into_iter().find_map(|child| control_at(base, child, at, depth + 1)))
}

/// Whether `widget` is a name with its round arrow, shown or not. A menu's row is a picture beside words too.
fn is_name(base: usize, widget: usize) -> bool {
    is(base, widget, NAME_VTABLE)
        && children(widget, 8).into_iter().any(|child| children(child, 8).into_iter().any(|round| is(base, round, ROUND_VTABLE)))
}

/// A name with its arrow: the key for the side the arrow is on.
fn name_at(base: usize, widget: usize, below: &[usize], at: [f32; 2]) -> Option<Control> {
    const TALL: f32 = 200.0;
    let seen = |vtable| below.iter().copied().find(|&child| is(base, child, vtable) && visible(child)).and_then(|child| bounds(base, child));
    let (arrow, words) = (seen(BOX_VTABLE)?, seen(WORDS_VTABLE)?);
    if words[3] < TALL || !is_name(base, widget) {
        return None;
    }
    covers(bounds(base, widget)?, at)?;
    let [left, right] = rico::keyboard_events::side_keys();
    Some(Control::Arrow(if arrow[0] < words[0] { left } else { right }))
}

/// On one's own page the names are gone and a sheet stands at one side: a click beside it, on the figure, goes back
/// to both, by the key for the sheet's side.
fn beside_sheet(base: usize, below: &[usize], at: [f32; 2]) -> Option<Control> {
    const TALL: f32 = 1000.0;
    /// The name and the sheet of a side lie in boxes beside each other.
    fn sheet(base: usize, side: usize) -> Option<[f32; 4]> {
        let boxes = |of: usize| children(of, 8).into_iter().filter(|&child| is(base, child, BOX_VTABLE));
        let held: Vec<usize> = boxes(side).flat_map(boxes).flat_map(|each| children(each, 8)).collect();
        if !held.iter().any(|&child| is_name(base, child)) {
            return None;
        }
        held.into_iter()
            .filter(|&child| is(base, child, NAME_VTABLE) && visible(child) && !is_name(base, child))
            .find_map(|child| bounds(base, child).filter(|rect| rect[3] > TALL))
    }
    let [x, y, w, h] = below.iter().filter(|&&child| is(base, child, SIDE_VTABLE)).find_map(|&side| sheet(base, side))?;
    if (x..=x + w).contains(&at[0]) || !(y..=y + h).contains(&at[1]) {
        return None;
    }
    let [left, right] = rico::keyboard_events::side_keys();
    Some(Control::Arrow(if x < w { left } else { right }))
}

/// The tab of `strip` at `at`; `keys`: the pictures of keys beside it.
fn tab_at(base: usize, strip: usize, mut keys: Vec<usize>, at: [f32; 2]) -> Option<Control> {
    let now = dword(strip + TAB_NOW) as i32;
    let own = keys.is_empty();
    let control = |tab| if own { Control::PageTab { strip, tab } } else { Control::Tab { strip, tab } };
    let on = |widget: usize| visible(widget) && bounds(base, widget).is_some_and(|rect| covers(rect, at).is_some());
    let mut tabs = Vec::new();
    let mut open = vec![(strip, 0)];
    while let Some((widget, depth)) = open.pop() {
        let below = children(widget, 64);
        if below.iter().any(|&child| is(base, child, TAB_VTABLE)) {
            tabs = below;
        } else if is(base, widget, KEY_VTABLE) {
            keys.push(widget);
        } else if depth < 4 {
            open.extend(below.into_iter().map(|child| (child, depth + 1)));
        }
    }
    if let Some(tab) = tabs.iter().position(|&tab| is(base, tab, TAB_VTABLE) && on(tab)) {
        return Some(control(tab as i32));
    }
    // The pictures of the keys beside the tabs: one back, one on, round the ends as those keys do.
    let key = keys.into_iter().find(|&key| on(key))?;
    let first = tabs.iter().find(|&&tab| visible(tab)).and_then(|&tab| bounds(base, tab))?;
    let forwards = bounds(base, key)?[0] > first[0];
    let count = tabs.len() as i32;
    (1..count)
        .map(|by| (now + if forwards { by } else { -by }).rem_euclid(count))
        .find(|&tab| visible(tabs[tab as usize]))
        .map(control)
}

/// An option's arrows or slider in the row `row`: the arrow under the pointer, or the next value beside them.
fn option_of(base: usize, row: usize, at: [f32; 2]) -> Option<Control> {
    let mut open = vec![(row, 0)];
    while let Some((widget, depth)) = open.pop() {
        let below: Vec<usize> = children(widget, 64).into_iter().filter(|&child| visible(child)).collect();
        if let &[_, .., back, on] = below.as_slice()
            && is(base, back, BOX_VTABLE)
            && is(base, on, BOX_VTABLE)
            && let (Some(back), Some(on)) = (bounds(base, back), bounds(base, on))
            && back[2] < 2.0 * back[3]
            && back[2] == on[2]
            && back[0] < on[0]
        {
            // The whole height of the row, and half the way between the two.
            let middle = (back[0] + back[2] + on[0]) / 2.0;
            let is_back = at[0] >= back[0] && at[0] < middle;
            return Some(Control::Arrow(if is_back { KEY_LEFT } else { KEY_RIGHT }));
        }
        if let Some((bar, [x, _, w, _])) =
            below.iter().find(|&&child| is(base, child, BAR_VTABLE)).and_then(|&bar| Some((bar, bounds(base, bar)?)))
        {
            return (at[0] >= x - BESIDE_BAR && at[0] <= x + w + BESIDE_BAR).then_some(Control::Slider { bar, from: x, long: w });
        }
        if depth < 6 {
            open.extend(below.into_iter().map(|child| (child, depth + 1)));
        }
    }
    None
}

/// A slider is taken this far beside its ends too, in the title's own pixels.
const BESIDE_BAR: f32 = 16.0;

/// The slider held with the button, as [`Control::Slider`] says, and the screen's left edge and width.
static HELD: pengvin_probe::Mutex<Option<(usize, [f32; 2], [f32; 2])>> = pengvin_probe::Mutex::new(None);

/// A bar's least and greatest value and the one it shows.
fn bar_shows(bar: usize) -> [f32; 3] {
    [0x1e0, 0x1e4, 0x1ec].map(|at| float(bar + at))
}

/// The tab a click chose above the map or a page beside it.
#[derive(Clone, Copy)]
struct Goal {
    strip: usize,
    tab: i32,
    since: Instant,
    /// The last sound on the way.
    heard: Option<u32>,
    /// The last key pressed for it: the tab shown then, and when.
    pressed: Option<(i32, Instant)>,
}

static GOAL: pengvin_probe::Mutex<Option<Goal>> = pengvin_probe::Mutex::new(None);

/// The title's key for the next or the previous tab reached a strip of tabs: one pressed for a click has done its work.
unsafe extern "win64" fn hk_tab_key(strip: usize, tab: i32, forwards: u8) {
    if GOAL.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
        pointer::let_go();
    }
    let base = BASE.load(Ordering::Acquire);
    // SAFETY: the title's own call, on its thread; the function was compared at install.
    unsafe { std::mem::transmute::<usize, extern "win64" fn(usize, i32, u8)>(base + CHOOSE_TAB.0)(strip, tab, forwards) }
}

/// The title's sound player for its menus. On the way to a tab clicked each sound is heard once, not at every tab
/// passed.
unsafe extern "win64" fn hk_menu_sound(audio: usize, sound: u32, set: u32, a: usize, b: usize, level: u32) -> usize {
    let mut goal = GOAL.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(goal) = goal.as_mut() {
        if goal.heard == Some(sound) {
            return 0;
        }
        goal.heard = Some(sound);
    }
    drop(goal);
    // SAFETY: the title's own call.
    unsafe {
        std::mem::transmute::<usize, extern "win64" fn(usize, u32, u32, usize, usize, u32) -> usize>(ORIG_MENU_SOUND.load(Ordering::Acquire))(audio, sound, set, a, b, level)
    }
}

/// Presses the title's own key for the next or the previous tab until the tab chosen is shown. The title goes only one
/// page on at a time, and a page takes keys from its next frame: the key is let go once a page has it
/// ([`hk_tab_key`]) and pressed again when the title has seen it up.
fn go_to_tab(base: usize) {
    const GIVE_UP: Duration = Duration::from_secs(4);
    /// A key that changed nothing this long is pressed again.
    const AGAIN: Duration = Duration::from_millis(600);
    /// The last page's sound may come this long after it is there.
    const RINGS: Duration = Duration::from_millis(150);
    const FRAMES_UP: u32 = 2;
    static UP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let mut held = GOAL.lock().unwrap_or_else(|e| e.into_inner());
    let Some(goal) = held.as_mut() else { return };
    let up = if pointer::pressing() { 0 } else { UP.load(Ordering::Relaxed) + 1 };
    UP.store(up, Ordering::Relaxed);
    let now = dword(goal.strip + TAB_NOW) as i32;
    if !is(base, goal.strip, TABS_VTABLE) || goal.since.elapsed() > GIVE_UP {
        *held = None;
    } else if now == goal.tab {
        if goal.pressed.is_none_or(|(_, at)| at.elapsed() > RINGS) {
            *held = None;
        }
    } else if up >= FRAMES_UP
        && byte(goal.strip + TAB_CHANGES) != 2
        && goal.pressed.is_none_or(|(from, at)| from != now || at.elapsed() > AGAIN)
    {
        let [back, on] = rico::keyboard_events::tab_keys();
        pointer::press(if goal.tab > now { on } else { back }, 1);
        goal.pressed = Some((now, Instant::now()));
    }
}

/// What a click under the pointer works by itself.
unsafe fn work(base: usize, control: Control, across: [f32; 2]) {
    match control {
        Control::Tab { strip, tab } => {
            let now = dword(strip + TAB_NOW) as i32;
            if byte(strip + TAB_CHANGES) != 2 && now != tab {
                // SAFETY: a live strip on the menus' thread, the function compared at install.
                unsafe { std::mem::transmute::<usize, extern "win64" fn(usize, i32, u8)>(base + CHOOSE_TAB.0)(strip, tab, u8::from(tab > now)) };
            }
        }
        Control::PageTab { strip, tab } => {
            *GOAL.lock().unwrap_or_else(|e| e.into_inner()) = Some(Goal { strip, tab, since: Instant::now(), heard: None, pressed: None });
        }
        Control::Category { column, at } => {
            *CATEGORY.lock().unwrap_or_else(|e| e.into_inner()) = Some((column, at, Instant::now(), None));
        }
        Control::Arrow(key) | Control::MapRow(key) => pointer::press(key, 1),
        Control::Key(key) => {
            if let Some(key) = key {
                pointer::hold(key);
            }
        }
        Control::Slider { bar, from, long } => {
            *HELD.lock().unwrap_or_else(|e| e.into_inner()) = Some((bar, [from, long], across));
        }
    }
}

/// A held slider follows the pointer.
fn slide() {
    /// The way the last key went for a bar that is no row's, and the pointer's part then.
    static LAST: pengvin_probe::Mutex<(i32, f32)> = pengvin_probe::Mutex::new((0, 0.0));
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    let Some((bar, [from, long], [left, wide])) = *held else { return };
    let part = (left + pointer::position()[0] * wide - from) / long;
    let steps = if pointer::pressing() {
        1
    } else if let Some(steps) = super::page::drag::slide_to(part, [float(bar + 0x1e0), float(bar + 0x1e4)]) {
        steps
    } else {
        // A bar of a page with no list of rows: key by key, until it is past the pointer.
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let way = way_to(part, bar_shows(bar));
        let turns_back = way == -last.0 && part == last.1;
        *last = (if turns_back { last.0 } else { way }, part);
        if turns_back { 0 } else { way }
    };
    if steps != 0 && !pointer::pressing() {
        pointer::press(if steps > 0 { KEY_RIGHT } else { KEY_LEFT }, steps.unsigned_abs().min(4) as u8);
    }
    // The title's own sliders go by its arrow keys: the last way is gone after the button is up.
    if !pointer::held() && steps == 0 {
        *held = None;
    }
}

/// Which way a bar with these least, greatest and shown values goes to reach `part` of its length.
fn way_to(part: f32, [min, max, now]: [f32; 3]) -> i32 {
    if !(max > min && now.is_finite()) {
        return 0;
    }
    let off = part.clamp(0.0, 1.0) - (now - min) / (max - min);
    if off.abs() < 0.01 { 0 } else { off.signum() as i32 }
}

/// (Diagnosis) Says who in the title called: the addresses in it that lie on the stack.
pub(super) fn tell_callers(what: &str) {
    if std::env::var_os("PENGVIN_MENU_TREE").is_none() {
        return;
    }
    let base = BASE.load(Ordering::Acquire);
    let here = [0usize; 1];
    let from = here.as_ptr() as usize;
    let calls: Vec<String> = (0..600)
        .filter_map(|i| word(from + 8 * i))
        .filter(|at| (base + 0x1000..base + 0x620_0000).contains(at))
        .map(|at| format!("{:x}", at - base))
        .collect();
    super::log(&format!("{what}: from {}", calls.join(" ")));
}

/// The screens' controls under the pointer, and a click on one.
///
/// Answers how far left of the pointer its row is chosen: a slider's bar takes the focus from its row.
fn controls(base: usize, screens: &[usize], moved: bool) -> f32 {
    static STILL: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    slide();
    go_to_tab(base);
    go_to_category(base);
    let clicked = pointer::take_click();
    let still = if moved { 0 } else { STILL.load(Ordering::Relaxed) + 1 };
    STILL.store(still % LOOK_AGAIN, Ordering::Relaxed);
    if !clicked && still % LOOK_AGAIN != 0 {
        return 0.0;
    }
    let [x, y] = pointer::position();
    let map = map_open(base);
    // Its pictures of keys lie in no widget.
    let [px, py] = pengvin_gpu::splash::title_place([x, y]).unwrap_or([x, y]);
    let prompt = prompt_at(&prompts(), [px * 3840.0, py * 2160.0]);
    let prompt = prompt.map(|prompt| (Control::Key(prompt.usable.then_some(prompt.key)), [0.0, 0.0]));
    let found = prompt.or_else(|| screens.iter().find_map(|&screen| {
        let root = word(screen).filter(|&root| byte(screen + 8) <= 1 && takes_input(root))?;
        let widget = top(word(root + 0x30).and_then(held).filter(|&widget| visible(widget))?);
        let [left, up, w, h] = bounds(base, widget)?;
        let at = [left + x * w, up + y * h];
        control_at(base, widget, at, 0)
            .or_else(|| map.then(|| category_at(base, widget, w, at).or_else(|| map_row_at(base, widget, at, 0)))?)
            .map(|control| (control, [left, w]))
    }));
    pointer::on_control(found.is_some());
    pointer::on_map_list(matches!(found, Some((Control::MapRow(_), _))));
    if let Some((control, across)) = found.filter(|_| clicked) {
        // SAFETY: the menus' live objects on their thread.
        unsafe { work(base, control, across) };
    }
    match found {
        Some((Control::Slider { from, .. }, [left, w])) if w > 0.0 => (x - (from - left - BESIDE_BAR) / w).max(0.0),
        _ => 0.0,
    }
}

/// Our page's rows that do something take Enter; the title's page has no use for the button there.
fn row_key() {
    pointer::row_key(if super::page::action_row_chosen() { KEY_ENTER } else { 0 });
}

/// When one of the title's menus was last found, and how long none is when there is none (single looks miss it).
static MENU_SEEN: AtomicU64 = AtomicU64::new(0);
const NO_MENU_MS: u64 = 300;

/// Before the interface's update: what the pointer moved onto is selected.
extern "win64" fn ui_updates(_: usize, _: usize) {
    super::rt_guards::frame();
    let base = BASE.load(Ordering::Acquire);
    if base != 0 {
        super::page::restore_row(|place| {
            let lists = shown_lists();
            let Some((list, to)) = lists.iter().find_map(|list| Some((list, place(list.rows as usize)?))) else {
                tracing::debug!(target: "pengvin_menu", rows = ?lists.iter().map(|list| list.rows).collect::<Vec<_>>(), "Pause menu: no list for the row");
                return false;
            };
            let Listed { manager, root, list, widget, .. } = *list;
            // SAFETY: the menus' live objects on their thread, the functions compared at install.
            unsafe { select(base, Hover::Row { manager, root, list, widget, row: to }) };
            true
        });
    }
    if !pointer::shown() || base == 0 {
        *HELD.lock().unwrap_or_else(|e| e.into_inner()) = None;
        return;
    }
    let Some((count, list)) = shown_screens() else {
        // The start screen is no menu of these: its options are prompts, and only a click on one does something.
        if now_ms().saturating_sub(MENU_SEEN.load(Ordering::Relaxed)) > NO_MENU_MS {
            tell_tree(base, &[]);
            let _ = controls(base, &[], pointer::moved().is_some());
            pointer::beside(prompts().len() > 1);
        }
        return;
    };
    MENU_SEEN.store(now_ms(), Ordering::Relaxed);
    let screens: Vec<usize> = (0..count).filter_map(|i| word(list + 8 * i)).collect();
    tell_tree(base, &screens);
    row_key();
    let moved = pointer::moved();
    let aside = controls(base, &screens, moved.is_some());
    if pointer::on_list() {
        let turned = pointer::take_list_wheel();
        if turned != 0 && !pointer::pressing() {
            pointer::press(if turned > 0 { KEY_UP } else { KEY_DOWN }, turned.unsigned_abs().min(4) as u8);
        }
    }
    // A slider keeps its row while it is moved, wherever the pointer goes.
    if map_open(base) && !pointer::on_list() || HELD.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
        return;
    }
    let Some([x, y]) = moved else { return };
    let x = x - aside;
    let mut best = None;
    CHOICES.store(false, Ordering::Relaxed);
    for screen in (0..count).filter_map(|i| word(list + 8 * i)) {
        let kind = byte(screen + 8);
        let Some(root) = word(screen).filter(|&root| kind <= 1 && takes_input(root)) else { continue };
        let Some(widget) = word(root + 0x30).and_then(held).filter(|&widget| visible(widget)) else { continue };
        let at = bounds(base, top(widget)).map_or([x, y], |[left, up, w, h]| [left + x * w, up + y * h]);
        search(base, kind == 1, root, root, at, 0, &mut best);
    }
    pointer::beside(best.is_none() && CHOICES.load(Ordering::Relaxed));
    if let Some((_, hover)) = best {
        // SAFETY: the menus' live objects on their thread, the functions compared at install.
        unsafe { select(base, hover) };
        row_key();
    }
}

#[repr(C)]
struct Target {
    widget: usize,
    at: [i32; 4],
}

unsafe fn select(base: usize, hover: Hover) {
    // SAFETY: as [`ui_updates`] promises.
    unsafe {
        let focus = |manager: bool, root: usize, widget: usize| {
            let (set, how) = if manager { (MANAGER_SET_FOCUS, 2) } else { (SET_FOCUS, 3) };
            let target = Target { widget, at: [-1; 4] };
            std::mem::transmute::<usize, extern "win64" fn(usize, *const Target, u32)>(base + set.0)(root, &target, how);
        };
        match hover {
            Hover::Widget { manager, root, widget } => focus(manager, root, widget),
            Hover::Row { manager, root, list, widget, row } => {
                if list != root {
                    focus(manager, root, widget);
                }
                let (now, wanted, how, process) =
                    if manager { (0x190, 0x178, 2, MANAGER_FOCUS) } else { (0x19c, 0x180, 3, FOCUS) };
                if dword(list + now) as i32 != row {
                    ((list + wanted) as *mut i32).write_volatile(row);
                    ((list + wanted + 4) as *mut i32).write_volatile(-1);
                    std::mem::transmute::<usize, extern "win64" fn(usize, u32, u8)>(base + process.0)(list, how, 1);
                }
            }
        }
    }
}

/// Puts `hook` in place of the title's call to `to` at `at`.
fn hook_call(base: usize, at: usize, to: usize, hook: usize) -> bool {
    let from = base + at + 5;
    let Ok(way) = i32::try_from((base + to) as i64 - from as i64) else { return false };
    let mut old = [0xe8; 5];
    old[1..].copy_from_slice(&way.to_le_bytes());
    // SAFETY: the bytes are compared with the call expected; the title has not started.
    match unsafe { pengvin_loader::detour::call_site(base + at, &old, hook) } {
        Ok(()) => true,
        Err(why) => {
            super::log(&format!("hook menu pointer: the call at +{at:#x} is not the one expected: {why}"));
            false
        }
    }
}

pub fn install(base: usize, cave: &mut usize) {
    BASE.store(base, Ordering::Release);
    let all = |known: &[Known]| known.iter().all(|known| known.there(base));
    let mut entry = |name: &str, known: Known, hook: unsafe extern "win64" fn(), original: &AtomicUsize| {
        hook_inline_n(name, base + known.0, known.1, hook as usize, original, cave)
    };
    // SAFETY: only its address is used; the title calls it with what it takes.
    let menu_sound = unsafe {
        std::mem::transmute::<unsafe extern "win64" fn(usize, u32, u32, usize, usize, u32) -> usize, unsafe extern "win64" fn()>(hk_menu_sound)
    };
    let menu = all(&[BOUNDS, CAN_FOCUS, MANAGER_CAN_FOCUS, LIST_WIDGET, LIST_ITEM, FOCUS, SET_FOCUS, MANAGER_FOCUS, MANAGER_SET_FOCUS, CHOOSE_TAB])
        && entry("Menus::Open", MENUS_OPEN, hk_menus_open, &ORIG_MENUS_OPEN)
        && entry("Menus::Event", MENUS_EVENT, hk_menus_event, &ORIG_MENUS_EVENT)
        && entry("Ui::Update", UI_UPDATE, hk_ui_update, &ORIG_UI_UPDATE);
    let tabs = menu
        && hook_call(base, TAB_KEY_CALL, CHOOSE_TAB.0, hk_tab_key as *const () as usize)
        && entry("Menu sound", MENU_SOUND, menu_sound, &ORIG_MENU_SOUND);
    let prompts = all(&[NUMBER_OF])
        && entry("Prompt::Update", PROMPT, hk_prompt, &ORIG_PROMPT)
        && rico::keyboard_events::PROMPT_DRAWN.set(prompts_drawn).is_ok();
    let map = all(&[SET_CURSOR, ADD_PAN, ZOOM_AT, TO_WORLD, SET_INTERIOR, PANNED, START_CURSOR, SHOW_CURSOR, MARK_PANNED, NOT_IDLE])
        && entry("Map::Unbind", MAP_UNBIND, hk_map_unbind, &ORIG_MAP_UNBIND)
        && entry("Map::Drop", MAP_DROP, hk_map_drop, &ORIG_MAP_DROP)
        && entry("Map::Bind", MAP_BIND, hk_map_bind, &ORIG_MAP_BIND)
        && entry("Map::Update", MAP_UPDATE, hk_map_update, &ORIG_MAP_UPDATE)
        && hook_call(base, CENTER_CALL, SET_CURSOR.0, hk_center as *const () as usize)
        && hook_call(base, MAP_CAM_CALL, MAP_CAM, hk_map_cam as *const () as usize);
    HELPERS.store(map, Ordering::Release);
    pointer::hooked(menu, map);
    super::log(&format!("menu pointer: menus {menu}, tabs {tabs}, map {map}, prompts {prompts}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_cut_off_by_its_list_is_not_taken() {
        let list = Some([100.0, 200.0, 400.0, 300.0]);
        assert!(whole([99.0, 198.5, 401.5, 40.0], list));
        assert!(!whole([100.0, 190.0, 400.0, 40.0], list));
        assert!(!whole([100.0, 470.0, 400.0, 40.0], list));
        assert!(whole([100.0, 190.0, 400.0, 40.0], None));
        assert_eq!(covers([10.0, 10.0, 5.0, 2.0], [12.0, 11.0]), Some(10.0));
        assert_eq!(covers([10.0, 10.0, 5.0, 2.0], [16.0, 11.0]), None);
    }

    #[test]
    fn a_prompt_reaches_from_its_words_to_its_key() {
        let prompt = |x: f32, y: f32, key| Prompt { at: [x, y], key, usable: true };
        let bar = [prompt(3705.0, 2044.0, b'F'), prompt(3309.0, 2044.0, 27), prompt(3087.0, 2044.0, 13)];
        let key = |all: &[Prompt], x, y| prompt_at(all, [x, y]).map(|p| p.key);
        assert_eq!(key(&bar, 3720.0, 2070.0), Some(b'F'));
        assert_eq!(key(&bar, 3450.0, 2070.0), Some(b'F'), "its words");
        assert_eq!(key(&bar, 3200.0, 2070.0), Some(27));
        assert_eq!(key(&bar, 2950.0, 2070.0), Some(13));
        assert_eq!(key(&bar, 2700.0, 2070.0), None);
        assert_eq!(key(&bar, 3720.0, 1900.0), None);
        let column = [prompt(3705.0, 2044.0, 27), prompt(3705.0, 1940.0, 13)];
        assert_eq!(key(&column, 3350.0, 1970.0), Some(13));
    }

    #[test]
    fn a_bar_goes_towards_the_pointer() {
        assert_eq!(way_to(0.9, [0.0, 10.0, 5.0]), 1);
        assert_eq!(way_to(-3.0, [0.0, 10.0, 5.0]), -1);
        assert_eq!(way_to(2.0, [0.0, 10.0, 10.0]), 0);
        assert_eq!(way_to(0.5, [1.0, 1.0, 1.0]), 0);
        assert_eq!(way_to(0.5, [0.0, 1.0, f32::NAN]), 0);
    }
}
