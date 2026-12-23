//! `gameinput.dll`: input devices from the host. Gamepads (host slots 0-3)
//! come from SDL3 when its DLL is there and starts (`sdl`: XInput's pads
//! and the DualShock 4 and DualSense too), else from XInput (`host`);
//! while none is connected, the keyboard drives one
//! stand-in gamepad. The keyboard is a device of its own
//! too. A poll thread turns host state into readings (a new one per change)
//! and runs device callbacks on connect and disconnect. `LARP_INPUT_SCRIPT`
//! plays a script of presses on host slot 0 (`script`).
#![allow(non_snake_case)]
// Title code calls these through the objects, passing pointers the real API
// would trust.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::VecDeque;
use std::ffi::c_void;
use std::ops::Deref;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use super::xasync::{E_INVALIDARG, E_NOTIMPL};
use super::xgameruntime::{HRESULT, S_OK};
use crate::{HleExport, HleModule};

pub mod mouse;
// Controller bindings (`[controller]` in settings.ini): a button runs a menu
// action, a macro or another title button. None unless asked for.
pub mod bindings;
mod taps;
// Controller hotkeys (`LARP_PAD_HOTKEYS`, none unless asked for).
mod hotkeys;
mod playstation;
pub(crate) mod prompt_input;
mod vehicle;
mod script;
mod sdl;
mod stats;
mod timing;

/// The extra pad buttons' bits in `bindings::BUTTONS` (paddles, Guide, Share /
/// mute): seen through SDL3 or a PlayStation pad's own reports, not XInput.
pub fn extra_pad_buttons() -> u32 {
    hotkeys::EXTRA
}

/// Whether a PlayStation pad (DualSense, DualSense Edge, or DualShock 4) is connected over HID.
pub fn playstation_pad_present() -> bool {
    playstation::present()
}

/// Stops rumble and releases DualSense adaptive trigger resistance on all open
/// PlayStation pads before process exit (#875).
pub fn stop_playstation_rumble() -> bool {
    #[cfg(windows)]
    {
        playstation::stop_rumble()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Whether an XInput pad (an Xbox pad, or one a remapper shows as one) is in
/// any of the four slots right now. Asked once at start for the prompt style:
/// an empty slot can take up to ~67 ms to answer.
#[cfg(windows)]
pub fn xinput_pad_present() -> bool {
    use windows_sys::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};
    (0..4u32).any(|slot| {
        let mut state = XINPUT_STATE::default();
        // SAFETY: room for the state.
        unsafe { XInputGetState(slot, &mut state) == 0 }
    })
}

#[cfg(not(windows))]
pub fn xinput_pad_present() -> bool {
    false
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MenuPad {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub confirm: bool,
    pub back: bool,
    pub top: bool,
    pub playstation: bool,
}

fn menu_pad_from(buttons: u32, x: f32, y: f32, into: &mut MenuPad) {
    const TILT: f32 = 0.6;
    into.up |= buttons & UP != 0 || y > TILT;
    into.down |= buttons & DOWN != 0 || y < -TILT;
    into.left |= buttons & LEFT != 0 || x < -TILT;
    into.right |= buttons & RIGHT != 0 || x > TILT;
    into.confirm |= buttons & A != 0;
    into.back |= buttons & B != 0;
    into.top |= buttons & Y != 0;
}

#[cfg(windows)]
pub fn menu_pad() -> MenuPad {
    use std::sync::Mutex;
    use std::time::Instant;
    use windows_sys::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};
    static EMPTY_UNTIL: Mutex<[Option<Instant>; 4]> = Mutex::new([None; 4]);
    let mut pad = MenuPad::default();
    let now = Instant::now();
    let mut empty = EMPTY_UNTIL.lock().unwrap_or_else(|e| e.into_inner());
    for slot in 0..4usize {
        if empty[slot].is_some_and(|until| now < until) {
            continue;
        }
        let mut state = XINPUT_STATE::default();
        // SAFETY: room for the state.
        if unsafe { XInputGetState(slot as u32, &mut state) } != 0 {
            empty[slot] = Some(now + Duration::from_secs(2));
            continue;
        }
        empty[slot] = None;
        let g = state.Gamepad;
        let bit = |mask: u16, ours: u32| if g.wButtons & mask != 0 { ours } else { 0 };
        let buttons = bit(0x1, UP) | bit(0x2, DOWN) | bit(0x4, LEFT) | bit(0x8, RIGHT) | bit(0x1000, A) | bit(0x2000, B) | bit(0x8000, Y);
        menu_pad_from(buttons, f32::from(g.sThumbLX) / 32767.0, f32::from(g.sThumbLY) / 32767.0, &mut pad);
    }
    drop(empty);
    let mut others = Vec::new();
    playstation::pads_into(&mut others);
    pad.playstation = !others.is_empty();
    for (_, state) in &others {
        menu_pad_from(state.buttons, state.left_x, state.left_y, &mut pad);
    }
    pad
}

#[cfg(not(windows))]
pub fn menu_pad() -> MenuPad {
    MenuPad::default()
}

/// Installs the DualSense adaptive-trigger hook when `LARP_DS_TRIGGERS=1` is set.
pub fn install_dualsense_triggers() {
    playstation::install_hook();
}

/// The documented errors.
pub const DEVICE_DISCONNECTED: HRESULT = 0x838A_0001_u32 as i32;
pub const DEVICE_NOT_FOUND: HRESULT = 0x838A_0002_u32 as i32;
pub const READING_NOT_FOUND: HRESULT = 0x838A_0003_u32 as i32;
pub const REFERENCE_TOO_OLD: HRESULT = 0x838A_0004_u32 as i32;
const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;

/// Input kinds (bits) our devices have.
const KEYBOARD_KIND: u32 = 0x10;
const GAMEPAD_KIND: u32 = 0x4_0000;
/// Device status of a connected device: connected, input enabled.
const STATUS_CONNECTED: u32 = 0x3;
const ASYNC_ENUMERATION: u32 = 1;

/// Gamepad buttons; the title maps each bit to one of its pad buttons.
const MENU: u32 = 0x1;
const VIEW: u32 = 0x2;
const A: u32 = 0x4;
const B: u32 = 0x8;
const X: u32 = 0x10;
const Y: u32 = 0x20;
const UP: u32 = 0x40;
const DOWN: u32 = 0x80;
const LEFT: u32 = 0x100;
const RIGHT: u32 = 0x200;
const LEFT_SHOULDER: u32 = 0x400;
const RIGHT_SHOULDER: u32 = 0x800;
const LEFT_STICK: u32 = 0x1000;
const RIGHT_STICK: u32 = 0x2000;

/// Devices: host pad slots, the keyboard's stand-in pad, the keyboard.
const PADS: usize = 4;
const FALLBACK: usize = PADS;
const KEYBOARD: usize = PADS + 1;
const DEVICES: usize = PADS + 2;

/// Readings kept per device for next/previous lookups.
const HISTORY: usize = 32;
const POLL: Duration = Duration::from_millis(8);

/// A gamepad reading: triggers 0 to 1, sticks -1 to 1 (up positive).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct PadState {
    buttons: u32,
    left_trigger: f32,
    right_trigger: f32,
    left_x: f32,
    left_y: f32,
    right_x: f32,
    right_y: f32,
}

impl PadState {
    /// Whether anything on the pad is pressed or held off its rest.
    fn pressed(&self) -> bool {
        self.buttons != 0
            || [self.left_trigger, self.right_trigger, self.left_x, self.left_y, self.right_x, self.right_y]
                .iter()
                .any(|v| v.abs() > 0.25)
    }
}

/// The kind of device the player used last, for prompts that follow it
/// (`LARP_PROMPTS=auto`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LastInput {
    /// A key, a mouse button or a mouse movement.
    KeyboardMouse,
    /// A host pad read through XInput or an unclassified SDL pad.
    Pad,
    /// A DualSense or DualShock 4 read over native HID.
    PlayStationPad,
    /// A Switch Pro or paired Joy-Con identified by SDL.
    NintendoPad,
}

/// [`LastInput`] as a number; 0 until anything is used.
static LAST_INPUT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

impl LastInput {
    const fn code(self) -> u8 {
        match self {
            Self::KeyboardMouse => 1,
            Self::Pad => 2,
            Self::PlayStationPad => 3,
            Self::NintendoPad => 4,
        }
    }

    const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::KeyboardMouse),
            2 => Some(Self::Pad),
            3 => Some(Self::PlayStationPad),
            4 => Some(Self::NintendoPad),
            _ => None,
        }
    }
}

fn note_input(input: LastInput) {
    LAST_INPUT.store(input.code(), Ordering::Relaxed);
}

/// The kind of device the player used last; `None` until any is used.
pub fn last_input() -> Option<LastInput> {
    LastInput::from_code(LAST_INPUT.load(Ordering::Relaxed))
}

#[cfg(test)]
#[test]
fn each_last_device_kind_reads_back_and_nothing_used_reads_as_none() {
    for input in [LastInput::Pad, LastInput::KeyboardMouse, LastInput::PlayStationPad, LastInput::NintendoPad] {
        assert_eq!(LastInput::from_code(input.code()), Some(input));
    }
    assert_eq!(LastInput::from_code(0), None);
}

/// A pad of the host's (not the script, not the keyboard) has pressed
/// something since the start.
static HOST_PAD_USED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

struct PadActivity([AtomicU64; PADS]);

impl PadActivity {
    const fn new() -> Self { Self([const { AtomicU64::new(0) }; PADS]) }

    /// True once per physical burst, when this slot was idle.
    fn observe(&self, slot: usize, pad: &PadState, now: u64) -> bool {
        if !pad.pressed() {
            return false;
        }
        // A delayed sample must not shorten the existing priority window.
        self.0[slot].fetch_max(now.saturating_add(300_000), Ordering::Relaxed) <= now
    }

    fn gone(&self, slot: usize) { self.0[slot].store(0, Ordering::Relaxed); }

    fn maps_keys(&self, mode: mouse::ControlsMode, ever_used: bool, now: u64) -> bool {
        match mode {
            mouse::ControlsMode::Auto => !self.0.iter().any(|until| now < until.load(Ordering::Relaxed)),
            mouse::ControlsMode::Mnk => true,
            // Preserve the legacy keyboard stand-in in pad mode.
            mouse::ControlsMode::Pad => !ever_used,
        }
    }
}

static ACTIVITY: PadActivity = PadActivity::new();

/// Both packet-based backends and native HID reach this before keyboard mapping.
fn observe_host_pad(slot: usize, pad: &PadState) {
    let began = ACTIVITY.observe(slot, pad, now());
    #[cfg(windows)]
    if began {
        mouse::on_controller_gesture();
    }
    #[cfg(not(windows))]
    let _ = began;
}

fn maps_keys() -> bool {
    let mode = mouse::controls_mode();
    // LX combines real input immediately and tracks the active prompt separately.
    if prompt_input::enabled() && mode == mouse::ControlsMode::Auto {
        return true;
    }
    ACTIVITY.maps_keys(mode, HOST_PAD_USED.load(Ordering::Relaxed), now())
}

#[cfg(test)]
#[test]
fn delayed_samples_do_not_shorten_a_controller_burst() {
    let activity = PadActivity::new();
    let pressed = PadState { buttons: A, ..Default::default() };
    assert!(activity.observe(0, &pressed, 200_000));
    assert!(!activity.observe(0, &pressed, 100_000));
    assert!(!activity.maps_keys(mouse::ControlsMode::Auto, true, 499_999));
    assert!(activity.maps_keys(mouse::ControlsMode::Auto, true, 500_000));
    assert!(activity.observe(0, &pressed, 500_000));
}

#[cfg(test)]
#[test]
fn idle_or_disconnected_pads_hand_mapped_input_back_without_stealing_it_from_another_pad() {
    use mouse::ControlsMode::{Auto, Mnk, Pad};
    let activity = PadActivity::new();
    let pressed = PadState { buttons: A, ..Default::default() };
    assert!(!activity.observe(0, &PadState { left_x: 0.1, ..Default::default() }, 10));
    assert!(activity.maps_keys(Auto, false, 10));
    assert!(activity.observe(0, &pressed, 100));
    assert!(!activity.maps_keys(Auto, true, 101));
    assert!(activity.maps_keys(Mnk, true, 101));
    // Polling a held, unchanged packet renews its priority.
    assert!(!activity.observe(0, &pressed, 290_100));
    activity.observe(1, &pressed, 300_000);
    activity.gone(0);
    assert!(!activity.maps_keys(Auto, true, 599_999));
    assert!(activity.maps_keys(Auto, true, 600_000));
    activity.observe(1, &pressed, 610_000);
    activity.gone(1);
    assert!(activity.maps_keys(Auto, true, 610_001));
    assert!(!activity.maps_keys(Pad, true, 610_001));
}
/// Per host slot: the times the host's state for it changed (its packet
/// number), since the last report.
static HOST_PACKETS: [AtomicU64; PADS] = [const { AtomicU64::new(0) }; PADS];
/// Per host slot: by how much its packet number rose, since the last
/// report (above [`HOST_PACKETS`]: the host's state changed more than once
/// between two polls).
static HOST_PACKET_STEPS: [AtomicU64; PADS] = [const { AtomicU64::new(0) }; PADS];

/// What a read of a host slot with a pad feeds besides its state, for
/// either host source: the counts of its packet number ([`HOST_PACKETS`],
/// [`HOST_PACKET_STEPS`]) and a debug line per press and release.
#[derive(Default)]
struct Packets {
    /// The packet number last seen per slot.
    packet: [Option<u32>; PADS],
    /// Per slot, what was down when last read: XInput's button bits, and
    /// above them the two triggers past half way.
    down: [u32; PADS],
}

impl Packets {
    /// A read of `slot`: its packet number (a count of the host state's
    /// changes), what is down (in [`Packets::down`]'s layout), its state.
    fn read(&mut self, slot: usize, packet: u32, down: u32, pad: &PadState) {
        self.read_as(slot, packet, down, pad, LastInput::Pad);
    }

    /// Keep SDL's controller family with the input snapshot that caused it.
    fn read_as(&mut self, slot: usize, packet: u32, down: u32, pad: &PadState, input: LastInput) {
        let steps = self.packet[slot].map_or(0, |before| packet.wrapping_sub(before));
        if self.packet[slot] != Some(packet) {
            self.packet[slot] = Some(packet);
            HOST_PACKETS[slot].fetch_add(1, Ordering::Relaxed);
            HOST_PACKET_STEPS[slot].fetch_add(u64::from(steps), Ordering::Relaxed);
        }
        // A line per press and release, with the log's own time: beside
        // the kernel's time for the same event (`evtest` on the pad) it
        // gives the delay below this read.
        if down != self.down[slot] {
            tracing::debug!(
                "input edge: host slot {slot} buttons {:#06x} -> {:#06x}, triggers down (left, right) {:?} -> {:?}, \
                 packet number up {steps}",
                self.down[slot] & 0xffff,
                down & 0xffff,
                (self.down[slot] >> 16 & 1, self.down[slot] >> 17 & 1),
                (down >> 16 & 1, down >> 17 & 1),
            );
            self.down[slot] = down;
        }
        observe_host_pad(slot, pad);
        if pad.pressed() {
            note_input(input);
        }
        if !HOST_PAD_USED.load(Ordering::Relaxed) && pad.pressed() {
            HOST_PAD_USED.store(true, Ordering::Relaxed);
            tracing::debug!(slot, "input: first activity on a host pad");
        }
    }

    /// `slot` was found empty: the next pad there starts a count of its own.
    fn gone(&mut self, slot: usize) {
        if self.packet[slot].take().is_some() { ACTIVITY.gone(slot); }
    }
}

/// One key held down: scan code (0xE0xx when extended), character, key.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct KeyState {
    scan_code: u32,
    code_point: u32,
    virtual_key: u8,
    dead_key: bool,
}

const _: () = assert!(size_of::<KeyState>() == 12 && size_of::<PadState>() == 28);

/// The host's input.
trait Source: Send {
    /// The pad in host slot `slot`, `None` when the slot is empty.
    fn pad(&mut self, slot: usize) -> Option<PadState>;
    fn family(&self, _slot: usize) -> prompt_input::Family {
        prompt_input::Family::Xbox
    }
    /// Keys held down; none while the title's window lacks focus.
    fn keys(&mut self) -> Vec<KeyState>;
    /// What sets a pad's motor speeds on the host (slot; low frequency,
    /// left; high frequency, right). Apart from the source: the host's call
    /// can block, and must not hold up the readings.
    fn rumbler(&self) -> Rumbler;
}

type Rumbler = Box<dyn FnMut(usize, u16, u16) + Send>;

pub fn keyboard_mouse_enabled() -> bool {
    mouse::mnk_enabled()
}

pub fn use_title_vehicle_reference(address: usize) {
    vehicle::install(address);
}

/// `LARP_SKIP_START=1` (off unless set; off by default): the title's start screen, where it waits for A (Enter on the
/// keyboard) before it loads anything, is answered for the player. A is held
/// for [`start_press::HELD`] once every [`start_press::EVERY`] on the pads the
/// title sees (the stand-in too), from the first poll until the world is first
/// shown (`larp_gpu::world_since`), and not while the settings menu is open.
mod start_press {
    use std::sync::OnceLock;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    /// One press in every period of this length.
    pub(super) const EVERY: Duration = Duration::from_secs(2);
    /// How long each press is held: the end of each period, so the first
    /// poll is never a button already down.
    pub(super) const HELD: Duration = Duration::from_millis(200);

    /// Whether this poll presses A (read by the stand-in pad).
    pub(super) static NOW: AtomicBool = AtomicBool::new(false);

    fn asked() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| {
            let on = std::env::var_os("LARP_SKIP_START").is_some_and(|v| v == "1");
            if on {
                tracing::info!("the start screen is answered for the player: A every 2 s until the world is shown (LARP_SKIP_START=1)");
            }
            on
        })
    }

    /// Whether A is down `since` the first poll. Pure, for testing.
    pub(super) fn down(since: Duration, world_shown: bool, menu_open: bool) -> bool {
        !world_shown && !menu_open && since.as_millis() % EVERY.as_millis() >= (EVERY - HELD).as_millis()
    }

    /// Whether this poll presses A.
    pub(super) fn now(menu_open: bool) -> bool {
        static START: OnceLock<Instant> = OnceLock::new();
        asked() && down(START.get_or_init(Instant::now).elapsed(), larp_gpu::world_since().is_some(), menu_open)
    }
}

fn fallback(keys: &[KeyState], in_vehicle: bool) -> PadState {
    if mouse::mnk_enabled() {
        return mouse::mnk_pad(keys, in_vehicle);
    }
    PadState::default()
}

/// A pad with the keyboard's stand-in state on top: its buttons added, and
/// a trigger or stick the keys drive taking the keys' value while held.
fn with_keys(pad: PadState, keys: &PadState) -> PadState {
    let or = |pad: f32, key: f32| if key != 0.0 { key } else { pad };
    PadState {
        buttons: pad.buttons | keys.buttons,
        left_trigger: or(pad.left_trigger, keys.left_trigger),
        right_trigger: or(pad.right_trigger, keys.right_trigger),
        left_x: or(pad.left_x, keys.left_x),
        left_y: or(pad.left_y, keys.left_y),
        right_x: or(pad.right_x, keys.right_x),
        right_y: or(pad.right_y, keys.right_y),
    }
}

/// The performance panel's keys: F3 shows the small one (one line), F9 the full one; a key
/// pressed again hides its panel, the other switches to its own. Neither reaches the title.
fn perf_key(mut keys: Vec<KeyState>) -> Vec<KeyState> {
    const SMALL_KEY: u8 = 0x72;
    const FULL_KEY: u8 = 0x78;
    static HELD: [std::sync::atomic::AtomicBool; 2] = [const { std::sync::atomic::AtomicBool::new(false) }; 2];
    for (i, key) in [SMALL_KEY, FULL_KEY].into_iter().enumerate() {
        let held = keys.iter().any(|k| k.virtual_key == key);
        if HELD[i].swap(held, Ordering::Relaxed) != held && held {
            if i == 0 {
                larp_gpu::overlay::perf::toggle_small();
            } else {
                larp_gpu::overlay::perf::toggle();
            }
        }
    }
    keys.retain(|k| k.virtual_key != SMALL_KEY && k.virtual_key != FULL_KEY);
    keys
}

/// The trainer's bound keys (`crate::trainer`): a press runs its option; the
/// title is not given the key. Not while the F10 menu is open (it reads them).
fn trainer_keys(mut keys: Vec<KeyState>) -> Vec<KeyState> {
    if !crate::trainer::wanted() {
        return keys;
    }
    let down: Vec<u8> = keys.iter().map(|k| k.virtual_key).collect();
    let taken = crate::trainer::key_poll(&down, crate::settings::menu_open());
    if !taken.is_empty() {
        keys.retain(|k| !taken.contains(&k.virtual_key));
    }
    keys
}

/// The diagnostics keys: F7 (frame capture), F8 (pass recorder).
#[cfg(any(test, feature = "diagnostics"))]
const RECORD_KEYS: [u8; 2] = [0x76, 0x77];

/// The keys left once the diagnostics keys in use (`taken`, in the order
/// of [`RECORD_KEYS`]) are taken out.
#[cfg(any(test, feature = "diagnostics"))]
fn without_record_keys(mut keys: Vec<KeyState>, taken: [bool; 2]) -> Vec<KeyState> {
    keys.retain(|k| !RECORD_KEYS.iter().zip(taken).any(|(&key, taken)| taken && k.virtual_key == key));
    keys
}

/// Which diagnostics keys are in use, in the order of [`RECORD_KEYS`]:
/// F7 while frames are captured, F8 while the pass recorder is on.
#[cfg(any(test, feature = "diagnostics"))]
fn record_keys_taken() -> [bool; 2] {
    #[cfg(feature = "diagnostics")]
    let recorder = larp_gpu::passrec::on();
    #[cfg(not(feature = "diagnostics"))]
    let recorder = false;
    [larp_gpu::capture::on(), recorder]
}

/// Diagnostics: F7, while frames are captured (`LARP_CAPTURE`,
/// `larp_gpu::capture::on`), captures the next frame with its targets
/// (`larp_gpu::capture::key`); F8, while the pass recorder is on
/// (`larp_gpu::passrec`), starts or stops its continuous recording. The
/// title and the settings menu are not given a key taken here; a key not
/// in use stays theirs (F7 also switches the first-person view).
#[cfg(feature = "diagnostics")]
fn record_keys(keys: Vec<KeyState>) -> Vec<KeyState> {
    static HELD: [std::sync::atomic::AtomicBool; 2] = [const { std::sync::atomic::AtomicBool::new(false) }; 2];
    let taken = record_keys_taken();
    for (i, key) in RECORD_KEYS.into_iter().enumerate() {
        if !taken[i] {
            continue;
        }
        let held = keys.iter().any(|k| k.virtual_key == key);
        if HELD[i].swap(held, Ordering::Relaxed) != held && held {
            if i == 0 {
                larp_gpu::capture::key();
            } else {
                larp_gpu::passrec::key();
            }
        }
    }
    without_record_keys(keys, taken)
}

static MENU_F10_PENDING: AtomicBool = AtomicBool::new(false);

/// The window procedure queues a press even if it is released before the next poll.
pub(super) fn record_menu_f10(previously_down: bool) {
    if !previously_down {
        MENU_F10_PENDING.store(true, Ordering::Release);
    }
}

pub(super) fn clear_menu_f10() {
    MENU_F10_PENDING.store(false, Ordering::Release);
}

#[cfg(test)]
#[test]
fn lx_f10_press_survives_poll_and_focus_loss_discards_it() {
    clear_menu_f10();
    record_menu_f10(false);
    assert!(MENU_F10_PENDING.swap(false, Ordering::AcqRel));
    record_menu_f10(true);
    assert!(!MENU_F10_PENDING.swap(false, Ordering::AcqRel));
    record_menu_f10(false);
    clear_menu_f10();
    assert!(!MENU_F10_PENDING.swap(false, Ordering::AcqRel));
}

/// The settings menu's share of a poll (`crate::settings`): the actions
/// held on the host's pads and keyboard. While the menu takes the input
/// the title gets pads at rest and no keys.
fn menu_input(pads: &[Option<PadState>; PADS], keys: &[KeyState], fired: u32) -> bool {
    use crate::settings as menu;
    let (held, _pad_buttons, raw_vks) = menu_poll_state(pads, keys);
    let held = held | fired;
    let pad_pressed = pads.iter().flatten().any(PadState::pressed);
    if pad_pressed || !keys.is_empty() {
        menu::from_pad(pad_pressed && keys.is_empty());
    }
    let anything = !keys.is_empty() || pad_pressed;
    let f10_pressed = MENU_F10_PENDING.swap(false, Ordering::AcqRel);
    menu::input_with_keys(held, anything, &raw_vks, f10_pressed)
}

/// The settings-menu action bitmask, the digital pad buttons and the raw
/// keyboard virtual keys of one poll.
fn menu_poll_state(pads: &[Option<PadState>; PADS], keys: &[KeyState]) -> (u32, u32, Vec<u8>) {
    use crate::settings as menu;
    // Virtual keys: F7, the arrows, Enter, Escape, Tab, Page Up, Page Down,
    // Q and E (the tabs of the new look), Space and F (back to the default:
    // the row, the tab).
    const KEYS: [(u8, u32); 14] = [
        (0x76, menu::FIRST_PERSON),
        (0x26, menu::UP),
        (0x28, menu::DOWN),
        (0x25, menu::LEFT),
        (0x27, menu::RIGHT),
        (0x0D, menu::CONFIRM),
        (0x1B, menu::BACK),
        (0x09, menu::NEXT_PAGE),
        (0x21, menu::PREV_PAGE),
        (0x22, menu::NEXT_PAGE),
        (0x51, menu::PREV_PAGE),
        (0x45, menu::NEXT_PAGE),
        (0x20, menu::RESET),
        (0x46, menu::RESET_ALL),
    ];
    const BUTTONS: [(u32, u32); 10] = [
        (UP, menu::UP),
        (DOWN, menu::DOWN),
        (LEFT, menu::LEFT),
        (RIGHT, menu::RIGHT),
        (A, menu::CONFIRM),
        (B, menu::BACK),
        (LEFT_SHOULDER, menu::PREV_PAGE),
        (RIGHT_SHOULDER, menu::NEXT_PAGE),
        (X, menu::RESET),
        (Y, menu::RESET_ALL),
    ];
    let mut held = KEYS
        .iter()
        .filter(|(vk, _)| keys.iter().any(|k| k.virtual_key == *vk))
        .fold(0, |all, (_, action)| all | action);
    for pad in pads.iter().flatten() {
        // Controller toggle for the F10 settings menu (Issue #32):
        // View + Menu (Back+Start / Create+Options) or LB + RB + View.
        const CHORD_VIEW_MENU: u32 = VIEW | MENU;
        const CHORD_BUMPERS_VIEW: u32 = LEFT_SHOULDER | RIGHT_SHOULDER | VIEW;
        if (pad.buttons & CHORD_VIEW_MENU) == CHORD_VIEW_MENU
            || (pad.buttons & CHORD_BUMPERS_VIEW) == CHORD_BUMPERS_VIEW
        {
            held |= menu::TOGGLE;
        }
        held |= BUTTONS.iter().filter(|(bit, _)| pad.buttons & bit != 0).fold(0, |all, (_, action)| all | action);
        // The left stick as a d-pad.
        for (on, action) in [(pad.left_y > 0.5, menu::UP), (pad.left_y < -0.5, menu::DOWN), (pad.left_x < -0.5, menu::LEFT), (pad.left_x > 0.5, menu::RIGHT)] {
            if on {
                held |= action;
            }
        }
    }
    let raw_vks: Vec<u8> = keys.iter().map(|k| k.virtual_key).collect();
    let pad_buttons = pads.iter().flatten().fold(0u32, |all, p| all | p.buttons);
    (held, pad_buttons, raw_vks)
}

#[cfg(test)]
#[test]
fn f7_switches_first_person_unless_frame_capture_is_on() {
    use crate::settings as menu;
    let key = |virtual_key| KeyState { virtual_key, ..Default::default() };
    let first_person = |keys: Vec<KeyState>| menu_poll_state(&[None; PADS], &keys).0 & menu::FIRST_PERSON;
    // No capture folder, recorder off: F7 and F8 are left alone, and F7
    // reaches the first-person switch.
    let kept = without_record_keys(vec![key(0x76), key(0x77), key(b'W')], [false, false]);
    assert_eq!(kept.iter().map(|k| k.virtual_key).collect::<Vec<_>>(), [0x76, 0x77, b'W']);
    assert_eq!(first_person(kept), menu::FIRST_PERSON);
    // Capturing: F7 is the capture key's alone.
    let kept = without_record_keys(vec![key(0x76), key(0x77), key(b'W')], [true, false]);
    assert_eq!(kept.iter().map(|k| k.virtual_key).collect::<Vec<_>>(), [0x77, b'W']);
    assert_eq!(first_person(kept), 0);
    // Recorder on: only F8 is taken.
    let kept = without_record_keys(vec![key(0x76), key(0x77)], [false, true]);
    assert_eq!(kept.iter().map(|k| k.virtual_key).collect::<Vec<_>>(), [0x76]);
    // What record_keys takes: F7 only with a capture folder, so with
    // LARP_CAPTURE unset (as in CI) F7 reaches the first-person switch.
    let capturing = std::env::var_os("LARP_CAPTURE").is_some();
    assert_eq!(record_keys_taken()[0], capturing);
    if !capturing {
        assert_eq!(first_person(without_record_keys(vec![key(0x76)], record_keys_taken())), menu::FIRST_PERSON);
    }
}

#[repr(C)]
struct Table<const N: usize>([*const (); N]);
// SAFETY: function addresses only.
unsafe impl<const N: usize> Sync for Table<N> {}

/// The input object; one per hub.
#[repr(C)]
pub struct Object {
    vtable: &'static Table<22>,
    hub: *const Hub,
}

#[repr(C)]
pub struct Device {
    vtable: &'static Table<21>,
    hub: *const Hub,
    index: usize,
    info: DeviceInfo,
}

/// What a device says about itself. The title reads `id` (+0x20); the rest
/// follows the public layout and is zero where we have nothing to say.
#[repr(C)]
#[derive(Default)]
#[allow(dead_code)] // read by title code
struct DeviceInfo {
    size: u32,
    vendor: u16,
    product: u16,
    revision: u16,
    interface: u8,
    collection: u8,
    usage: [u16; 2],
    versions: [u16; 8],
    id: [u8; 32],
    root_id: [u8; 32],
    family: i32,
    capabilities: u32,
    supported_input: u32,
    rumble_motors: u32,
    /// Counts and optional detail pointers.
    rest: [u64; 26],
}

const _: () = assert!(std::mem::offset_of!(DeviceInfo, id) == 0x20);

fn kind(index: usize) -> u32 {
    if index == KEYBOARD {
        KEYBOARD_KIND
    } else {
        GAMEPAD_KIND
    }
}

impl Device {
    fn new(index: usize) -> Device {
        let mut id = [0; 32];
        id[..4].copy_from_slice(b"larp");
        id[31] = index as u8 + 1;
        let info = DeviceInfo {
            size: size_of::<DeviceInfo>() as u32,
            id,
            root_id: id,
            supported_input: kind(index),
            // Low and high frequency.
            rumble_motors: if index < PADS {
                // (Trigger motors too when Xbox impulse triggers are asked for.)
                if playstation::enabled() || crate::impulse::enabled() { 0xF } else { 0x3 }
            } else {
                0
            },
            ..Default::default()
        };
        Device {
            vtable: &DEVICE,
            hub: std::ptr::null(),
            index,
            info,
        }
    }

    fn hub(&self) -> &'static Hub {
        // SAFETY: set by `Hub::new`; hubs are never freed.
        unsafe { &*self.hub }
    }
}

#[derive(PartialEq)]
enum Value {
    Pad(PadState),
    Keys(Vec<KeyState>),
}

#[repr(C)]
pub struct Reading {
    vtable: &'static Table<25>,
    refs: AtomicU32,
    device: *const Device,
    sequence: u64,
    timestamp: u64,
    value: Value,
}

impl Reading {
    fn kind(&self) -> u32 {
        match self.value {
            Value::Pad(_) => GAMEPAD_KIND,
            Value::Keys(_) => KEYBOARD_KIND,
        }
    }
}

/// A counted reference to a reading.
struct Ref(NonNull<Reading>);

impl Ref {
    fn new(reading: Reading) -> Ref {
        Ref(NonNull::from(Box::leak(Box::new(reading))))
    }

    /// Another reference, for the title.
    fn share(&self) -> *const Reading {
        reading_add_ref(self.0.as_ptr());
        self.0.as_ptr()
    }
}

impl Deref for Ref {
    type Target = Reading;
    fn deref(&self) -> &Reading {
        // SAFETY: we hold a reference, so it is alive.
        unsafe { self.0.as_ref() }
    }
}

impl Drop for Ref {
    fn drop(&mut self) {
        reading_release(self.0.as_ptr());
    }
}

type DeviceCallback = extern "system" fn(u64, *mut c_void, *const Device, u64, u32, u32);

#[derive(Clone, Copy)]
struct Registration {
    token: u64,
    /// One device's address, or 0 for any.
    device: usize,
    kind: u32,
    status: u32,
    context: usize,
    callback: DeviceCallback,
}

impl Registration {
    fn matches(&self, devices: &[Device; DEVICES], index: usize) -> bool {
        kind(index) & self.kind != 0
            && (self.device == 0 || self.device == &devices[index] as *const Device as usize)
    }

    fn event(&self, device: usize, timestamp: u64, current: u32, previous: u32) -> Event {
        Event {
            registration: *self,
            device,
            timestamp,
            current,
            previous,
        }
    }
}

struct Event {
    registration: Registration,
    device: usize,
    timestamp: u64,
    current: u32,
    previous: u32,
}

#[derive(Default)]
struct Slot {
    connected: bool,
    sequence: u64,
    history: VecDeque<Ref>,
}

struct State {
    vehicle: vehicle::VehicleContext,
    in_vehicle: bool,
    enter_held: bool,
    mapped: bool,
    taps: [taps::Taps; FALLBACK + 1],
    slots: [Slot; DEVICES],
    callbacks: Vec<Registration>,
    /// Asynchronous enumerations, delivered by the next poll.
    pending: Vec<Event>,
    /// Device callbacks running now: token and thread.
    running: Vec<(u64, ThreadId)>,
}

pub struct Hub {
    object: Object,
    devices: [Device; DEVICES],
    /// Apart from the state: XInput can be slow, and the title reads
    /// readings every frame.
    source: Mutex<Box<dyn Source>>,
    /// Sets motor speeds on the host; taken by the rumble thread alone.
    rumbler: Mutex<Rumbler>,
    /// The motor levels the title asked for last on each pad and the rumble
    /// thread has not set yet: [`RUMBLE_SET`], the low motor's level << 16,
    /// the high's.
    rumble: [AtomicU64; PADS],
    state: Mutex<State>,
    /// A device callback returned.
    returned: Condvar,
}

fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// SAFETY: the back pointers are set before the hub is shared and never
// change; what changes sits behind the mutex or is atomic.
unsafe impl Send for Hub {}
// SAFETY: as above.
unsafe impl Sync for Hub {}

static START: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Microseconds, the clock of every timestamp we hand out.
fn now() -> u64 {
    START.elapsed().as_micros() as u64
}

fn report_timing(at: u64, update: impl FnOnce(&mut timing::Probe)) {
    if let Some(window) = timing::record(at, update) {
        tracing::info!(?window, "gameinput timing (1s; us)");
    }
}

impl Hub {
    fn new(source: Box<dyn Source>) -> &'static Hub {
        let hub = Box::into_raw(Box::new(Hub {
            object: Object {
                vtable: &INPUT,
                hub: std::ptr::null(),
            },
            devices: std::array::from_fn(Device::new),
            rumbler: Mutex::new(source.rumbler()),
            rumble: [const { AtomicU64::new(0) }; PADS],
            source: Mutex::new(source),
            state: Mutex::new(State {
                vehicle: vehicle::VehicleContext::default(),
                in_vehicle: false,
                enter_held: false,
                mapped: true,
                taps: Default::default(),
                slots: Default::default(),
                callbacks: Vec::new(),
                pending: Vec::new(),
                running: Vec::new(),
            }),
            returned: Condvar::new(),
        }));
        // SAFETY: just allocated and never freed; nothing else sees it yet.
        unsafe {
            (*hub).object.hub = hub;
            for device in &mut (*hub).devices {
                device.hub = hub;
            }
            &*hub
        }
    }

    /// A hub over the host's input, polled from now on.
    fn start(source: Box<dyn Source>) -> &'static Hub {
        let hub = Hub::new(source);
        larp_gpu::on_every_report(stats::report);
        larp_gpu::queue::on_present(stats::presented);
        hub.poll();
        std::thread::spawn(move || {
            larp_tracy::thread_name("gameinput: poll");
            super::placement::title_thread();
            loop {
                std::thread::sleep(POLL);
                hub.poll();
            }
        });
        std::thread::spawn(move || {
            larp_tracy::thread_name("gameinput: rumble");
            loop {
                std::thread::sleep(POLL);
                hub.rumble();
            }
        });
        hub
    }

    /// Sets on the host the motor levels the title asked for since the last
    /// time, the newest per pad.
    fn rumble(&self) {
        for (slot, wanted) in self.rumble.iter().enumerate() {
            let wanted = wanted.swap(0, Ordering::Relaxed);
            if wanted & RUMBLE_SET != 0 {
                (lock(&self.rumbler))(slot, (wanted >> 16) as u16, wanted as u16);
            }
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// Reads the host once; device callbacks run on the calling thread.
    fn poll(&self) {
        let started = timing::enabled().then(now);
        stats::poll_begins();
        let (pads, keys) = {
            let asked = Instant::now();
            let mut source = lock(&self.source);
            let wait = asked.elapsed();
            let mut pads: [_; PADS] = std::array::from_fn(|slot| source.pad(slot));
            // `LARP_TRAINER=1`: publish host pad buttons to Z-ROX's shared page and hold menu buttons while open.
            let all_buttons = pads.iter().flatten().fold(0u32, |b, p| b | p.buttons) & !hotkeys::OURS;
            let held_by_trainer = menu_share::exchange(all_buttons);
            if held_by_trainer != 0 {
                for pad in pads.iter_mut().flatten() {
                    pad.buttons &= !held_by_trainer;
                }
            }
            let typed = Instant::now();
            let keys = source.keys();
            if prompt_input::enabled() {
                static TRACKER: std::sync::LazyLock<Mutex<prompt_input::Tracker>> =
                    std::sync::LazyLock::new(|| Mutex::new(prompt_input::Tracker::default()));
                let labeled = std::array::from_fn(|slot| pads[slot].map(|pad| (source.family(slot), pad)));
                let active = lock(&TRACKER).observe(labeled, &keys, mouse::prompt_activity());
                if active != prompt_input::active() {
                    prompt_input::set_active(active);
                }
            }
            stats::poll_host(wait, typed.elapsed());
            (pads, keys)
        };
        let sampled = started.map(|_| now());
        #[cfg(feature = "diagnostics")]
        let keys = record_keys(keys);
        let keys = perf_key(keys);
        // The trainer's keys (F10 > Trainer) run its options, kept from the title.
        let keys = trainer_keys(keys);
        // Neutralise mapped mouse buttons as well as host keys/pads while
        // the settings overlay or pipeline prewarm owns input.
        // `LARP_PAD_HOTKEYS`: a fired combination's buttons leave the pads here.
        let mut pads = pads;
        let fired = hotkeys::apply(&mut pads);
        // Controller bindings (`[controller]` in settings.ini): a bound button leaves
        // the pads here, and what it stands for (a title button, a macro's step) goes in.
        let fired = fired | bindings::apply(&mut pads, crate::settings::menu_open());
        let blocked = menu_input(&pads, &keys, fired) || larp_gpu::pipeline::holding_input();
        #[cfg(windows)]
        if !blocked {
            mouse::retake_after_release();
        }
        // Create, the touchpad bit and the extra buttons are ours, never the title's.
        for pad in pads.iter_mut().flatten() {
            pad.buttons &= !hotkeys::OURS;
        }
        // `LARP_SKIP_START`: A pressed for the player at the start screen.
        let press = start_press::now(blocked);
        start_press::NOW.store(press, std::sync::atomic::Ordering::Relaxed);
        if press {
            for pad in pads.iter_mut().flatten() {
                pad.buttons |= A;
            }
        }
        let events = self.state().poll(&self.devices, pads, keys, blocked);
        stats::polled();
        let published = started.zip(sampled).map(|(start, sampled)| {
            let at = now();
            report_timing(at, |probe| probe.publish(start, sampled, at));
            at
        });
        self.deliver(events);
        if let Some(published) = published {
            let at = now();
            report_timing(at, |probe| probe.callback(at.saturating_sub(published)));
        }
    }

    /// Runs callbacks, never under our lock: they call back into us. One
    /// unregistered since the event was taken does not run, and
    /// `UnregisterCallback` waits for one that runs.
    fn deliver(&self, events: Vec<Event>) {
        let me = std::thread::current().id();
        for e in events {
            let r = e.registration;
            {
                let mut state = self.state();
                if !state.callbacks.iter().any(|c| c.token == r.token) {
                    continue;
                }
                state.running.push((r.token, me));
            }
            (r.callback)(
                r.token,
                r.context as *mut c_void,
                &self.devices[e.device],
                e.timestamp,
                e.current,
                e.previous,
            );
            let mut state = self.state();
            if let Some(i) = state.running.iter().position(|&x| x == (r.token, me)) {
                state.running.swap_remove(i);
            }
            self.returned.notify_all();
        }
    }

    fn index(&self, device: *const Device) -> Option<usize> {
        self.devices.iter().position(|d| std::ptr::eq(d, device))
    }
}

impl State {
    fn poll(
        &mut self,
        devices: &[Device; DEVICES],
        mut pads: [Option<PadState>; PADS],
        mut keys: Vec<KeyState>,
        blocked: bool,
    ) -> Vec<Event> {
        let now = now();
        let mut events = std::mem::take(&mut self.pending);
        if blocked {
            pads = pads.map(|p| p.map(|_| PadState::default()));
            keys.clear();
        }
        if !keys.is_empty() {
            note_input(LastInput::KeyboardMouse);
        }
        let any_pad = pads.iter().any(Option::is_some);
        let mapped = !blocked && maps_keys();
        if std::mem::replace(&mut self.mapped, mapped) != mapped {
            mouse::discard_motion();
        }
        let enter = mapped && mouse::vehicle_entry_held(&keys);
        let old = self.in_vehicle;
        let measured = self.vehicle.sample(now);
        self.in_vehicle = measured.unwrap_or(old ^ (mapped && enter && !self.enter_held));
        self.enter_held = enter;
        if self.in_vehicle != old {
            tracing::info!(in_vehicle = self.in_vehicle, native = measured.is_some(), "LX keyboard vehicle mode changed");
        }
        let typed = if mapped { fallback(&keys, self.in_vehicle) } else { PadState::default() };
        let capture = mapped && mouse::mouse_captured();
        let pressed = !blocked && start_press::NOW.load(std::sync::atomic::Ordering::Relaxed);
        let fallback = (!any_pad).then(|| PadState { buttons: if pressed { A } else { 0 }, ..PadState::default() });
        for (slot, pad) in pads.into_iter().chain([fallback]).enumerate() {
            // The keyboard also presses every connected pad: hosts list
            // pads that press nothing (a keyboard's analog-joystick
            // interface, a virtual copy of a pad), and with one listed the
            // stand-in is gone, so a title waiting on "its" pad (at its
            // start screen) never heard the keyboard.
            let keys = self.taps[slot].poll(typed, capture && pad.is_some(), now);
            let pad = pad.map(|p| with_keys(p, &keys));
            self.update(devices, slot, pad.map(Value::Pad), now, &mut events);
        }
        self.update(devices, KEYBOARD, Some(Value::Keys(keys)), now, &mut events);
        events
    }

    /// Records a device's state: a reading when it changed, callbacks when
    /// the device came or went.
    fn update(
        &mut self,
        devices: &[Device; DEVICES],
        index: usize,
        value: Option<Value>,
        now: u64,
        events: &mut Vec<Event>,
    ) {
        let slot = &mut self.slots[index];
        let was = slot.connected;
        slot.connected = value.is_some();
        if let Some(value) = value
            && (!was || slot.history.back().is_none_or(|r| r.value != value))
        {
            slot.sequence += 1;
            if let Value::Pad(pad) = &value {
                stats::changed(index, slot.sequence, now, pad);
            }
            if slot.history.len() == HISTORY {
                slot.history.pop_front();
            }
            slot.history.push_back(Ref::new(Reading {
                vtable: &READING,
                refs: AtomicU32::new(1),
                device: &devices[index],
                sequence: slot.sequence,
                timestamp: now,
                value,
            }));
        }
        if was != slot.connected {
            tracing::debug!(device = index, connected = !was, "input device: connection changed");
            let (current, previous) = if was {
                (0, STATUS_CONNECTED)
            } else {
                (STATUS_CONNECTED, 0)
            };
            events.extend(
                self.callbacks
                    .iter()
                    .filter(|r| r.matches(devices, index) && r.status & STATUS_CONNECTED != 0)
                    .map(|r| r.event(index, now, current, previous)),
            );
        }
    }
}

/// The host's input: pads from SDL when it starts, else from XInput and,
/// unless `LARP_DUALSENSE=0`, PlayStation pads over HID; the keyboard either
/// way.
fn host() -> Box<dyn Source> {
    match sdl::start() {
        Ok(sdl) => sdl,
        Err(why) => {
            let hid = playstation::mode() != playstation::Mode::Off;
            tracing::warn!("{}", no_sdl_note(hid, &why));
            Box::new(host::Host::default())
        }
    }
}

/// The log line when SDL does not start, saying which pads larp's own backend
/// reads: XInput's, and DualShock 4 / DualSense over HID when `hid`.
fn no_sdl_note(hid: bool, why: &str) -> String {
    if hid {
        format!("host pads: from XInput, and DualShock 4 / DualSense over HID: {why}")
    } else {
        format!(
            "host pads: from XInput only (LARP_DUALSENSE=0 turns off DualShock 4 / DualSense over HID): {why}"
        )
    }
}

#[cfg(test)]
#[test]
fn no_sdl_note_names_the_hid_pads_only_when_they_are_read() {
    let on = no_sdl_note(true, "SDL3.dll not loaded from X");
    assert_eq!(
        on,
        "host pads: from XInput, and DualShock 4 / DualSense over HID: SDL3.dll not loaded from X"
    );
    let off = no_sdl_note(false, "SDL3.dll not loaded from X");
    assert!(off.starts_with("host pads: from XInput only"));
    assert!(off.contains("LARP_DUALSENSE=0"));
    assert!(off.ends_with(": SDL3.dll not loaded from X"));
}

static HUB: LazyLock<&'static Hub> = LazyLock::new(|| Hub::start(script::wrap(host())));

type This = *const Object;
type Out = *mut *const c_void;

/// The DLL's only export (ordinal 1): the input object, static and shared.
pub extern "system" fn GameInputCreate(out: *mut This) -> HRESULT {
    tracing::debug!("GameInputCreate: called");
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: checked non-null; the title passes room for a pointer.
    unsafe { out.write(&HUB.object) };
    S_OK
}

fn hub(this: This) -> &'static Hub {
    // SAFETY: `this` is a hub's object; hubs are never freed.
    unsafe { &*(*this).hub }
}

/// Clears a COM out pointer and returns `hr`.
fn fail(out: Out, hr: HRESULT) -> HRESULT {
    if !out.is_null() {
        // SAFETY: checked non-null; the title passes room for a pointer.
        unsafe { out.write(std::ptr::null()) };
    }
    hr
}

/// Gives the title a reference to `reading`, or fails as with none.
fn hand(out: Out, reading: Option<&Ref>) -> HRESULT {
    match reading {
        _ if out.is_null() => E_INVALIDARG,
        Some(reading) => {
            // SAFETY: checked non-null; the title passes room for a pointer.
            unsafe { out.write(reading.share().cast()) };
            S_OK
        }
        None => fail(out, READING_NOT_FOUND),
    }
}

extern "system" fn no_interface(_: *const c_void, _iid: *const c_void, out: Out) -> HRESULT {
    tracing::warn!("input: QueryInterface not implemented");
    fail(out, E_NOINTERFACE)
}
/// The input object and devices live as long as the process.
extern "system" fn add_ref(_: *const c_void) -> u32 {
    1
}

extern "system" fn timestamp(_: This) -> u64 {
    stats::timestamp();
    now()
}

extern "system" fn current_reading(
    this: This,
    kind: u32,
    device: *const Device,
    out: Out,
) -> HRESULT {
    let hub = hub(this);
    stats::call(stats::Call::Current, hub.index(device));
    let started = timing::enabled().then(now);
    let mut state = hub.state();
    let acquired = started.map(|_| now());
    let newest = |i: usize| {
        state.slots[i]
            .history
            .back()
            .filter(|r| r.kind() & kind != 0)
    };
    let found = if device.is_null() {
        (0..DEVICES)
            .filter(|&i| state.slots[i].connected)
            .filter_map(newest)
            .max_by_key(|r| r.timestamp)
    } else {
        match hub.index(device) {
            None => return fail(out, E_INVALIDARG),
            Some(i) if !state.slots[i].connected => return fail(out, DEVICE_DISCONNECTED),
            Some(i) => newest(i),
        }
    };
    tracing::trace!(
        kind = format_args!("{kind:#x}"),
        device = ?hub.index(device),
        sequence = found.map(|r| r.sequence),
        "input: current reading"
    );
    counted(&state, hub.index(device), found, true);
    let seen = found.and_then(|r| match r.value {
        Value::Pad(p) => Some((hub.index(r.device)?, p)),
        _ => None,
    });
    let result = hand(out, found);
    if result == S_OK && let Some((slot, pad)) = seen { state.taps[slot].read(pad); }
    drop(state);
    if let Some((started, acquired)) = started.zip(acquired) {
        report_timing(now(), |probe| probe.current(started, acquired));
    }
    result
}

/// Counts what a reading call on `device` answers (`stats`).
fn counted(state: &State, device: Option<usize>, found: Option<&Ref>, current: bool) {
    match found {
        Some(r) if matches!(r.value, Value::Pad(_)) => {
            // SAFETY: our readings name one of the hub's devices.
            let index = unsafe { (*r.device).index };
            let newest = state.slots[index].sequence;
            stats::pad_reading(index, r.sequence, r.timestamp, newest, current);
        }
        Some(_) => {}
        None => stats::failed(device, false),
    }
}

/// The reading after (`forward`) or before `reference` on its device.
fn relative(
    this: This,
    reference: *const Reading,
    kind: u32,
    device: *const Device,
    out: Out,
    forward: bool,
) -> HRESULT {
    if reference.is_null() {
        return fail(out, E_INVALIDARG);
    }
    let hub = hub(this);
    // SAFETY: a reading we handed out and the title still holds.
    let reference = unsafe { &*reference };
    let call = if forward {
        stats::Call::Next
    } else {
        stats::Call::Previous
    };
    stats::call(call, hub.index(reference.device));
    // shortcut: with no device given only the reference's device is walked,
    // not every device's readings in time order; the title walks
    // only keyboard readings (one device) and the current pad's previous one.
    let Some(index) = hub.index(reference.device) else {
        return fail(out, E_INVALIDARG);
    };
    if !device.is_null() && !std::ptr::eq(device, reference.device) {
        return fail(out, E_INVALIDARG);
    }
    let state = hub.state();
    let history = &state.slots[index].history;
    let backlog = (forward && timing::enabled()).then(|| {
        history.back().map_or(0, |r| r.sequence.saturating_sub(reference.sequence))
    });
    if history
        .front()
        .is_none_or(|oldest| reference.sequence < oldest.sequence)
    {
        drop(state);
        stats::failed(Some(index), true);
        if let Some(backlog) = backlog {
            report_timing(now(), |probe| probe.next(backlog));
        }
        return fail(out, REFERENCE_TOO_OLD);
    }
    let wanted = |r: &&Ref| r.kind() & kind != 0;
    let found = if forward {
        history
            .iter()
            .filter(|r| r.sequence > reference.sequence)
            .find(wanted)
    } else {
        history
            .iter()
            .rev()
            .filter(|r| r.sequence < reference.sequence)
            .find(wanted)
    };
    counted(&state, Some(index), found, false);
    let result = hand(out, found);
    drop(state);
    if let Some(backlog) = backlog {
        report_timing(now(), |probe| probe.next(backlog));
    }
    result
}
extern "system" fn next_reading(
    this: This,
    reference: *const Reading,
    kind: u32,
    device: *const Device,
    out: Out,
) -> HRESULT {
    relative(this, reference, kind, device, out, true)
}
extern "system" fn previous_reading(
    this: This,
    reference: *const Reading,
    kind: u32,
    device: *const Device,
    out: Out,
) -> HRESULT {
    relative(this, reference, kind, device, out, false)
}
/// The device's reading at `time`, among those still kept.
extern "system" fn temporal_reading(
    this: This,
    time: u64,
    device: *const Device,
    out: Out,
) -> HRESULT {
    let hub = hub(this);
    stats::call(stats::Call::Temporal, hub.index(device));
    let Some(index) = hub.index(device) else {
        return fail(out, E_INVALIDARG);
    };
    let state = hub.state();
    let history = &state.slots[index].history;
    let found = history.iter().rev().find(|r| r.timestamp <= time);
    counted(&state, Some(index), found, false);
    hand(out, found)
}

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

fn token(out: *mut u64) -> HRESULT {
    if !out.is_null() {
        // SAFETY: checked non-null.
        unsafe { out.write(NEXT_TOKEN.fetch_add(1, Ordering::Relaxed)) };
    }
    S_OK
}

// shortcut: reading callbacks never run; the title registers none
// (it polls).
extern "system" fn register_reading(
    _: This,
    _device: *const c_void,
    _kind: u32,
    _threshold: f32,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> HRESULT {
    tracing::warn!("input: reading callbacks are never called");
    token(out)
}

/// Device callbacks run on our poll thread when a device comes or goes.
/// Enumeration reports the devices already there: blocking on the caller's
/// thread before we return (the title registers holding a lock its callback
/// takes again), asynchronous on the next poll.
extern "system" fn register_device(
    this: This,
    device: *const Device,
    kind: u32,
    status: u32,
    enumeration: u32,
    context: *mut c_void,
    callback: Option<DeviceCallback>,
    out: *mut u64,
) -> HRESULT {
    let Some(callback) = callback else {
        return E_INVALIDARG;
    };
    let hub = hub(this);
    let registration = Registration {
        token: NEXT_TOKEN.fetch_add(1, Ordering::Relaxed),
        device: device as usize,
        kind,
        status,
        context: context as usize,
        callback,
    };
    let mut found = Vec::new();
    {
        let mut state = hub.state();
        if enumeration != 0 && status & STATUS_CONNECTED != 0 {
            let now = now();
            found = (0..DEVICES)
                .filter(|&i| state.slots[i].connected && registration.matches(&hub.devices, i))
                .map(|i| registration.event(i, now, STATUS_CONNECTED, 0))
                .collect();
        }
        tracing::debug!(
            kind = format_args!("{kind:#x}"),
            enumeration,
            devices = found.len(),
            "input: device callback registered"
        );
        state.callbacks.push(registration);
        if enumeration == ASYNC_ENUMERATION {
            state.pending.append(&mut found);
        }
    }
    if !out.is_null() {
        // SAFETY: checked non-null.
        unsafe { out.write(registration.token) };
    }
    hub.deliver(found);
    S_OK
}
/// Guide button and keyboard layout callbacks: neither ever changes here.
extern "system" fn register_other(
    _: This,
    _device: *const c_void,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> HRESULT {
    token(out)
}

fn forget(this: This, token: u64) {
    let mut state = hub(this).state();
    state.callbacks.retain(|r| r.token != token);
    state.pending.retain(|e| e.registration.token != token);
}
extern "system" fn stop_callback(this: This, token: u64) {
    forget(this, token);
}
/// Stops the callback, then waits up to `timeout` µs for a call of it that
/// is running; false on time-out, or from inside that callback (it cannot
/// wait for itself), as documented. Either way it is never called again.
extern "system" fn unregister_callback(this: This, token: u64, timeout: u64) -> bool {
    forget(this, token);
    let hub = hub(this);
    let me = std::thread::current().id();
    let deadline = Instant::now().checked_add(Duration::from_micros(timeout));
    let mut state = hub.state();
    loop {
        let running = state.running.iter().filter(|r| r.0 == token);
        if running.clone().any(|r| r.1 == me) {
            return false;
        }
        if running.count() == 0 {
            return true;
        }
        state = match deadline {
            None => hub.returned.wait(state).unwrap_or_else(PoisonError::into_inner),
            Some(deadline) => {
                let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                    return false;
                };
                let waited = hub.returned.wait_timeout(state, left);
                waited.unwrap_or_else(PoisonError::into_inner).0
            }
        };
    }
}

/// Dispatcher and aggregate device: no title of ours asks for them.
extern "system" fn create_dispatcher(_: This, out: Out) -> HRESULT {
    tracing::warn!("input: dispatcher not implemented");
    fail(out, E_NOTIMPL)
}
extern "system" fn create_aggregate(_: This, _kind: u32, out: Out) -> HRESULT {
    tracing::warn!("input: aggregate device not implemented");
    fail(out, E_NOTIMPL)
}
extern "system" fn find_by_id(this: This, id: *const [u8; 32], out: Out) -> HRESULT {
    if id.is_null() || out.is_null() {
        return fail(out, E_INVALIDARG);
    }
    // SAFETY: checked non-null; the title passes a device id.
    let id = unsafe { &*id };
    match hub(this).devices.iter().find(|d| d.info.id == *id) {
        Some(device) => {
            // SAFETY: checked non-null.
            unsafe { out.write((device as *const Device).cast()) };
            S_OK
        }
        None => fail(out, DEVICE_NOT_FOUND),
    }
}
/// Lookup by object, platform handle or platform string: our devices have
/// none of these.
extern "system" fn find_device(_: This, _value: *const c_void, out: Out) -> HRESULT {
    fail(out, DEVICE_NOT_FOUND)
}
extern "system" fn enable_oem_device(
    _: This,
    _vendor: u16,
    _product: u16,
    _interface: u8,
    _collection: u8,
) -> HRESULT {
    S_OK
}
extern "system" fn set_focus_policy(_: This, _policy: u32) {}

static INPUT: Table<22> = Table([
    no_interface as *const (),        // 0x00
    add_ref as *const (),             // 0x08 AddRef
    add_ref as *const (),             // 0x10 Release
    timestamp as *const (),           // 0x18
    current_reading as *const (),     // 0x20
    next_reading as *const (),        // 0x28
    previous_reading as *const (),    // 0x30
    temporal_reading as *const (),    // 0x38
    register_reading as *const (),    // 0x40
    register_device as *const (),     // 0x48
    register_other as *const (),      // 0x50 guide button
    register_other as *const (),      // 0x58 keyboard layout
    stop_callback as *const (),       // 0x60
    unregister_callback as *const (), // 0x68
    create_dispatcher as *const (),   // 0x70
    create_aggregate as *const (),    // 0x78
    find_by_id as *const (),          // 0x80
    find_device as *const (),         // 0x88 by object
    find_device as *const (),         // 0x90 by platform handle
    find_device as *const (),         // 0x98 by platform string
    enable_oem_device as *const (),   // 0xa0
    set_focus_policy as *const (),    // 0xa8
]);

extern "system" fn device_info(this: *const Device) -> *const DeviceInfo {
    // SAFETY: one of our devices.
    unsafe { &(*this).info }
}
extern "system" fn device_status(this: *const Device) -> u32 {
    // SAFETY: one of our devices.
    let device = unsafe { &*this };
    if device.hub().state().slots[device.index].connected {
        STATUS_CONNECTED
    } else {
        0
    }
}
// shortcut: trigger motors are dropped. XInput has none; SDL drives them
// (`SDL_RumbleGamepadTriggers`) on pads that have them, and is not asked to.
// The title sends trigger levels in slot 0x50.
extern "system" fn set_rumble(this: *const Device, params: *const [f32; 4]) {
    // SAFETY: one of our devices.
    let device = unsafe { &*this };
    if device.index >= PADS {
        return;
    }
    let [low, high, left_trigger, right_trigger] = if params.is_null() {
        [0.0; 4]
    } else {
        // SAFETY: checked non-null; four motor levels.
        unsafe { *params }
    };
    if playstation::enabled() {
        playstation::set_levels(left_trigger, right_trigger);
    }
    crate::impulse::title_triggers(device.index, left_trigger, right_trigger);
    let speed = |level: f32| (level.clamp(0.0, 1.0) * f32::from(u16::MAX)) as u16;
    // The call returns at once, as the API's does: the levels are left for
    // the rumble thread, which sets the newest on the host. The title calls
    // this from its input update; the host's call can block, and under the
    // source's lock it held up the readings as well.
    let asked = Instant::now();
    let wanted = RUMBLE_SET | u64::from(speed(low)) << 16 | u64::from(speed(high));
    device.hub().rumble[device.index].store(wanted, Ordering::Relaxed);
    stats::rumble(asked.elapsed());
}

const RUMBLE_SET: u64 = 1 << 32;
extern "system" fn unsupported<const SLOT: usize>(_: *const c_void) -> HRESULT {
    tracing::warn!(
        slot = format_args!("{SLOT:#x}"),
        "input device: method not implemented"
    );
    E_NOTIMPL
}

static DEVICE: Table<21> = Table([
    no_interface as *const (),        // 0x00
    add_ref as *const (),             // 0x08 AddRef
    add_ref as *const (),             // 0x10 Release
    device_info as *const (),         // 0x18
    device_status as *const (),       // 0x20
    unsupported::<0x28> as *const (), // battery
    unsupported::<0x30> as *const (), // force feedback
    unsupported::<0x38> as *const (), //
    unsupported::<0x40> as *const (), //
    unsupported::<0x48> as *const (), // haptics
    set_rumble as *const (),          // 0x50
    unsupported::<0x58> as *const (), // input synchronization
    unsupported::<0x60> as *const (), //
    unsupported::<0x68> as *const (), // power off
    unsupported::<0x70> as *const (), // raw device access
    unsupported::<0x78> as *const (), //
    unsupported::<0x80> as *const (), //
    unsupported::<0x88> as *const (), //
    unsupported::<0x90> as *const (), //
    unsupported::<0x98> as *const (), //
    unsupported::<0xa0> as *const (), //
]);

fn reading<'a>(this: *const Reading) -> &'a Reading {
    // SAFETY: a reading we handed out and the title still holds.
    unsafe { &*this }
}
extern "system" fn reading_add_ref(this: *const Reading) -> u32 {
    reading(this).refs.fetch_add(1, Ordering::Relaxed) + 1
}
extern "system" fn reading_release(this: *const Reading) -> u32 {
    let left = reading(this).refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        // SAFETY: the last reference is gone; `Ref::new` boxed it.
        drop(unsafe { Box::from_raw(this.cast_mut()) });
    }
    left
}
extern "system" fn input_kind(this: *const Reading) -> u32 {
    reading(this).kind()
}
extern "system" fn sequence_number(this: *const Reading, kind: u32) -> u64 {
    let reading = reading(this);
    if reading.kind() & kind != 0 {
        reading.sequence
    } else {
        0
    }
}
extern "system" fn reading_timestamp(this: *const Reading) -> u64 {
    reading(this).timestamp
}
extern "system" fn reading_device(this: *const Reading, out: *mut *const Device) {
    if !out.is_null() {
        // SAFETY: checked non-null; devices need no reference.
        unsafe { out.write(reading(this).device) };
    }
}
extern "system" fn key_count(this: *const Reading) -> u32 {
    match &reading(this).value {
        Value::Keys(keys) => keys.len() as u32,
        Value::Pad(_) => 0,
    }
}
extern "system" fn key_state(this: *const Reading, count: u32, out: *mut KeyState) -> u32 {
    let Value::Keys(keys) = &reading(this).value else {
        return 0;
    };
    if out.is_null() {
        return 0;
    }
    let n = keys.len().min(count as usize);
    // SAFETY: the title passes room for `count` keys.
    unsafe { std::ptr::copy_nonoverlapping(keys.as_ptr(), out, n) };
    n as u32
}
extern "system" fn gamepad_state(this: *const Reading, out: *mut PadState) -> bool {
    match &reading(this).value {
        Value::Pad(state) if !out.is_null() => {
            // SAFETY: checked non-null.
            unsafe { out.write(*state) };
            true
        }
        _ => false,
    }
}
/// Kinds our devices do not have: no count, no state.
extern "system" fn nothing(_: *const c_void) -> usize {
    0
}

static READING: Table<25> = Table([
    no_interface as *const (),      // 0x00
    reading_add_ref as *const (),   // 0x08
    reading_release as *const (),   // 0x10
    input_kind as *const (),        // 0x18
    sequence_number as *const (),   // 0x20
    reading_timestamp as *const (), // 0x28
    reading_device as *const (),    // 0x30
    nothing as *const (),           // 0x38 raw report
    nothing as *const (),           // 0x40 controller axes, buttons, switches
    nothing as *const (),           // 0x48
    nothing as *const (),           // 0x50
    nothing as *const (),           // 0x58
    nothing as *const (),           // 0x60
    nothing as *const (),           // 0x68
    key_count as *const (),         // 0x70
    key_state as *const (),         // 0x78
    nothing as *const (),           // 0x80 mouse
    nothing as *const (),           // 0x88 touch
    nothing as *const (),           // 0x90
    nothing as *const (),           // 0x98 motion
    nothing as *const (),           // 0xa0 arcade stick
    nothing as *const (),           // 0xa8 flight stick
    gamepad_state as *const (),     // 0xb0
    nothing as *const (),           // 0xb8 racing wheel
    nothing as *const (),           // 0xc0 UI navigation
]);

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "gameinput",
        dlls: &["gameinput.dll"],
        // Titles import it by ordinal only.
        exports: vec![HleExport {
            name: "#1",
            address: GameInputCreate as *const () as usize,
        }],
    }
}

/// Host input: XInput pads, the keyboard while our process has focus.
mod host {
    use std::time::{Duration, Instant};

    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, MAPVK_VK_TO_VSC_EX, MapVirtualKeyW,
    };
    use windows_sys::Win32::UI::Input::XboxController::{
        XINPUT_GAMEPAD, XINPUT_GAMEPAD_A, XINPUT_GAMEPAD_B, XINPUT_GAMEPAD_BACK,
        XINPUT_GAMEPAD_DPAD_DOWN, XINPUT_GAMEPAD_DPAD_LEFT, XINPUT_GAMEPAD_DPAD_RIGHT,
        XINPUT_GAMEPAD_DPAD_UP, XINPUT_GAMEPAD_LEFT_SHOULDER, XINPUT_GAMEPAD_LEFT_THUMB,
        XINPUT_GAMEPAD_RIGHT_SHOULDER, XINPUT_GAMEPAD_RIGHT_THUMB, XINPUT_GAMEPAD_START,
        XINPUT_GAMEPAD_X, XINPUT_GAMEPAD_Y, XINPUT_STATE, XINPUT_VIBRATION, XInputGetState,
        XInputSetState,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };

    use super::*;

    /// Asking XInput about an empty slot is slow (up to 67 ms),
    /// so a thread of its own does it, this often
    /// ([`empty_slots`]); the poll thread asks only about slots with a pad.
    const EMPTY_SLOT_RECHECK: Duration = Duration::from_secs(1);
    /// Per host slot: a pad was there when it was last asked about.
    static CONNECTED: [std::sync::atomic::AtomicBool; PADS] = [const { std::sync::atomic::AtomicBool::new(false) }; PADS];
    /// A trigger pressed past this counts as down in the edge lines.
    const TRIGGER_DOWN: u8 = 128;

    /// Asks XInput about every slot that had no pad when last asked.
    fn empty_slots() {
        for (slot, connected) in CONNECTED.iter().enumerate() {
            if connected.load(Ordering::Relaxed) {
                continue;
            }
            let mut state = XINPUT_STATE::default();
            let asked = Instant::now();
            // SAFETY: room for the state.
            let found = unsafe { XInputGetState(slot as u32, &mut state) } == 0;
            stats::get_state(asked.elapsed(), false);
            connected.store(found, Ordering::Relaxed);
        }
    }

    const BUTTONS: [(u16, u32); 14] = [
        (XINPUT_GAMEPAD_START, MENU),
        (XINPUT_GAMEPAD_BACK, VIEW),
        (XINPUT_GAMEPAD_A, A),
        (XINPUT_GAMEPAD_B, B),
        (XINPUT_GAMEPAD_X, X),
        (XINPUT_GAMEPAD_Y, Y),
        (XINPUT_GAMEPAD_DPAD_UP, UP),
        (XINPUT_GAMEPAD_DPAD_DOWN, DOWN),
        (XINPUT_GAMEPAD_DPAD_LEFT, LEFT),
        (XINPUT_GAMEPAD_DPAD_RIGHT, RIGHT),
        (XINPUT_GAMEPAD_LEFT_SHOULDER, LEFT_SHOULDER),
        (XINPUT_GAMEPAD_RIGHT_SHOULDER, RIGHT_SHOULDER),
        (XINPUT_GAMEPAD_LEFT_THUMB, LEFT_STICK),
        (XINPUT_GAMEPAD_RIGHT_THUMB, RIGHT_STICK),
    ];

    /// Raw values, no dead zone: titles apply their own.
    pub(super) fn convert(pad: &XINPUT_GAMEPAD) -> PadState {
        let stick = |v: i16| (f32::from(v) / 32767.0).max(-1.0);
        PadState {
            buttons: BUTTONS
                .iter()
                .filter(|(host, _)| pad.wButtons & host != 0)
                .fold(0, |all, (_, bit)| all | bit),
            left_trigger: f32::from(pad.bLeftTrigger) / 255.0,
            right_trigger: f32::from(pad.bRightTrigger) / 255.0,
            left_x: stick(pad.sThumbLX),
            left_y: stick(pad.sThumbLY),
            right_x: stick(pad.sThumbRX),
            right_y: stick(pad.sThumbRY),
        }
    }

    /// Our button bits as XInput's.
    pub(super) fn xinput_buttons(buttons: u32) -> u16 {
        BUTTONS.iter().filter(|(_, bit)| buttons & bit != 0).fold(0, |all, (host, _)| all | host)
    }

    /// Native PlayStation HID pad IDs currently assigned to each slot.
    static PS_SLOT_IDS: [AtomicU64; PADS] = [const { AtomicU64::new(u64::MAX) }; PADS];

    fn ps_slot(slot: usize, id: u64) {
        if PS_SLOT_IDS[slot].load(Ordering::Relaxed) != id {
            ACTIVITY.gone(slot);
            PS_SLOT_IDS[slot].store(id, Ordering::Relaxed);
        }
    }

    fn xinput_state(slot: usize, packets: &mut Packets) -> Option<XINPUT_STATE> {
        if CONNECTED[slot].load(Ordering::Relaxed) {
            let mut state = XINPUT_STATE::default();
            let asked = Instant::now();
            // SAFETY: room for the state.
            let failed = unsafe { XInputGetState(slot as u32, &mut state) } != 0;
            stats::get_state(asked.elapsed(), !failed);
            if !failed {
                return Some(state);
            }
            CONNECTED[slot].store(false, Ordering::Relaxed);
            packets.gone(slot);
        }
        None
    }

    #[derive(Default)]
    pub(super) struct Host {
        xinput: [Option<XINPUT_STATE>; PADS],
        packets: Packets,
        ps_cache: Vec<(u64, PadState)>,
    }

    impl Source for Host {
        fn pad(&mut self, slot: usize) -> Option<PadState> {
            // The slots are asked about once here, so that the first poll
            // sees the pads there are, then by a thread of their own.
            static EMPTY: std::sync::Once = std::sync::Once::new();
            EMPTY.call_once(|| {
                empty_slots();
                std::thread::spawn(|| {
                    larp_tracy::thread_name("gameinput: empty slots");
                    loop {
                        std::thread::sleep(EMPTY_SLOT_RECHECK);
                        empty_slots();
                    }
                });
            });
            if slot == 0 {
                if super::playstation::mode() == super::playstation::Mode::Off {
                    self.ps_cache.clear();
                } else {
                    super::playstation::pads_into(&mut self.ps_cache);
                }
                self.xinput = super::playstation::read_xinput_slots(
                    |i| xinput_state(i, &mut self.packets),
                    |i| ps_slot(i, u64::MAX),
                );
            }
            // Publish readings in slot order so automatic button prompts follow
            // the same input when both kinds of pad are active in one poll.
            if let Some(state) = &self.xinput[slot] {
                let down = u32::from(state.Gamepad.wButtons)
                    | (u32::from(state.Gamepad.bLeftTrigger >= TRIGGER_DOWN) << 16)
                    | (u32::from(state.Gamepad.bRightTrigger >= TRIGGER_DOWN) << 17);
                let pad = convert(&state.Gamepad);
                self.packets.read(slot, state.dwPacketNumber, down, &pad);
                return Some(pad);
            }
            if let Some((ps_id, ps_pad)) = super::playstation::hid_for_slot(slot, &self.ps_cache, |i| {
                PS_SLOT_IDS[i].load(Ordering::Relaxed)
            }) {
                ps_slot(slot, ps_id);
                observe_host_pad(slot, &ps_pad);
                if ps_pad.pressed() {
                    note_input(LastInput::PlayStationPad);
                }
                return Some(ps_pad);
            }
            ps_slot(slot, u64::MAX);
            None
        }

        fn family(&self, slot: usize) -> super::prompt_input::Family {
            use super::prompt_input::Family;
            if PS_SLOT_IDS[slot].load(Ordering::Relaxed) == u64::MAX {
                Family::Xbox
            } else {
                Family::PlayStation
            }
        }

        fn keys(&mut self) -> Vec<KeyState> {
            keys()
        }

        fn rumbler(&self) -> Rumbler {
            Box::new(|slot, low, high| {
                let ps_id = PS_SLOT_IDS[slot].load(Ordering::Relaxed);
                if ps_id != u64::MAX {
                    super::playstation::rumble(ps_id, low, high);
                    return;
                }
                if slot == 0 {
                    crate::impulse::grip(low, high);
                }
                if crate::impulse::takes_slot(slot) {
                    // The impulse output sets all four motors of this pad.
                    return;
                }
                let speeds = XINPUT_VIBRATION {
                    wLeftMotorSpeed: low,
                    wRightMotorSpeed: high,
                };
                let asked = Instant::now();
                // SAFETY: a valid vibration; an empty slot just fails.
                unsafe { XInputSetState(slot as u32, &speeds) };
                stats::set_state(asked.elapsed());
            })
        }
    }

    /// Keys held down while our process has focus, none without it.
    pub(super) fn keys() -> Vec<KeyState> {
        if !focused() {
            return Vec::new();
        }
        // Left/right modifier keys only, as devices report them; no mouse buttons (below 0x08).
        let held = (0x08..=0xFE_u8)
            .filter(|vk| !(0x10..=0x12).contains(vk))
            // SAFETY: plain queries.
            .filter(|&vk| unsafe { GetAsyncKeyState(i32::from(vk)) } < 0);
        key_states(held)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn key_states_preserve_order_and_virtual_keys() {
            let keys = key_states([b'A', b'B', b'Z'].into_iter());

            assert_eq!(
                keys.iter().map(|key| key.virtual_key).collect::<Vec<_>>(),
                [b'A', b'B', b'Z']
            );
            assert!(keys.iter().all(|key| key.code_point == 0 && !key.dead_key));
        }
    }

    fn key_states(held: impl Iterator<Item = u8>) -> Vec<KeyState> {
        held.map(|vk| KeyState {
            // SAFETY: plain query.
            scan_code: unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC_EX) },
            virtual_key: vk,
            // shortcut: no characters (code point 0);
            // the title reads scan codes and virtual keys only.
            ..Default::default()
        })
        .collect()
    }

    /// The foreground window is one of ours (the title's or our fallback).
    fn focused() -> bool {
        let mut process = 0;
        // SAFETY: plain queries; a null window gives process 0.
        unsafe {
            GetWindowThreadProcessId(GetForegroundWindow(), &mut process);
            process == GetCurrentProcessId()
        }
    }

}

/// `LARP_TRAINER=1` (off by default): a page shared with a mod menu running inside the title
/// (the Z-ROX trainer). We publish the host pads' buttons there, and while the menu says it is
/// open, the buttons that drive it (D-pad, A, B, LB, RB) are held back from the title, so they
/// move the menu and not the game. The menu writes a heartbeat; one that stops (the menu gone)
/// ends the hold within a second. Without the switch no page is mapped and nothing changes.
///
/// Ported from Larp / Zettrox's `cgbj-controller-hold.patch` (Z-ROX), GPL-3.0.
mod menu_share {
    use super::{A, B, DOWN, LEFT, LEFT_SHOULDER, RIGHT, RIGHT_SHOULDER, UP};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{LazyLock, Mutex};
    use std::time::{Duration, Instant};

    /// "ZROX" in the address, 64 KiB aligned; the menu looks for the page here.
    pub const ADDRESS: usize = 0x5A52_4F58_0000;
    const MAGIC: u32 = 0x5A52_4F58;
    const MENU_BUTTONS: u32 = UP | DOWN | LEFT | RIGHT | A | B | LEFT_SHOULDER | RIGHT_SHOULDER;

    #[repr(C)]
    struct Page {
        magic: AtomicU32,
        version: AtomicU32,
        buttons: AtomicU32,
        menu_open: AtomicU32,
        heartbeat: AtomicU32,
    }

    static PAGE: LazyLock<Option<&'static Page>> =
        LazyLock::new(|| if super::super::trainer() { map() } else { None });
    static BEAT: Mutex<(u32, Option<Instant>)> = Mutex::new((0, None));

    #[cfg(windows)]
    fn map() -> Option<&'static Page> {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        // SAFETY: a fresh committed page at a fixed address, or null if it is taken.
        let at = unsafe { VirtualAlloc(ADDRESS as *const _, 4096, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
        if at as usize != ADDRESS {
            tracing::info!("trainer menu page not mapped (address taken)");
            return None;
        }
        // SAFETY: committed, zeroed, ours for the process' life; only atomics live there.
        let page = unsafe { &*(at as *const Page) };
        page.version.store(1, Ordering::Relaxed);
        page.magic.store(MAGIC, Ordering::Release);
        tracing::info!("trainer menu page mapped (LARP_TRAINER=1)");
        Some(page)
    }

    #[cfg(not(windows))]
    fn map() -> Option<&'static Page> {
        None
    }

    /// Publishes the host pads' `buttons`; returns the buttons to hold back from the title.
    pub fn exchange(buttons: u32) -> u32 {
        let Some(page) = *PAGE else { return 0 };
        page.buttons.store(buttons, Ordering::Release);
        if page.menu_open.load(Ordering::Acquire) != 1 {
            return 0;
        }
        let beat = page.heartbeat.load(Ordering::Acquire);
        let mut last = BEAT.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if last.0 != beat || last.1.is_none() {
            *last = (beat, Some(now));
        }
        if last.1.is_some_and(|t| now.duration_since(t) > Duration::from_secs(1)) {
            return 0;
        }
        MENU_BUTTONS
    }
}
