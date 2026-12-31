//! Pure input logic for the studio's input hooks. No Windows types, no dependencies, nothing here blocks or
//! allocates, so the hooks can call it from any game thread.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU16, AtomicU32, AtomicU64, Ordering::*};

pub const VK_SHIFT: u32 = 0x10;
pub const VK_LSHIFT: u32 = 0xA0;
pub const VK_RSHIFT: u32 = 0xA1;
pub const VK_F3: u32 = 0x72;

// ---------------------------------------------------------------- vkey -> char

/// US-layout character for a virtual key: letters, digits, space, a few punctuation marks, the numpad.
/// Caps lock is ignored (only `shift` counts). Layout-aware typing (ToUnicode) is a later step and must
/// never be called inside a hook.
const VK_BACK: u32 = 0x08;

pub fn vk_to_char(vk: u32, shift: bool) -> Option<char> {
    let c = match vk {
        0x41..=0x5A => {
            let c = (b'a' + (vk - 0x41) as u8) as char;
            if shift { c.to_ascii_uppercase() } else { c }
        }
        0x30..=0x39 => {
            if shift { b")!@#$%^&*("[(vk - 0x30) as usize] as char } else { (b'0' + (vk - 0x30) as u8) as char }
        }
        0x20 => ' ',
        0x60..=0x69 => (b'0' + (vk - 0x60) as u8) as char,
        0x6A => '*',
        0x6B => '+',
        0x6D => '-',
        0x6E => '.',
        0x6F => '/',
        0xBA => if shift { ':' } else { ';' },
        0xBB => if shift { '+' } else { '=' },
        0xBC => if shift { '<' } else { ',' },
        0xBD => if shift { '_' } else { '-' },
        0xBE => if shift { '>' } else { '.' },
        0xBF => if shift { '?' } else { '/' },
        0xC0 => if shift { '~' } else { '`' },
        0xDB => if shift { '{' } else { '[' },
        0xDC => if shift { '|' } else { '\\' },
        0xDD => if shift { '}' } else { ']' },
        0xDE => if shift { '"' } else { '\'' },
        _ => return None,
    };
    Some(c)
}

// ---------------------------------------------------------------- edge detectors

/// Rising-edge detector over a level signal (a key state, a chord).
pub struct Edge(AtomicBool);
impl Edge {
    pub const fn new() -> Edge {
        Edge(AtomicBool::new(false))
    }
    /// True exactly when `down` went from false to true since the last call.
    pub fn update(&self, down: bool) -> bool {
        let prev = self.0.swap(down, AcqRel);
        down && !prev
    }
}
impl Default for Edge {
    fn default() -> Edge {
        Edge::new()
    }
}

/// Order-sensitive rising-edge detector for a modifier + trigger chord: fires only when `modifier`
/// was already held without `trigger` on a prior sample and `trigger` is then pressed while
/// `modifier` remains held. Prevents `D-pad Left` (radio wheel) followed by `RB` (next station)
/// from triggering the `RB + D-pad Left` studio toggle.
pub struct OrderedChord(AtomicBool);
impl OrderedChord {
    pub const fn new() -> OrderedChord {
        OrderedChord(AtomicBool::new(false))
    }
    /// True on the sample `trigger` joins an already-held `modifier`.
    pub fn update(&self, modifier: bool, trigger: bool) -> bool {
        let armed = modifier && !trigger;
        let was_armed = self.0.swap(armed, AcqRel);
        was_armed && modifier && trigger
    }
}
impl Default for OrderedChord {
    fn default() -> OrderedChord {
        OrderedChord::new()
    }
}

/// XInput button masks.
pub const PAD_DPAD_DOWN: u16 = 0x0002;
pub const PAD_DPAD_LEFT: u16 = 0x0004;
pub const PAD_LB: u16 = 0x0100;
pub const PAD_RB: u16 = 0x0200;
/// SDL3 gamepad button indices (SDL_GamepadButton): left and right shoulder, d-pad down and left.
pub const SDL_BTN_LB: u32 = 9;
pub const SDL_BTN_RB: u32 = 10;
pub const SDL_BTN_DPAD_LEFT: u32 = 13;
pub const SDL_BTN_DPAD_DOWN: u32 = 12;

/// SDL3 gamepad axis indices (SDL_GamepadAxis).
pub const SDL_AXIS_LX: usize = 0;
pub const SDL_AXIS_LY: usize = 1;
pub const SDL_AXIS_RX: usize = 2;
pub const SDL_AXIS_RY: usize = 3;
pub const SDL_AXIS_LT: usize = 4;
pub const SDL_AXIS_RT: usize = 5;

/// SDL_GamepadButton index to XInput button mask, as the larp host maps them (larp-hle gameinput/sdl.rs
/// `BUTTONS`: south A, east B, west X, north Y, back and touchpad View, start Menu).
const SDL_TO_XINPUT: [(u32, u16); 15] = [
    (0, 0x1000),
    (1, 0x2000),
    (2, 0x4000),
    (3, 0x8000),
    (4, 0x0020),
    (6, 0x0010),
    (7, 0x0040),
    (8, 0x0080),
    (SDL_BTN_LB, PAD_LB),
    (SDL_BTN_RB, PAD_RB),
    (11, 0x0001),
    (SDL_BTN_DPAD_DOWN, PAD_DPAD_DOWN),
    (SDL_BTN_DPAD_LEFT, PAD_DPAD_LEFT),
    (14, 0x0008),
    (20, 0x0020),
];

/// An SDL button bit mask (bit = SDL_GamepadButton index) as an XInput button word.
pub fn sdl_to_xinput(bits: u32) -> u16 {
    SDL_TO_XINPUT.iter().filter(|&&(i, _)| bits & (1 << i) != 0).fold(0, |w, &(_, m)| w | m)
}

/// Window messages the game must not see while the studio owns the mouse. The larp host takes mouse buttons
/// from its window procedure (a latch: down sets, up clears; larp-hle gameinput/mnk.rs `note_button`) and the
/// wheel from `WM_MOUSEWHEEL`, beside the polled key state. Presses and the wheel are hidden; releases always
/// pass, so a button held when the studio opened is still released in the game. The studio itself reads the
/// mouse from raw input, so hiding these costs it nothing.
/// Key presses and typed characters the studio hides from the game while it is open (owner 2026-12-10: WASD walked
/// the character behind the menu: the host latches keys from window messages). Releases always pass, so a key held
/// when the menu opened is never stuck in the game. Alt+F4 (WM_SYSKEYDOWN of VK_F4) passes.
pub fn window_key_hidden(message: u32, wparam: usize) -> bool {
    match message {
        0x0100 | 0x0102 | 0x0106 => true, // WM_KEYDOWN, WM_CHAR, WM_SYSCHAR
        0x0104 => wparam != 0x73,          // WM_SYSKEYDOWN except F4
        _ => false,
    }
}

pub fn window_message_hidden(message: u32) -> bool {
    matches!(
        message,
        // WM_MOUSEMOVE: the larp host's menu mouse places the title menu's cursor from it, and the menu behind the
        // studio selected the item under the pointer (owner 2026-12-10)
        0x0200
            | 0x0201 | 0x0203 // WM_LBUTTONDOWN, WM_LBUTTONDBLCLK
            | 0x0204 | 0x0206 // WM_RBUTTONDOWN, WM_RBUTTONDBLCLK
            | 0x0207 | 0x0209 // WM_MBUTTONDOWN, WM_MBUTTONDBLCLK
            | 0x020B | 0x020D // WM_XBUTTONDOWN, WM_XBUTTONDBLCLK
            | 0x020A | 0x020E // WM_MOUSEWHEEL, WM_MOUSEHWHEEL
    )
}

/// Mouse buttons still held down when the studio closed. The larp host reads a button as down from its
/// window-message latch OR the polled key state (`mnk.rs`); the press itself was hidden from the latch, but the
/// polled state would report the held button at once, so a click that closed the studio would fire in the game.
/// Each such button reads as up to the game until it has really been released once.
pub struct HeldAtClose(AtomicU32);

impl HeldAtClose {
    pub const fn new() -> HeldAtClose {
        HeldAtClose(AtomicU32::new(0))
    }
    fn is_mouse_vk(vk: i32) -> bool {
        matches!(vk, 1 | 2 | 4 | 5 | 6)
    }
    /// At close: remembers which mouse buttons `down(vk)` reports held.
    pub fn capture(&self, down: impl Fn(i32) -> bool) {
        let m = [1, 2, 4, 5, 6].into_iter().filter(|&vk| down(vk)).fold(0u32, |m, vk| m | 1 << vk);
        self.0.store(m, Release);
    }
    pub fn clear(&self) {
        self.0.store(0, Release);
    }
    /// Whether the game may see `vk` as down, given the real state `real_down`.
    pub fn allows_down(&self, vk: i32, real_down: bool) -> bool {
        if !Self::is_mouse_vk(vk) {
            return real_down;
        }
        let bit = 1u32 << vk;
        if self.0.load(Acquire) & bit == 0 {
            return real_down;
        }
        if !real_down {
            self.0.fetch_and(!bit, AcqRel);
        }
        false
    }
    /// For a read the real state cannot be taken from (GetKeyState: the thread's message key state, which may never
    /// have seen a press the studio hid): whether `vk` must read as up. `real_down` is asked only for a held mouse
    /// button, and a real release clears the button as in `allows_down`.
    pub fn hides(&self, vk: i32, real_down: impl FnOnce() -> bool) -> bool {
        if !Self::is_mouse_vk(vk) || self.0.load(Acquire) & 1u32 << vk == 0 {
            return false;
        }
        !self.allows_down(vk, real_down())
    }
}

/// The close/open chord on an XInput button word: RB held and D-pad left held (owner 12-12: LB + D-pad Down drew the
/// gun more than half the time, LB being the game's weapon button; RB + D-pad Down is Menyoo 4.x's pad open combo).
pub fn pad_chord(buttons: u16) -> bool {
    buttons & PAD_RB != 0 && buttons & PAD_DPAD_LEFT != 0
}
/// The same chord on an SDL button bit mask (bit = SDL_GamepadButton index).
pub fn sdl_chord(bits: u32) -> bool {
    bits & (1 << SDL_BTN_RB) != 0 && bits & (1 << SDL_BTN_DPAD_LEFT) != 0
}

// ---------------------------------------------------------------- what the hooks do with a buffer

/// What an input hook does to the game's data (the pure image of `cac_render::Verdict` for buffers).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Leave every byte alone.
    Pass,
    /// Make the buffer read as idle input.
    Neutral,
}

// ---------------------------------------------------------------- RAWINPUT layout (x64)

pub mod raw {
    use super::Action;

    /// sizeof(RAWINPUTHEADER) on x64: dwType u32, dwSize u32, hDevice ptr, wParam ptr.
    pub const HEADER: usize = 24;
    pub const OFF_TYPE: usize = 0;
    pub const OFF_SIZE: usize = 4;
    pub const TYPE_MOUSE: u32 = 0;
    pub const TYPE_KEYBOARD: u32 = 1;
    /// RAWMOUSE (after the header): usFlags u16 @0, ulButtons u32 @4 (usButtonFlags u16 @4, usButtonData u16
    /// @6), ulRawButtons u32 @8, lLastX i32 @12, lLastY i32 @16, ulExtraInformation u32 @20.
    pub const MOUSE_SIZE: usize = 24;
    pub const M_FLAGS: usize = HEADER;
    pub const M_BUTTON_FLAGS: usize = HEADER + 4;
    pub const M_BUTTON_DATA: usize = HEADER + 6;
    pub const M_RAW_BUTTONS: usize = HEADER + 8;
    pub const M_LAST_X: usize = HEADER + 12;
    pub const M_LAST_Y: usize = HEADER + 16;
    /// RAWKEYBOARD (after the header): MakeCode u16 @0, Flags u16 @2, Reserved u16 @4, VKey u16 @6,
    /// Message u32 @8, ExtraInformation u32 @12.
    pub const KBD_SIZE: usize = 16;
    pub const K_MAKE: usize = HEADER;
    pub const K_FLAGS: usize = HEADER + 2;
    pub const K_VKEY: usize = HEADER + 6;

    pub const MOVE_ABSOLUTE: u16 = 0x0001;
    pub const RI_KEY_BREAK: u16 = 0x0001;
    pub const BTN_L_DOWN: u16 = 0x0001;
    pub const BTN_L_UP: u16 = 0x0002;
    pub const BTN_R_DOWN: u16 = 0x0004;
    pub const BTN_R_UP: u16 = 0x0008;
    pub const BTN_M_DOWN: u16 = 0x0010;
    pub const BTN_M_UP: u16 = 0x0020;
    pub const BTN_WHEEL: u16 = 0x0400;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum RawEvent {
        /// `buttons` is usButtonFlags; `wheel` is the signed usButtonData (120 per notch) when the wheel flag
        /// is set, else 0. `absolute` motion (pen, remote desktop) carries no usable delta.
        Mouse { dx: i32, dy: i32, buttons: u16, wheel: i16, absolute: bool },
        Key { vkey: u16, make: u16, down: bool },
    }

    fn rd16(b: &[u8], o: usize) -> u16 {
        u16::from_le_bytes([b[o], b[o + 1]])
    }
    fn rd32(b: &[u8], o: usize) -> u32 {
        u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
    }
    fn zero(b: &mut [u8], o: usize, n: usize) {
        b[o..o + n].fill(0);
    }

    /// The item's type if the buffer holds a whole mouse or keyboard item (header size field included).
    fn kind(b: &[u8]) -> Option<u32> {
        if b.len() < HEADER {
            return None;
        }
        let size = rd32(b, OFF_SIZE) as usize;
        if size > b.len() {
            return None;
        }
        match rd32(b, OFF_TYPE) {
            TYPE_MOUSE if size >= HEADER + MOUSE_SIZE => Some(TYPE_MOUSE),
            TYPE_KEYBOARD if size >= HEADER + KBD_SIZE => Some(TYPE_KEYBOARD),
            _ => None,
        }
    }

    /// Reads one RAWINPUT item (header + payload). `None` for HID items and anything malformed.
    pub fn parse(b: &[u8]) -> Option<RawEvent> {
        match kind(b)? {
            TYPE_MOUSE => {
                let flags = rd16(b, M_BUTTON_FLAGS);
                Some(RawEvent::Mouse {
                    dx: rd32(b, M_LAST_X) as i32,
                    dy: rd32(b, M_LAST_Y) as i32,
                    buttons: flags,
                    wheel: if flags & BTN_WHEEL != 0 { rd16(b, M_BUTTON_DATA) as i16 } else { 0 },
                    absolute: rd16(b, M_FLAGS) & MOVE_ABSOLUTE != 0,
                })
            }
            _ => Some(RawEvent::Key { vkey: rd16(b, K_VKEY), make: rd16(b, K_MAKE), down: rd16(b, K_FLAGS) & RI_KEY_BREAK == 0 }),
        }
    }

    /// Makes one item read as idle: mouse motion, button flags/data and raw buttons zeroed; keyboard make code,
    /// flags and vkey zeroed. Returns false (and touches nothing) for items it does not understand.
    pub fn neutralise(b: &mut [u8]) -> bool {
        match kind(b) {
            Some(TYPE_MOUSE) => {
                zero(b, M_BUTTON_FLAGS, 4);
                zero(b, M_RAW_BUTTONS, 4);
                zero(b, M_LAST_X, 8);
                true
            }
            Some(_) => {
                zero(b, K_MAKE, 2);
                zero(b, K_FLAGS, 2);
                zero(b, K_VKEY, 2);
                true
            }
            None => false,
        }
    }

    /// Applies the verdict to one item and returns what the game would have seen (read BEFORE neutralising).
    /// `Action::Pass` never modifies a byte.
    pub fn apply(b: &mut [u8], action: Action) -> Option<RawEvent> {
        let ev = parse(b);
        if action == Action::Neutral && ev.is_some() {
            neutralise(b);
        }
        ev
    }

    /// NEXTRAWINPUTBLOCK: the next item starts at the end of this one rounded up to 8 bytes (x64).
    pub fn next_offset(off: usize, size: usize) -> usize {
        (off + size + 7) & !7
    }

    /// Walks a GetRawInputBuffer result (`count` items in `b`) and applies `action` to each, calling `f` with
    /// every event. Stops quietly at anything malformed or out of the buffer.
    pub fn apply_buffer(b: &mut [u8], count: u32, action: Action, mut f: impl FnMut(RawEvent)) {
        let mut off = 0usize;
        for _ in 0..count {
            if off + HEADER > b.len() {
                break;
            }
            let size = rd32(b, off + OFF_SIZE) as usize;
            if size < HEADER || off + size > b.len() {
                break;
            }
            if let Some(ev) = apply(&mut b[off..off + size], action) {
                f(ev);
            }
            off = next_offset(off, size);
        }
    }
}

// ---------------------------------------------------------------- XINPUT layout

pub mod xinput {
    use super::Action;
    /// XINPUT_STATE: dwPacketNumber u32 @0, XINPUT_GAMEPAD @4: wButtons u16, bLeftTrigger u8 @6,
    /// bRightTrigger u8 @7, sThumbLX/LY/RX/RY i16 @8/10/12/14. Total 16.
    pub const STATE_SIZE: usize = 16;
    pub const GAMEPAD_OFF: usize = 4;

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct PadState {
        pub buttons: u16,
        pub lt: u8,
        pub rt: u8,
        pub lx: i16,
        pub ly: i16,
        pub rx: i16,
        pub ry: i16,
    }

    pub fn parse(b: &[u8]) -> Option<PadState> {
        if b.len() < STATE_SIZE {
            return None;
        }
        let i16_at = |o: usize| i16::from_le_bytes([b[o], b[o + 1]]);
        Some(PadState { buttons: u16::from_le_bytes([b[4], b[5]]), lt: b[6], rt: b[7], lx: i16_at(8), ly: i16_at(10), rx: i16_at(12), ry: i16_at(14) })
    }

    /// The gamepad part reads as idle; the packet number is kept. `Pass` modifies nothing.
    pub fn apply(b: &mut [u8], action: Action) -> Option<PadState> {
        let s = parse(b)?;
        if action == Action::Neutral {
            b[GAMEPAD_OFF..STATE_SIZE].fill(0);
        }
        Some(s)
    }
}

// ---------------------------------------------------------------- lock-free pieces of the sink

const VALID: u32 = 1 << 31;

/// Fixed-capacity ring, many producers (CAS-reserved), ONE consumer. Never blocks, never allocates. A full
/// ring drops the new item and counts it; items are never overwritten. `N` must be a power of two so the u32
/// indices wrap cleanly. Values must be below 2^31.
pub struct Ring<const N: usize> {
    slots: [AtomicU32; N],
    head: AtomicU32,
    tail: AtomicU32,
    dropped: AtomicU32,
}

impl<const N: usize> Ring<N> {
    pub const fn new() -> Ring<N> {
        Ring::starting_at(0)
    }
    /// Test hook: start the indices near the u32 wrap point.
    pub const fn starting_at(start: u32) -> Ring<N> {
        assert!(N.is_power_of_two());
        Ring { slots: [const { AtomicU32::new(0) }; N], head: AtomicU32::new(start), tail: AtomicU32::new(start), dropped: AtomicU32::new(0) }
    }
    pub fn push(&self, v: u32) -> bool {
        debug_assert!(v & VALID == 0);
        loop {
            let h = self.head.load(Acquire);
            let t = self.tail.load(Acquire);
            if h.wrapping_sub(t) as usize >= N {
                self.dropped.fetch_add(1, Relaxed);
                return false;
            }
            if self.head.compare_exchange(h, h.wrapping_add(1), AcqRel, Acquire).is_ok() {
                self.slots[h as usize & (N - 1)].store(v | VALID, Release);
                return true;
            }
        }
    }
    /// Single consumer only. `None` when empty or when the next slot is reserved but not yet written.
    pub fn pop(&self) -> Option<u32> {
        let t = self.tail.load(Acquire);
        if t == self.head.load(Acquire) {
            return None;
        }
        let v = self.slots[t as usize & (N - 1)].swap(0, AcqRel);
        if v == 0 {
            return None;
        }
        self.tail.store(t.wrapping_add(1), Release);
        Some(v & !VALID)
    }
    pub fn dropped(&self) -> u32 {
        self.dropped.load(Relaxed)
    }
    pub fn clear(&self) {
        while self.pop().is_some() {}
    }
}
impl<const N: usize> Default for Ring<N> {
    fn default() -> Ring<N> {
        Ring::new()
    }
}

fn sat_add(a: &AtomicI32, v: i32) {
    let mut cur = a.load(Relaxed);
    while let Err(next) = a.compare_exchange_weak(cur, cur.saturating_add(v), Relaxed, Relaxed) {
        cur = next;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub vk: u16,
    pub down: bool,
}

/// Routes the window's own raw mouse input (`WM_INPUT`) while the studio is open. The larp host turns its camera
/// from `WM_INPUT` in its window procedure, so the window guard reads each item first: normally it goes to the
/// studio's pointer and the game never sees it; while the RIGHT button is held the motion goes to the game (the
/// camera turns) and the pointer stays put. A right press and release with little travel between is still a right
/// click for the studio (revert / close). Only the window thread calls `route`; atomics keep it `Sync`.
pub struct RightDrag {
    held: AtomicU32,
    travel: AtomicU32,
}

/// Counts of travel (raw mouse units) below which a right press and release is a click, not a camera drag.
pub const RIGHT_CLICK_TRAVEL: u32 = 6;

impl RightDrag {
    pub const fn new() -> RightDrag {
        RightDrag { held: AtomicU32::new(0), travel: AtomicU32::new(0) }
    }

    /// The studio opened or closed: no drag is in progress.
    pub fn reset(&self) {
        self.held.store(0, Relaxed);
        self.travel.store(0, Relaxed);
    }

    pub fn dragging(&self) -> bool {
        self.held.load(Relaxed) != 0
    }

    /// One raw mouse item: what to feed the studio's sink (if anything) and whether the game should get the
    /// message (true only during a right drag). Keyboard items are not routed (`None`, pass).
    pub fn route(&self, ev: raw::RawEvent) -> (Option<raw::RawEvent>, bool) {
        let raw::RawEvent::Mouse { dx, dy, buttons, wheel, absolute } = ev else { return (None, true) };
        let r_flags = raw::BTN_R_DOWN | raw::BTN_R_UP;
        let others = buttons & !r_flags;
        if buttons & raw::BTN_R_DOWN != 0 && !self.dragging() {
            self.held.store(1, Relaxed);
            self.travel.store(0, Relaxed);
        }
        if !self.dragging() {
            // a stray release (pressed before the studio opened) is the studio's to see; everything else too
            return (Some(ev), false);
        }
        if !absolute {
            let t = dx.unsigned_abs().saturating_add(dy.unsigned_abs());
            let cur = self.travel.load(Relaxed);
            self.travel.store(cur.saturating_add(t), Relaxed);
        }
        let mut feed_buttons = others;
        if buttons & raw::BTN_R_UP != 0 {
            let travel = self.travel.load(Relaxed);
            self.reset();
            if travel < RIGHT_CLICK_TRAVEL {
                feed_buttons |= r_flags;
            }
        }
        let feed = (feed_buttons != 0 || wheel != 0).then_some(raw::RawEvent::Mouse { dx: 0, dy: 0, buttons: feed_buttons, wheel, absolute });
        (feed, true)
    }
}

impl Default for RightDrag {
    fn default() -> Self {
        Self::new()
    }
}

/// Mouse bits used by the button accumulators.
pub const BTN_LEFT: u32 = 1;
pub const BTN_RIGHT: u32 = 2;
pub const BTN_MIDDLE: u32 = 4;

/// What the UI gets per frame from the accumulators.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Drain {
    pub dx: i32,
    pub dy: i32,
    /// Wheel in raw units (120 per notch).
    pub wheel: i32,
    /// Button edges since the last drain (bit masks of BTN_*).
    pub down: u32,
    pub up: u32,
}

pub const TOGGLE_DEBOUNCE_MS: u64 = 250;
/// Minimum gap between two background polls of the open key.
pub const POLL_GAP_MS: u64 = 4;
/// Minimum gap between two fallback keyboard scans.
pub const SCAN_GAP_MS: u64 = 8;
/// A scan after a longer pause than this only takes a baseline (keys held at open raise no events).
pub const SCAN_RESET_MS: u64 = 100;
/// Raw keyboard input seen within this window means the scan fallback stays off.
pub const RAW_KBD_FRESH_MS: u64 = 1000;

/// Everything the hooks hand to the UI thread. All atomics: hooks never block. Fields of the pad state are
/// stored separately, so a reader can see a mix of two consecutive samples (harmless for a UI).
pub struct InputSink {
    dx: AtomicI32,
    dy: AtomicI32,
    wheel: AtomicI32,
    btn_down: AtomicU32,
    btn_up: AtomicU32,
    btn_held: AtomicU32,
    keys: Ring<64>,
    chars: Ring<64>,
    shift: AtomicBool,
    /// The window delivered WM_CHAR: typed text comes from it from then on (exact for any layout), not from key codes.
    wm_chars: AtomicBool,
    /// Backspace has come as a window key press: from then on it is taken only from there (the host's raw input
    /// and the rate-limited key scan can miss a quick tap; owner 2026-12-10: backspace did nothing in search).
    wm_back: AtomicBool,
    toggle: AtomicBool,
    last_toggle_ms: AtomicU64,
    f3: Edge,
    /// The key that opens and closes the menu: F3 by default; a host whose F3 is taken sets its own (`set_open_key`).
    open_vk: AtomicU32,
    chord: OrderedChord,
    /// The open chord as XInput masks: the button held first, then the rest that must join it (`set_chord`; default RB, D-pad Left; rest 0 = no chord).
    chord_first: AtomicU16,
    chord_rest: AtomicU16,
    /// The same chord from SDL's pad bits: its own edge, so the two sources never make a second edge for one press.
    chord_sdl: OrderedChord,
    last_poll_ms: AtomicU64,
    raw_kbd_ms: AtomicU64,
    /// When raw input last carried a wheel turn (u64::MAX: never): window wheel messages are then not counted twice.
    raw_wheel_ms: AtomicU64,
    /// Raw input has carried a mouse button: window button messages are not counted from then on (never twice).
    raw_buttons: AtomicBool,
    last_scan_ms: AtomicU64,
    scanning: AtomicBool,
    scan_prev: [AtomicU64; 4],
    pad_buttons: AtomicU32,
    pad_triggers: AtomicU32,
    pad_left: AtomicU32,
    pad_right: AtomicU32,
    sdl_buttons: AtomicU32,
    /// SDL buttons that went down since the studio last took them: a tap shorter than one studio tick still counts.
    sdl_pressed: AtomicU32,
    sdl_axes: [AtomicI32; 6],
}

impl InputSink {
    pub const fn new() -> InputSink {
        InputSink {
            dx: AtomicI32::new(0),
            dy: AtomicI32::new(0),
            wheel: AtomicI32::new(0),
            btn_down: AtomicU32::new(0),
            btn_up: AtomicU32::new(0),
            btn_held: AtomicU32::new(0),
            keys: Ring::new(),
            chars: Ring::new(),
            shift: AtomicBool::new(false),
            wm_chars: AtomicBool::new(false),
            wm_back: AtomicBool::new(false),
            toggle: AtomicBool::new(false),
            last_toggle_ms: AtomicU64::new(u64::MAX),
            f3: Edge::new(),
            open_vk: AtomicU32::new(VK_F3),
            chord: OrderedChord::new(),
            chord_first: AtomicU16::new(PAD_RB),
            chord_rest: AtomicU16::new(PAD_DPAD_LEFT),
            chord_sdl: OrderedChord::new(),
            last_poll_ms: AtomicU64::new(0),
            raw_kbd_ms: AtomicU64::new(u64::MAX),
            raw_wheel_ms: AtomicU64::new(u64::MAX),
            raw_buttons: AtomicBool::new(false),
            last_scan_ms: AtomicU64::new(0),
            scanning: AtomicBool::new(false),
            scan_prev: [const { AtomicU64::new(0) }; 4],
            pad_buttons: AtomicU32::new(0),
            pad_triggers: AtomicU32::new(0),
            pad_left: AtomicU32::new(0),
            pad_right: AtomicU32::new(0),
            sdl_buttons: AtomicU32::new(0),
            sdl_pressed: AtomicU32::new(0),
            sdl_axes: [const { AtomicI32::new(0) }; 6],
        }
    }

    // ---- producers (hook side)

    pub fn add_motion(&self, dx: i32, dy: i32) {
        if dx != 0 {
            sat_add(&self.dx, dx);
        }
        if dy != 0 {
            sat_add(&self.dy, dy);
        }
    }

    fn button(&self, bit: u32, down: bool) {
        if down {
            self.btn_down.fetch_or(bit, AcqRel);
            self.btn_held.fetch_or(bit, AcqRel);
        } else {
            self.btn_up.fetch_or(bit, AcqRel);
            self.btn_held.fetch_and(!bit, AcqRel);
        }
    }

    /// A key transition from raw input or the fallback scan. Tracks shift, queues the key event and, for a
    /// press, the typed character; the open key raises the toggle request.
    pub fn feed_key(&self, vk: u32, down: bool, now_ms: u64) {
        if matches!(vk, VK_SHIFT | VK_LSHIFT | VK_RSHIFT) {
            self.shift.store(down, Release);
        }
        if vk == self.open_vk.load(Acquire) {
            self.observe_open_key(down, now_ms);
        }
        if vk == VK_BACK && self.wm_back.load(Acquire) {
            return;
        }
        self.keys.push(vk & 0xFFFF | (down as u32) << 16);
        if down && !self.wm_chars.load(Acquire) {
            if let Some(c) = vk_to_char(vk, self.shift.load(Acquire)) {
                self.chars.push(c as u32);
            }
        }
    }

    /// A WM_KEYDOWN of Backspace the window received while the studio was open: one press (and its release), and
    /// from then on the only source of Backspace.
    pub fn feed_wm_backspace(&self) {
        self.wm_back.store(true, Release);
        self.keys.push(VK_BACK | 1 << 16);
        self.keys.push(VK_BACK);
    }

    /// A WM_CHAR the window received while the studio was open (UTF-16 unit; surrogates and controls dropped).
    pub fn feed_wm_char(&self, unit: u32) {
        self.wm_chars.store(true, Release);
        if let Some(c) = char::from_u32(unit).filter(|c| !c.is_control()) {
            self.chars.push(c as u32);
        }
    }

    /// One parsed raw event (read BEFORE the buffer is neutralised).
    pub fn feed_raw(&self, ev: raw::RawEvent, now_ms: u64) {
        match ev {
            raw::RawEvent::Mouse { dx, dy, buttons, wheel, absolute } => {
                if !absolute {
                    self.add_motion(dx, dy);
                }
                for (flag, bit, down) in [
                    (raw::BTN_L_DOWN, BTN_LEFT, true),
                    (raw::BTN_L_UP, BTN_LEFT, false),
                    (raw::BTN_R_DOWN, BTN_RIGHT, true),
                    (raw::BTN_R_UP, BTN_RIGHT, false),
                    (raw::BTN_M_DOWN, BTN_MIDDLE, true),
                    (raw::BTN_M_UP, BTN_MIDDLE, false),
                ] {
                    if buttons & flag != 0 {
                        self.raw_buttons.store(true, Release);
                        self.button(bit, down);
                    }
                }
                if wheel != 0 {
                    self.raw_wheel_ms.store(now_ms, Release);
                    sat_add(&self.wheel, wheel as i32);
                }
            }
            raw::RawEvent::Key { vkey, down, .. } => {
                self.raw_kbd_ms.store(now_ms, Release);
                self.feed_key(vkey as u32, down, now_ms);
            }
        }
    }

    /// A WM_MOUSEWHEEL turn (`delta` in 1/120 notches) seen by the window guard: counted only when raw input has not
    /// carried a wheel turn in the last 500 ms (under Wine raw mouse items may carry none; owner 2026-12-10).
    pub fn wheel_message(&self, delta: i32, now_ms: u64) {
        let last = self.raw_wheel_ms.load(Acquire);
        if last == u64::MAX || now_ms.wrapping_sub(last) > 500 {
            sat_add(&self.wheel, delta);
        }
    }

    /// A left-button window message (WM_LBUTTONDOWN / WM_LBUTTONDBLCLK / WM_LBUTTONUP) seen by the window guard while
    /// the studio is open: a press or release of the studio's left button, as long as raw input has never carried a
    /// mouse button (under Wine raw mouse items may carry no buttons, as they carried no wheel: owner run 12, mouse
    /// clicks dead in the menu while the pad's A worked). Once raw input carries one, it is the only source.
    /// Returns whether it was counted.
    pub fn left_button_message(&self, message: u32) -> bool {
        if self.raw_buttons.load(Acquire) {
            return false;
        }
        match message {
            0x0201 | 0x0203 => self.button(BTN_LEFT, true),
            0x0202 => self.button(BTN_LEFT, false),
            _ => return false,
        }
        true
    }

    /// The open key's level from the REAL key state: raises the toggle request on a press.
    /// The menu's open key for this host (PengVIn: F5, its F3 is the performance HUD; owner 12-12: Shift+F3 closed
    /// the menu because F3 still raised the toggle here).
    pub fn set_open_key(&self, vk: u32) {
        self.open_vk.store(vk, Release);
    }

    /// The key now set as the open key (0 = none).
    pub fn open_vk(&self) -> u32 {
        self.open_vk.load(Acquire)
    }

    /// Sets the open chord from XInput masks: `first` is held first, `mask` is every button of the chord (`first`
    /// included). A mask with nothing besides `first` turns the pad chord off.
    pub fn set_chord(&self, first: u16, mask: u16) {
        let rest = mask & !first;
        self.chord_first.store(if rest == 0 { 0 } else { first }, Release);
        self.chord_rest.store(rest, Release);
    }

    fn chord_update(&self, edge: &OrderedChord, buttons: u16) -> bool {
        let (first, rest) = (self.chord_first.load(Acquire), self.chord_rest.load(Acquire));
        rest != 0 && edge.update(buttons & first == first, buttons & rest == rest)
    }

    pub fn observe_open_key(&self, down: bool, now_ms: u64) {
        if self.f3.update(down) {
            self.request_toggle(now_ms);
        }
    }

    /// Debounced toggle request (the worker/UI thread calls focus.open/close on `take_toggle`).
    pub fn request_toggle(&self, now_ms: u64) {
        let last = self.last_toggle_ms.load(Acquire);
        if last == u64::MAX || now_ms.wrapping_sub(last) >= TOGGLE_DEBOUNCE_MS {
            self.last_toggle_ms.store(now_ms, Release);
            self.toggle.store(true, Release);
        }
    }

    /// The pad chord from XInput buttons; true on the press edge only when RB was held before D-pad Left.
    pub fn chord_edge(&self, buttons: u16) -> bool {
        self.chord_update(&self.chord, buttons)
    }

    /// The pad chord from SDL's pad bits; true on the press edge only when RB was held before D-pad Left
    /// (its own edge: XInput and SDL disagreeing frame to frame made one press look like two, which opened and at once
    /// closed the menu, owner 2026-12-10).
    pub fn chord_edge_sdl(&self, bits: u32) -> bool {
        self.chord_update(&self.chord_sdl, sdl_to_xinput(bits))
    }

    /// The toggle debounce for a direct close: true (and the time taken) when no toggle happened in the last
    /// TOGGLE_DEBOUNCE_MS.
    pub fn close_allowed(&self, now_ms: u64) -> bool {
        let last = self.last_toggle_ms.load(Acquire);
        if last == u64::MAX || now_ms.wrapping_sub(last) >= TOGGLE_DEBOUNCE_MS {
            self.last_toggle_ms.store(now_ms, Release);
            true
        } else {
            false
        }
    }

    /// True when it is time for another background poll of the open key (rate limit shared by all hooks).
    pub fn poll_due(&self, now_ms: u64) -> bool {
        let last = self.last_poll_ms.load(Relaxed);
        if now_ms.wrapping_sub(last) >= POLL_GAP_MS {
            self.last_poll_ms.store(now_ms, Relaxed);
            true
        } else {
            false
        }
    }

    pub fn set_pad(&self, s: xinput::PadState) {
        self.pad_buttons.store(s.buttons as u32, Relaxed);
        self.pad_triggers.store(s.lt as u32 | (s.rt as u32) << 8, Relaxed);
        self.pad_left.store(s.lx as u16 as u32 | (s.ly as u16 as u32) << 16, Relaxed);
        self.pad_right.store(s.rx as u16 as u32 | (s.ry as u16 as u32) << 16, Relaxed);
    }

    /// An SDL gamepad button read (index = SDL_GamepadButton). Returns the updated bit mask.
    pub fn set_sdl_button(&self, index: i32, down: bool) -> u32 {
        if !(0..32).contains(&index) {
            return self.sdl_buttons.load(Relaxed);
        }
        let bit = 1u32 << index;
        if down {
            self.sdl_buttons.fetch_or(bit, AcqRel) | bit
        } else {
            self.sdl_buttons.fetch_and(!bit, AcqRel) & !bit
        }
    }

    /// The whole SDL button mask as the studio polled it (every open pad OR-ed). Presses are latched for
    /// `take_sdl_presses`.
    pub fn set_sdl_mask(&self, mask: u32) {
        let before = self.sdl_buttons.swap(mask, AcqRel);
        self.sdl_pressed.fetch_or(mask & !before, AcqRel);
    }

    /// The SDL presses since the last call, as XInput button bits.
    pub fn take_sdl_presses(&self) -> u16 {
        sdl_to_xinput(self.sdl_pressed.swap(0, AcqRel))
    }

    pub fn set_sdl_axis(&self, index: i32, value: i16) {
        if let Some(a) = usize::try_from(index).ok().and_then(|i| self.sdl_axes.get(i)) {
            a.store(value as i32, Relaxed);
        }
    }

    /// Fallback key source for when the game does not use raw keyboard input: compares the real key state
    /// (`down(vk)`, called for vk 1..=255) with the previous scan and feeds the transitions. Rate limited;
    /// a scan after a pause only takes a baseline. Only one scanner runs at a time.
    pub fn scan_keys(&self, now_ms: u64, down: impl Fn(u8) -> bool) {
        let last = self.last_scan_ms.load(Relaxed);
        let gap = now_ms.wrapping_sub(last);
        if gap < SCAN_GAP_MS || self.scanning.swap(true, Acquire) {
            return;
        }
        self.last_scan_ms.store(now_ms, Relaxed);
        let baseline = gap > SCAN_RESET_MS;
        for vk in 1u32..=255 {
            let (w, bit) = ((vk / 64) as usize, 1u64 << (vk % 64));
            let is_down = down(vk as u8);
            let was = self.scan_prev[w].load(Relaxed) & bit != 0;
            if is_down != was {
                if is_down {
                    self.scan_prev[w].fetch_or(bit, Relaxed);
                } else {
                    self.scan_prev[w].fetch_and(!bit, Relaxed);
                }
                // mouse buttons (vk 1..=6) are fed by raw input; the baseline raises no events
                if !baseline && vk > 6 {
                    self.feed_key(vk, is_down, now_ms);
                }
            }
        }
        self.scanning.store(false, Release);
    }

    /// True when raw keyboard input has been seen recently (then the scan fallback is not needed).
    pub fn raw_keyboard_fresh(&self, now_ms: u64) -> bool {
        let t = self.raw_kbd_ms.load(Acquire);
        t != u64::MAX && now_ms.wrapping_sub(t) < RAW_KBD_FRESH_MS
    }

    // ---- consumer (UI thread)

    pub fn drain(&self) -> Drain {
        Drain {
            dx: self.dx.swap(0, AcqRel),
            dy: self.dy.swap(0, AcqRel),
            wheel: self.wheel.swap(0, AcqRel),
            down: self.btn_down.swap(0, AcqRel),
            up: self.btn_up.swap(0, AcqRel),
        }
    }
    pub fn buttons_held(&self) -> u32 {
        self.btn_held.load(Acquire)
    }
    pub fn pop_key(&self) -> Option<KeyEvent> {
        self.keys.pop().map(|v| KeyEvent { vk: (v & 0xFFFF) as u16, down: v >> 16 & 1 != 0 })
    }
    pub fn pop_char(&self) -> Option<char> {
        self.chars.pop().and_then(char::from_u32)
    }
    pub fn shift(&self) -> bool {
        self.shift.load(Acquire)
    }
    /// True once per request.
    pub fn take_toggle(&self) -> bool {
        self.toggle.swap(false, AcqRel)
    }
    /// The pad as the studio reads it: the XInput state merged with the SDL3 gamepad state (the larp host reads
    /// the pad through SDL3, so XInputGetState may never be called). Buttons are OR-ed; each stick and trigger
    /// takes whichever source is further from rest.
    pub fn pad(&self) -> xinput::PadState {
        let (t, l, r) = (self.pad_triggers.load(Relaxed), self.pad_left.load(Relaxed), self.pad_right.load(Relaxed));
        let x = xinput::PadState {
            buttons: self.pad_buttons.load(Relaxed) as u16,
            lt: t as u8,
            rt: (t >> 8) as u8,
            lx: l as u16 as i16,
            ly: (l >> 16) as u16 as i16,
            rx: r as u16 as i16,
            ry: (r >> 16) as u16 as i16,
        };
        let a = |i: usize| self.sdl_axis(i);
        let far = |p: i16, q: i16| if q.unsigned_abs() > p.unsigned_abs() { q } else { p };
        // SDL: y is positive down, triggers 0..=32767; XInput: y is positive up, triggers 0..=255
        let up = |v: i16| v.saturating_neg();
        let trig = |v: i16| (v.max(0) as u32 * 255 / 32767) as u8;
        xinput::PadState {
            buttons: x.buttons | sdl_to_xinput(self.sdl_buttons()),
            lt: x.lt.max(trig(a(SDL_AXIS_LT))),
            rt: x.rt.max(trig(a(SDL_AXIS_RT))),
            lx: far(x.lx, a(SDL_AXIS_LX)),
            ly: far(x.ly, up(a(SDL_AXIS_LY))),
            rx: far(x.rx, a(SDL_AXIS_RX)),
            ry: far(x.ry, up(a(SDL_AXIS_RY))),
        }
    }
    pub fn sdl_buttons(&self) -> u32 {
        self.sdl_buttons.load(Relaxed)
    }
    pub fn sdl_axis(&self, index: usize) -> i16 {
        self.sdl_axes.get(index).map_or(0, |a| a.load(Relaxed) as i16)
    }
    /// Items lost to full rings (keys + chars).
    pub fn dropped(&self) -> u32 {
        self.keys.dropped().wrapping_add(self.chars.dropped())
    }
    /// Forget everything pending (the studio just opened: nothing from before it counts). Does not touch the
    /// toggle request or the open-key / chord edge state.
    pub fn clear(&self) {
        let _ = self.drain();
        self.btn_held.store(0, Release);
        self.keys.clear();
        self.chars.clear();
        self.shift.store(false, Release);
    }
}
impl Default for InputSink {
    fn default() -> InputSink {
        InputSink::new()
    }
}

// ---------------------------------------------------------------- import-slot chain repair (owner run 38)

/// Run 38 (12-11), read from the live process: the exe's GetAsyncKeyState / GetRawInputData / XInputGetState slots
/// pointed at protagonist-swap.dll, whose saved "real" functions were the same dxgi.dll addresses ours had chained to:
/// both read the slot before either wrote it, it wrote last, and our three hooks were out of the chain. The larp host
/// reads mouse buttons with GetAsyncKeyState (mnk.rs `sample`), so menu clicks reached the game as RT (Mouse1).
/// At each studio open the hook re-checks its slot: a slot not pointing at us is put in front again, chained to
/// whatever the slot held (`rechain_target`). Should that function lead back to us (a loop), the re-entered hook
/// calls the function it chained to at install instead (`chained`).
pub fn rechain_target(slot: usize, ours: usize) -> Option<usize> {
    (slot != 0 && slot != ours).then_some(slot)
}

/// The function a hook calls: `current` normally; `first` (the one chained to at install) when the hook was entered
/// again on the same thread while already running (the chain looped back to it).
pub fn chained(reentered: bool, current: usize, first: usize) -> usize {
    if reentered && first != 0 {
        first
    } else {
        current
    }
}

/// Edges of "the studio hides the mouse from the game" for the `mouse_block on|off` probe events: `set` is true only
/// when the state changed (open and close are called more than once per opening).
pub struct BlockEdge(AtomicBool);

impl BlockEdge {
    pub const fn new() -> BlockEdge {
        BlockEdge(AtomicBool::new(false))
    }
    pub fn set(&self, on: bool) -> bool {
        self.0.swap(on, AcqRel) != on
    }
}

impl Default for BlockEdge {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod chain_tests {
    use super::*;

    #[test]
    fn a_slot_that_lost_us_is_taken_back_and_ours_or_empty_is_left_alone() {
        const OURS: usize = 0x6fff_fdd5_3030;
        const PROTAG: usize = 0x6fff_f10c_f710;
        assert_eq!(rechain_target(PROTAG, OURS), Some(PROTAG), "run 38: protagonist-swap wrote last");
        assert_eq!(rechain_target(OURS, OURS), None);
        assert_eq!(rechain_target(0, OURS), None);
    }

    #[test]
    fn a_looped_chain_falls_back_to_the_install_time_function() {
        const FIRST: usize = 0x6fff_fe9a_12d0; // dxgi.dll's, what we chained to at install
        const PROTAG: usize = 0x6fff_f10c_f710;
        assert_eq!(chained(false, PROTAG, FIRST), PROTAG);
        assert_eq!(chained(true, PROTAG, FIRST), FIRST, "re-entered: the loop is cut");
        assert_eq!(chained(true, PROTAG, 0), PROTAG, "no install-time function known: unchanged");
    }

    #[test]
    fn block_edges_fire_once_per_change() {
        let e = BlockEdge::new();
        assert!(!e.set(false), "closed at start: no off event");
        assert!(e.set(true));
        assert!(!e.set(true), "a second open call: no event");
        assert!(e.set(false));
        assert!(!e.set(false), "close called twice (anim wheel, watchdog): one event");
    }
}

#[cfg(test)]
mod tests {
    use super::raw::*;
    use super::*;
    use std::sync::Arc;

    fn mouse_item(dx: i32, dy: i32, flags: u16, data: u16, abs: bool) -> Vec<u8> {
        let mut b = vec![0u8; HEADER + MOUSE_SIZE];
        b[OFF_TYPE..OFF_TYPE + 4].copy_from_slice(&TYPE_MOUSE.to_le_bytes());
        let n = b.len() as u32;
        b[OFF_SIZE..OFF_SIZE + 4].copy_from_slice(&n.to_le_bytes());
        b[8..16].copy_from_slice(&0x1234_5678u64.to_le_bytes()); // hDevice
        b[M_FLAGS..M_FLAGS + 2].copy_from_slice(&(abs as u16).to_le_bytes());
        b[M_BUTTON_FLAGS..M_BUTTON_FLAGS + 2].copy_from_slice(&flags.to_le_bytes());
        b[M_BUTTON_DATA..M_BUTTON_DATA + 2].copy_from_slice(&data.to_le_bytes());
        b[M_RAW_BUTTONS..M_RAW_BUTTONS + 4].copy_from_slice(&0xAABB_CCDDu32.to_le_bytes());
        b[M_LAST_X..M_LAST_X + 4].copy_from_slice(&dx.to_le_bytes());
        b[M_LAST_Y..M_LAST_Y + 4].copy_from_slice(&dy.to_le_bytes());
        b[HEADER + 20..HEADER + 24].copy_from_slice(&7u32.to_le_bytes()); // extra info stays
        b
    }

    fn key_item(vk: u16, make: u16, brk: bool) -> Vec<u8> {
        let mut b = vec![0u8; HEADER + KBD_SIZE];
        b[OFF_TYPE..OFF_TYPE + 4].copy_from_slice(&TYPE_KEYBOARD.to_le_bytes());
        let n = b.len() as u32;
        b[OFF_SIZE..OFF_SIZE + 4].copy_from_slice(&n.to_le_bytes());
        b[K_MAKE..K_MAKE + 2].copy_from_slice(&make.to_le_bytes());
        b[K_FLAGS..K_FLAGS + 2].copy_from_slice(&(brk as u16).to_le_bytes());
        b[K_VKEY..K_VKEY + 2].copy_from_slice(&vk.to_le_bytes());
        b[HEADER + 8..HEADER + 12].copy_from_slice(&0x100u32.to_le_bytes()); // Message
        b
    }

    #[test]
    fn vk_table() {
        assert_eq!(vk_to_char(0x41, false), Some('a'));
        assert_eq!(vk_to_char(0x5A, true), Some('Z'));
        assert_eq!(vk_to_char(0x30, false), Some('0'));
        assert_eq!(vk_to_char(0x31, true), Some('!'));
        assert_eq!(vk_to_char(0x30, true), Some(')'));
        assert_eq!(vk_to_char(0x39, true), Some('('));
        assert_eq!(vk_to_char(0x20, false), Some(' '));
        assert_eq!(vk_to_char(0xBD, false), Some('-'));
        assert_eq!(vk_to_char(0xBD, true), Some('_'));
        assert_eq!(vk_to_char(0x65, false), Some('5'));
        assert_eq!(vk_to_char(0x0D, false), None);
        assert_eq!(vk_to_char(0x08, false), None);
        assert_eq!(vk_to_char(0x72, false), None);
        for vk in 0..=0x1FFu32 {
            if let Some(c) = vk_to_char(vk, false) {
                assert!(!c.is_control());
            }
        }
    }

    #[test]
    fn open_key_edge_fires_once_per_press() {
        let e = Edge::new();
        assert!(!e.update(false));
        assert!(e.update(true));
        assert!(!e.update(true));
        assert!(!e.update(true));
        assert!(!e.update(false));
        assert!(e.update(true));
    }

    #[test]
    fn chord_detection() {
        // owner 12-12: RB + D-pad Left (beside Menyoo's RB + Right and RB + Down)
        assert!(pad_chord(PAD_RB | PAD_DPAD_LEFT));
        assert!(pad_chord(PAD_RB | PAD_DPAD_LEFT | 0x1000));
        assert!(!pad_chord(PAD_LB | PAD_DPAD_LEFT));
        assert!(!pad_chord(PAD_RB));
        assert!(!pad_chord(PAD_DPAD_LEFT));
        assert!(!pad_chord(PAD_LB | PAD_DPAD_DOWN)); // LB + down (the old chord) is not the chord
        assert!(!pad_chord(PAD_RB | PAD_DPAD_DOWN)); // RB + down is Menyoo's
        assert!(sdl_chord(1 << SDL_BTN_RB | 1 << SDL_BTN_DPAD_LEFT));
        assert!(!sdl_chord(1 << SDL_BTN_LB | 1 << SDL_BTN_DPAD_LEFT));
        assert!(!sdl_chord(1 << SDL_BTN_LB | 1 << SDL_BTN_DPAD_DOWN));
        let s = InputSink::new();
        // RB held first, then D-pad Left: fires once, does not repeat while held.
        assert!(!s.chord_edge(0));
        assert!(!s.chord_edge(PAD_RB));
        assert!(s.chord_edge(PAD_RB | PAD_DPAD_LEFT));
        assert!(!s.chord_edge(PAD_RB | PAD_DPAD_LEFT));
        // Releasing D-pad Left while keeping RB re-arms for a second press.
        assert!(!s.chord_edge(PAD_RB));
        assert!(s.chord_edge(PAD_RB | PAD_DPAD_LEFT));
        assert!(!s.chord_edge(0));

        // D-pad Left held first (radio wheel), then RB (switch station right): must NOT fire.
        assert!(!s.chord_edge(PAD_DPAD_LEFT));
        assert!(!s.chord_edge(PAD_RB | PAD_DPAD_LEFT));
        assert!(!s.chord_edge(PAD_DPAD_LEFT));
        assert!(!s.chord_edge(PAD_RB | PAD_DPAD_LEFT));
        assert!(!s.chord_edge(0));

        // Simultaneous press on the same sample without RB held first: must NOT fire.
        assert!(!s.chord_edge(PAD_RB | PAD_DPAD_LEFT));
        assert!(!s.chord_edge(0));

        // SDL path enforces the same RB-first ordering.
        let rb = 1 << SDL_BTN_RB;
        let left = 1 << SDL_BTN_DPAD_LEFT;
        assert!(!s.chord_edge_sdl(left));
        assert!(!s.chord_edge_sdl(rb | left));
        assert!(!s.chord_edge_sdl(0));
        assert!(!s.chord_edge_sdl(rb));
        assert!(s.chord_edge_sdl(rb | left));
        assert!(!s.chord_edge_sdl(rb | left));
    }

    #[test]
    fn layout_offsets_match_the_win32_structs() {
        assert_eq!(HEADER, 24);
        assert_eq!(M_BUTTON_FLAGS, 28);
        assert_eq!(M_BUTTON_DATA, 30);
        assert_eq!(M_RAW_BUTTONS, 32);
        assert_eq!(M_LAST_X, 36);
        assert_eq!(M_LAST_Y, 40);
        assert_eq!(K_MAKE, 24);
        assert_eq!(K_FLAGS, 26);
        assert_eq!(K_VKEY, 30);
        assert_eq!(HEADER + MOUSE_SIZE, 48);
        assert_eq!(HEADER + KBD_SIZE, 40);
        assert_eq!(xinput::STATE_SIZE, 16);
    }

    #[test]
    fn parse_mouse_and_key() {
        let m = mouse_item(-5, 9, BTN_L_DOWN | BTN_WHEEL, (-120i16) as u16, false);
        assert_eq!(parse(&m), Some(RawEvent::Mouse { dx: -5, dy: 9, buttons: BTN_L_DOWN | BTN_WHEEL, wheel: -120, absolute: false }));
        let m = mouse_item(1, 1, 0, 55, true); // data ignored without the wheel flag
        assert_eq!(parse(&m), Some(RawEvent::Mouse { dx: 1, dy: 1, buttons: 0, wheel: 0, absolute: true }));
        assert_eq!(parse(&key_item(0x41, 0x1E, false)), Some(RawEvent::Key { vkey: 0x41, make: 0x1E, down: true }));
        assert_eq!(parse(&key_item(0x41, 0x1E, true)), Some(RawEvent::Key { vkey: 0x41, make: 0x1E, down: false }));
    }

    #[test]
    fn malformed_items_are_ignored_and_untouched() {
        let mut short = vec![0u8; 10];
        assert_eq!(apply(&mut short, Action::Neutral), None);
        let mut m = mouse_item(3, 3, 1, 0, false);
        m.truncate(40); // size field says 48
        let before = m.clone();
        assert_eq!(apply(&mut m, Action::Neutral), None);
        assert_eq!(m, before);
        let mut hid = vec![0u8; 64];
        hid[0] = 2;
        hid[4] = 64;
        let before = hid.clone();
        assert_eq!(apply(&mut hid, Action::Neutral), None);
        assert_eq!(hid, before);
    }

    #[test]
    fn pass_modifies_nothing_byte_for_byte() {
        let mut items = vec![mouse_item(10, -10, BTN_L_DOWN | BTN_WHEEL, 120, false), key_item(0x57, 0x11, false), key_item(0x57, 0x11, true)];
        for it in &mut items {
            let before = it.clone();
            assert!(apply(it, Action::Pass).is_some());
            assert_eq!(*it, before);
        }
        // a buffered run
        let mut buf = Vec::new();
        for it in &items {
            buf.extend_from_slice(it);
            while buf.len() % 8 != 0 {
                buf.push(0xEE);
            }
        }
        let before = buf.clone();
        let mut n = 0;
        apply_buffer(&mut buf, 3, Action::Pass, |_| n += 1);
        assert_eq!(n, 3);
        assert_eq!(buf, before);
        // xinput
        let mut st = [0u8; 16];
        st[..4].copy_from_slice(&77u32.to_le_bytes());
        st[4..6].copy_from_slice(&0x1111u16.to_le_bytes());
        st[8..10].copy_from_slice(&12345i16.to_le_bytes());
        let before = st;
        assert!(xinput::apply(&mut st, Action::Pass).is_some());
        assert_eq!(st, before);
    }

    #[test]
    fn neutral_zeroes_exactly_the_input_fields() {
        let mut m = mouse_item(10, -10, BTN_L_DOWN | BTN_WHEEL, 120, false);
        let before = m.clone();
        let ev = apply(&mut m, Action::Neutral).unwrap();
        assert_eq!(ev, RawEvent::Mouse { dx: 10, dy: -10, buttons: BTN_L_DOWN | BTN_WHEEL, wheel: 120, absolute: false });
        assert_eq!(parse(&m), Some(RawEvent::Mouse { dx: 0, dy: 0, buttons: 0, wheel: 0, absolute: false }));
        for i in 0..m.len() {
            let changed = m[i] != before[i];
            let in_fields = (M_BUTTON_FLAGS..M_BUTTON_FLAGS + 8).contains(&i) || (M_LAST_X..M_LAST_Y + 4).contains(&i);
            assert!(!changed || in_fields, "byte {i} changed outside the input fields");
        }
        assert_eq!(&m[M_RAW_BUTTONS..M_RAW_BUTTONS + 4], &[0, 0, 0, 0]);
        let mut k = key_item(0x57, 0x11, false);
        let before = k.clone();
        let ev = apply(&mut k, Action::Neutral).unwrap();
        assert_eq!(ev, RawEvent::Key { vkey: 0x57, make: 0x11, down: true });
        assert_eq!(&k[K_MAKE..K_VKEY + 2], &[0u8; 8]);
        assert_eq!(&k[..K_MAKE], &before[..K_MAKE]);
        assert_eq!(&k[K_VKEY + 2..], &before[K_VKEY + 2..]); // Message and extra info stay
        let mut st = [0xFFu8; 16];
        st[..4].copy_from_slice(&9u32.to_le_bytes());
        assert!(xinput::apply(&mut st, Action::Neutral).is_some());
        assert_eq!(&st[..4], &9u32.to_le_bytes());
        assert_eq!(&st[4..], &[0u8; 12]);
        assert_eq!(xinput::parse(&st), Some(xinput::PadState::default()));
    }

    #[test]
    fn buffered_walk_uses_8_byte_alignment_and_stops_at_bad_data() {
        let items = [mouse_item(1, 2, 0, 0, false), key_item(0x41, 0x1E, false), mouse_item(3, 4, 0, 0, false)];
        let mut buf = Vec::new();
        let mut starts = Vec::new();
        for it in &items {
            starts.push(buf.len());
            buf.extend_from_slice(it);
            while buf.len() % 8 != 0 {
                buf.push(0);
            }
        }
        assert_eq!(starts, vec![0, 48, 88]);
        assert_eq!(next_offset(0, 48), 48);
        assert_eq!(next_offset(48, 40), 88);
        assert_eq!(next_offset(0, 41), 48);
        let mut evs = Vec::new();
        let mut copy = buf.clone();
        apply_buffer(&mut copy, 3, Action::Neutral, |e| evs.push(e));
        assert_eq!(evs.len(), 3);
        assert_eq!(evs[1], RawEvent::Key { vkey: 0x41, make: 0x1E, down: true });
        for s in &starts {
            let e = parse(&copy[*s..]).unwrap();
            match e {
                RawEvent::Mouse { dx, dy, .. } => assert_eq!((dx, dy), (0, 0)),
                RawEvent::Key { vkey, .. } => assert_eq!(vkey, 0),
            }
        }
        // count larger than the data: no panic, no out-of-bounds
        let mut copy = buf.clone();
        let mut n = 0;
        apply_buffer(&mut copy, 50, Action::Neutral, |_| n += 1);
        assert_eq!(n, 3);
        // a lying size field stops the walk
        let mut copy = buf.clone();
        copy[OFF_SIZE..OFF_SIZE + 4].copy_from_slice(&9999u32.to_le_bytes());
        let mut n = 0;
        apply_buffer(&mut copy, 3, Action::Neutral, |_| n += 1);
        assert_eq!(n, 0);
    }

    #[test]
    fn sink_accumulates_and_drains() {
        let s = InputSink::new();
        s.feed_raw(parse(&mouse_item(5, -3, BTN_L_DOWN, 0, false)).unwrap(), 10);
        s.feed_raw(parse(&mouse_item(2, 2, BTN_L_UP | BTN_WHEEL, 240, false)).unwrap(), 10);
        s.feed_raw(parse(&mouse_item(100, 100, BTN_R_DOWN, 0, true)).unwrap(), 10); // absolute: no motion
        let d = s.drain();
        assert_eq!(d, Drain { dx: 7, dy: -1, wheel: 240, down: BTN_LEFT | BTN_RIGHT, up: BTN_LEFT });
        assert_eq!(s.buttons_held(), BTN_RIGHT);
        assert_eq!(s.drain(), Drain::default());
        s.add_motion(i32::MAX, 0);
        s.add_motion(1000, 0);
        assert_eq!(s.drain().dx, i32::MAX);
    }

    #[test]
    fn sink_keys_chars_shift_and_toggle() {
        let s = InputSink::new();
        s.feed_raw(RawEvent::Key { vkey: 0x48, make: 0, down: true }, 1000);
        s.feed_raw(RawEvent::Key { vkey: 0x10, make: 0x2A, down: true }, 1001);
        s.feed_raw(RawEvent::Key { vkey: 0x49, make: 0, down: true }, 1002);
        s.feed_raw(RawEvent::Key { vkey: 0x10, make: 0x2A, down: false }, 1003);
        s.feed_raw(RawEvent::Key { vkey: 0x0D, make: 0, down: true }, 1004);
        assert_eq!(s.pop_char(), Some('h'));
        assert_eq!(s.pop_char(), Some('I'));
        assert_eq!(s.pop_char(), None);
        assert_eq!(s.pop_key(), Some(KeyEvent { vk: 0x48, down: true }));
        assert_eq!(s.pop_key(), Some(KeyEvent { vk: 0x10, down: true }));
        assert!(s.raw_keyboard_fresh(1500));
        assert!(!s.raw_keyboard_fresh(5000));
        assert!(!s.take_toggle());
        // F3 press raises one toggle; debounce suppresses a bounce
        s.feed_raw(RawEvent::Key { vkey: 0x72, make: 0, down: true }, 2000);
        assert!(s.take_toggle());
        assert!(!s.take_toggle());
        s.observe_open_key(false, 2010);
        s.observe_open_key(true, 2020);
        assert!(!s.take_toggle());
        s.observe_open_key(false, 2100);
        s.observe_open_key(true, 2500);
        assert!(s.take_toggle());
    }

    #[test]
    fn ring_overflow_drops_newest_and_keeps_order() {
        let r: Ring<8> = Ring::new();
        for i in 0..11 {
            assert_eq!(r.push(i), i < 8);
        }
        assert_eq!(r.dropped(), 3);
        for i in 0..8 {
            assert_eq!(r.pop(), Some(i));
        }
        assert_eq!(r.pop(), None);
        assert!(r.push(99));
        assert_eq!(r.pop(), Some(99));
    }

    #[test]
    fn ring_wraps_the_u32_index() {
        let r: Ring<4> = Ring::starting_at(u32::MAX - 2);
        for round in 0..20u32 {
            for k in 0..3 {
                assert!(r.push(round * 10 + k));
            }
            for k in 0..3 {
                assert_eq!(r.pop(), Some(round * 10 + k));
            }
        }
        assert_eq!(r.dropped(), 0);
    }

    #[test]
    fn concurrent_producers_with_a_reader() {
        let s = Arc::new(InputSink::new());
        const PRODUCERS: u32 = 4;
        const PER: u32 = 5000;
        let mut hs = Vec::new();
        for p in 0..PRODUCERS {
            let s = s.clone();
            hs.push(std::thread::spawn(move || {
                for i in 0..PER {
                    s.feed_key(0x41 + p, i % 2 == 0, 5);
                    s.add_motion(1, 2);
                }
            }));
        }
        let (mut keys, mut dx) = (0u32, 0i64);
        let mut per = [0u32; 4];
        let finished = |hs: &Vec<std::thread::JoinHandle<()>>| hs.iter().all(|h| h.is_finished());
        loop {
            let done = finished(&hs);
            while let Some(k) = s.pop_key() {
                keys += 1;
                per[(k.vk - 0x41) as usize] += 1;
                let _ = s.pop_char();
            }
            dx += s.drain().dx as i64;
            if done {
                // producers are finished; one last drain below the join
                break;
            }
        }
        for h in hs {
            h.join().unwrap();
        }
        while let Some(_) = s.pop_key() {
            keys += 1;
        }
        dx += s.drain().dx as i64;
        let dropped = s.dropped() as u64;
        assert_eq!(dx, (PRODUCERS * PER) as i64);
        // every pushed key either arrived or was counted dropped (chars may drop too, so only bound it)
        assert!(keys as u64 <= (PRODUCERS * PER) as u64);
        assert!(keys as u64 + dropped >= (PRODUCERS * PER) as u64, "lost items: keys={keys} dropped={dropped}");
    }

    #[test]
    fn window_characters_replace_key_code_characters() {
        let s = InputSink::new();
        s.feed_key(0x52, true, 0); // R, before any WM_CHAR: from the key code
        assert_eq!(s.pop_char(), Some('r'));
        s.feed_wm_char('R' as u32);
        s.feed_key(0x41, true, 10); // A: its WM_CHAR follows, the key code adds nothing
        s.feed_wm_char('a' as u32);
        s.feed_wm_char(0x08); // backspace is a key, not text
        assert_eq!(s.pop_char(), Some('R'));
        assert_eq!(s.pop_char(), Some('a'));
        assert_eq!(s.pop_char(), None);
    }

    #[test]
    fn a_tap_between_two_studio_ticks_is_still_a_press() {
        let s = InputSink::new();
        s.set_sdl_mask(1 << 11); // D-pad up down
        s.set_sdl_mask(0); // and up again before the studio looked
        assert_eq!(s.pad().buttons & 0x1, 0);
        assert_eq!(s.take_sdl_presses() & 0x1, 0x1);
        assert_eq!(s.take_sdl_presses(), 0, "taken once");
        s.set_sdl_mask(1 << 11);
        s.set_sdl_mask(1 << 11);
        assert_eq!(s.take_sdl_presses() & 0x1, 0x1, "a held button is one press");
        assert_eq!(s.take_sdl_presses(), 0);
    }

    #[test]
    fn window_messages_hide_presses_and_wheel_never_releases() {
        // Experiment 4: a click fired the weapon and the wheel drew one while the studio was open.
        // motion too: the host's menu mouse moved the title menu's cursor behind the studio (owner 2026-12-10)
        for m in [0x0200, 0x0201, 0x0203, 0x0204, 0x0206, 0x0207, 0x0209, 0x020B, 0x020D, 0x020A, 0x020E] {
            assert!(window_message_hidden(m), "{m:#x}");
        }
        // releases, focus and keyboard messages always reach the game here (key downs: `window_key_hidden`)
        for m in [0x0202, 0x0205, 0x0208, 0x020C, 0x0008, 0x0100, 0x0101, 0x0020] {
            assert!(!window_message_hidden(m), "{m:#x}");
        }
    }

    #[test]
    fn button_held_at_close_stays_up_until_released() {
        // review BC-1: closing the studio with a click must not make the game fire until the release
        let h = HeldAtClose::new();
        h.capture(|vk| vk == 1);
        assert!(!h.allows_down(1, true)); // still held after close: hidden
        assert!(h.allows_down(2, true)); // another button pressed after close: real
        assert!(h.allows_down(0x41, true)); // keys are not touched
        assert!(!h.allows_down(1, false)); // released once
        assert!(h.allows_down(1, true)); // a new press is real
        h.capture(|vk| vk == 5);
        h.clear();
        assert!(h.allows_down(5, true));
    }

    #[test]
    fn button_held_at_close_hides_the_key_state_read_too() {
        // EH r18h P2 10: the GetKeyState path honours the same held set, judged by the real state
        let h = HeldAtClose::new();
        h.capture(|vk| vk == 2);
        assert!(!h.hides(0x41, || panic!("keys never ask the real state")));
        assert!(!h.hides(1, || panic!("a button not held at close never asks")));
        assert!(h.hides(2, || true)); // still held: up
        assert!(h.hides(2, || false)); // released: this read up, and cleared
        assert!(!h.hides(2, || panic!("cleared: never asks again")));
        assert!(h.allows_down(2, true)); // the async path agrees
    }

    #[test]
    fn sdl_pad_reaches_the_studio_pad() {
        // Experiment 4: the host read the pad only through SDL3 (xinput hidden calls 0), and the studio saw nothing.
        let s = InputSink::new();
        assert_eq!(s.pad(), xinput::PadState::default());
        s.set_sdl_button(0, true); // south = A
        s.set_sdl_button(12, true); // d-pad down
        s.set_sdl_button(20, true); // touchpad = View
        s.set_sdl_axis(SDL_AXIS_LY as i32, 32767); // SDL down
        s.set_sdl_axis(SDL_AXIS_RX as i32, -32768);
        s.set_sdl_axis(SDL_AXIS_RT as i32, 32767);
        let p = s.pad();
        assert_eq!(p.buttons, 0x1000 | PAD_DPAD_DOWN | 0x0020);
        assert_eq!(p.ly, -32767); // XInput up-positive
        assert_eq!(p.rx, -32768);
        assert_eq!((p.lt, p.rt), (0, 255));
        // XInput still counts, and the stronger stick wins
        s.set_pad(xinput::PadState { buttons: 0x2000, lx: 9000, ry: 100, ..Default::default() });
        s.set_sdl_axis(SDL_AXIS_RY as i32, -20000);
        let p = s.pad();
        assert_eq!(p.buttons, 0x1000 | 0x2000 | PAD_DPAD_DOWN | 0x0020);
        assert_eq!((p.lx, p.ry), (9000, 20000));
        assert_eq!(sdl_to_xinput(1 << SDL_BTN_LB | 1 << SDL_BTN_DPAD_DOWN), PAD_LB | PAD_DPAD_DOWN);
        assert!(pad_chord(sdl_to_xinput(1 << SDL_BTN_RB | 1 << SDL_BTN_DPAD_LEFT)));
    }

    #[test]
    fn scan_fallback_baseline_then_transitions() {
        let s = InputSink::new();
        let held = std::sync::atomic::AtomicU32::new(0x41);
        let down = |vk: u8| vk as u32 == held.load(Relaxed);
        s.scan_keys(1000, &down); // baseline: A already held
        assert_eq!(s.pop_key(), None);
        s.scan_keys(1003, &down); // under the rate limit
        held.store(0x42, Relaxed);
        s.scan_keys(1020, &down);
        assert_eq!(s.pop_key(), Some(KeyEvent { vk: 0x41, down: false }));
        assert_eq!(s.pop_key(), Some(KeyEvent { vk: 0x42, down: true }));
        assert_eq!(s.pop_char(), Some('b'));
        s.scan_keys(5000, &|_| false); // long pause: baseline only
        assert_eq!(s.pop_key(), None);
        assert!(s.poll_due(10_000));
        assert!(!s.poll_due(10_001));
        assert!(s.poll_due(10_004));
    }

    #[test]
    fn pad_and_sdl_state_round_trip() {
        let s = InputSink::new();
        let p = xinput::PadState { buttons: 0x1102, lt: 200, rt: 5, lx: -32768, ly: 32767, rx: -1, ry: 1234 };
        s.set_pad(p);
        assert_eq!(s.pad(), p);
        assert_eq!(s.set_sdl_button(10, true), 1 << 10);
        assert_eq!(s.set_sdl_button(13, true), 1 << 10 | 1 << 13);
        assert!(sdl_chord(s.sdl_buttons()));
        assert_eq!(s.set_sdl_button(10, false), 1 << 13);
        assert_eq!(s.set_sdl_button(99, true), 1 << 13);
        s.set_sdl_axis(1, -300);
        s.set_sdl_axis(77, 5);
        assert_eq!(s.sdl_axis(1), -300);
        assert_eq!(s.sdl_axis(77), 0);
    }

    #[test]
    fn clear_forgets_pending_input_but_not_the_toggle() {
        let s = InputSink::new();
        s.add_motion(4, 4);
        s.feed_key(0x41, true, 1);
        s.request_toggle(5);
        s.clear();
        assert_eq!(s.drain(), Drain::default());
        assert_eq!(s.pop_key(), None);
        assert_eq!(s.pop_char(), None);
        assert!(s.take_toggle());
    }
    #[test]
    fn right_drag_turns_the_game_camera_and_a_short_right_click_stays_a_click() {
        use raw::{RawEvent, BTN_L_DOWN, BTN_R_DOWN, BTN_R_UP};
        let m = |dx: i32, dy: i32, buttons: u16| RawEvent::Mouse { dx, dy, buttons, wheel: 0, absolute: false };
        let d = RightDrag::new();
        // plain motion and clicks: the studio's, never the game's
        assert_eq!(d.route(m(5, 3, 0)), (Some(m(5, 3, 0)), false));
        assert_eq!(d.route(m(0, 0, BTN_L_DOWN)), (Some(m(0, 0, BTN_L_DOWN)), false));
        // a drag: the press is held back, motion goes to the game, the pointer gets nothing
        assert_eq!(d.route(m(0, 0, BTN_R_DOWN)), (None, true));
        assert!(d.dragging());
        assert_eq!(d.route(m(40, -10, 0)), (None, true));
        assert_eq!(d.route(m(0, 0, BTN_R_UP)), (None, true), "a long drag is no click");
        assert!(!d.dragging());
        assert_eq!(d.route(m(2, 2, 0)), (Some(m(2, 2, 0)), false));
        // a short press and release: one right click for the studio
        d.route(m(0, 0, BTN_R_DOWN));
        d.route(m(1, 1, 0));
        assert_eq!(d.route(m(0, 0, BTN_R_UP)), (Some(m(0, 0, BTN_R_DOWN | BTN_R_UP)), true));
        // other buttons during a drag still reach the studio; keyboard items pass untouched
        d.route(m(0, 0, BTN_R_DOWN));
        assert_eq!(d.route(m(9, 0, BTN_L_DOWN)), (Some(m(0, 0, BTN_L_DOWN)), true));
        d.reset();
        assert!(!d.dragging());
        assert_eq!(d.route(RawEvent::Key { vkey: 0x41, make: 0x1e, down: true }), (None, true));
        // a fed click reaches the sink as a right press and release
        let s = InputSink::new();
        s.feed_raw(m(0, 0, BTN_R_DOWN | BTN_R_UP), 1);
        let dr = s.drain();
        assert_eq!((dr.down & BTN_RIGHT, dr.up & BTN_RIGHT), (BTN_RIGHT, BTN_RIGHT));
    }

}
pub mod hostside;
pub mod shape;

#[cfg(test)]
mod wm_backspace {
    use super::*;
    #[test]
    fn window_backspace_is_one_press_and_then_the_only_source() {
        let s = InputSink::new();
        s.feed_key(0x08, true, 0); // before any window press: raw / scan count
        assert_eq!(s.pop_key(), Some(KeyEvent { vk: 0x08, down: true }));
        s.feed_wm_backspace();
        assert_eq!(s.pop_key(), Some(KeyEvent { vk: 0x08, down: true }));
        assert_eq!(s.pop_key(), Some(KeyEvent { vk: 0x08, down: false }));
        s.feed_key(0x08, true, 5); // the scan seeing the same press adds nothing
        assert_eq!(s.pop_key(), None);
        s.feed_key(0x41, true, 6);
        assert_eq!(s.pop_key().map(|k| k.vk), Some(0x41));
    }

    #[test]
    fn configured_chord_and_open_key() {
        let s = InputSink::new();
        assert_eq!(s.open_vk(), VK_F3);
        s.set_chord(PAD_LB, PAD_LB | 0x0001);
        assert!(!s.chord_edge(PAD_RB | PAD_DPAD_LEFT));
        assert!(!s.chord_edge(0));
        assert!(!s.chord_edge(PAD_LB));
        assert!(s.chord_edge(PAD_LB | 0x0001));
        assert!(!s.chord_edge(PAD_LB | 0x0001));
        assert!(!s.chord_edge(0));
        assert!(!s.chord_edge_sdl(1 << SDL_BTN_RB | 1 << SDL_BTN_DPAD_LEFT));
        assert!(!s.chord_edge_sdl(1 << SDL_BTN_LB));
        assert!(s.chord_edge_sdl(1 << SDL_BTN_LB | 1 << 11));
        // off: nothing fires
        s.set_chord(0, 0);
        assert!(!s.chord_edge(0));
        assert!(!s.chord_edge(PAD_RB | PAD_DPAD_LEFT));
        s.set_open_key(0x75);
        assert_eq!(s.open_vk(), 0x75);
    }

    #[test]
    fn left_button_messages_click_until_raw_input_carries_buttons() {
        let s = InputSink::new();
        // Wine: raw items without buttons; the window's messages make the click
        assert!(s.left_button_message(0x0201));
        let d = s.drain();
        assert!(d.down & BTN_LEFT != 0 && s.buttons_held() & BTN_LEFT != 0);
        assert!(s.left_button_message(0x0202));
        assert!(s.drain().up & BTN_LEFT != 0 && s.buttons_held() & BTN_LEFT == 0);
        assert!(!s.left_button_message(0x0204), "not a left-button message");
        // raw input carries a button: from then on the messages are not counted (a click is never made twice)
        s.feed_raw(raw::RawEvent::Mouse { dx: 0, dy: 0, buttons: raw::BTN_L_DOWN, wheel: 0, absolute: false }, 10);
        assert!(!s.left_button_message(0x0201));
        assert!(!s.left_button_message(0x0202));
        assert!(s.buttons_held() & BTN_LEFT != 0, "the message's release did not undo raw input's press");
    }
}
