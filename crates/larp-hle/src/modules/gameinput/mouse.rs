//! Full Mouse & Keyboard support for `larp` (`LARP_CONTROLS=auto|mnk|pad`).
//!
//! - Raw Input (`WM_INPUT`) mouse look mapped smoothly to the right analog stick
//! - Mouse buttons: LMB = Right Trigger (Shoot/Gas), RMB = Left Trigger (Aim/Brake),
//!   MMB = Right Stick Click, XButton1 = LB, XButton2 = RB
//! - Scroll wheel (`WM_MOUSEWHEEL`) for weapon/radio cycling (`LARP_WHEEL_SENS`, `LARP_WHEEL_SCROLL_INVERT`)
//! - Natural PC GTA keybinds + customizable `controls.ini` beside `larp`
//! - Capture the cursor on a game-window click. Release it on focus loss,
//!   Escape, the F10 settings menu or the world map.
//! - The released mouse drives the map (click to set a waypoint, drag to pan,
//!   wheel to zoom), then capture resumes when the player returns.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::time::Instant;

#[cfg(windows)]
use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::HCURSOR};

use super::{
    A, B, DOWN, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, PadState, RIGHT, RIGHT_SHOULDER, RIGHT_STICK,
    UP, VIEW, X, Y, KeyState,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ControlsMode {
    Auto,
    Mnk,
    Pad,
}

pub fn controls_mode() -> ControlsMode {
    static MODE: OnceLock<ControlsMode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let v = std::env::var("LARP_CONTROLS")
            .or_else(|_| std::env::var("DARNER_CONTROLS"))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        match v.as_str() {
            "mnk" | "kbm" | "kb" | "mouse" | "keyboard" => ControlsMode::Mnk,
            "pad" | "controller" | "gamepad" => ControlsMode::Pad,
            _ => ControlsMode::Auto,
        }
    })
}

pub fn mnk_enabled() -> bool {
    if controls_mode() == ControlsMode::Pad {
        return false;
    }
    if !STORE_INIT.load(Ordering::Acquire) {
        let _ = store();
    }
    MNK_LIVE_ENABLED.load(Ordering::Relaxed)
}

/// The fewest counts one raw mouse packet moves for the mouse to count as
/// used (`super::last_input`): a nudged desk does not switch the prompts.
#[cfg(any(windows, test))]
const DELIBERATE_MOTION_COUNTS: i32 = 4;

/// Whether one raw packet of `dx`, `dy` counts as the player using the mouse.
#[cfg(any(windows, test))]
fn pad_used_last() -> bool {
    matches!(super::last_input(), Some(super::LastInput::Pad | super::LastInput::PlayStationPad))
}

#[cfg(windows)]
mod pad_cursor;
#[cfg(windows)]
mod raw_sink;

#[cfg(windows)]
pub(crate) use pad_cursor::{on_controller_gesture, on_settings_opened};

fn deliberate_motion(dx: i32, dy: i32) -> bool {
    dx.saturating_abs().saturating_add(dy.saturating_abs()) >= DELIBERATE_MOTION_COUNTS
}

/// Raw mouse motion pending one poll, dx in the low half and dy in the high:
/// one word, so a poll can't split a diagonal packet across two samples.
static RAW_MOTION: AtomicU64 = AtomicU64::new(0);

fn add_raw_motion(dx: i32, dy: i32) {
    let _ = RAW_MOTION.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
        let x = (v as u32 as i32).wrapping_add(dx);
        let y = ((v >> 32) as u32 as i32).wrapping_add(dy);
        Some((u64::from(y as u32) << 32) | u64::from(x as u32))
    });
}

fn take_raw_motion() -> (i32, i32) {
    let v = RAW_MOTION.swap(0, Ordering::Relaxed);
    (v as u32 as i32, (v >> 32) as u32 as i32)
}
static WHEEL_ACCUM: AtomicI32 = AtomicI32::new(0);
static WHEEL_GAP: AtomicBool = AtomicBool::new(false);
static MOUSE_BUTTONS: AtomicU32 = AtomicU32::new(0);
static MOUSE_PRESSED: AtomicU32 = AtomicU32::new(0);
static PROMPT_CLICK: AtomicBool = AtomicBool::new(false);
static PROMPT_DX: AtomicI32 = AtomicI32::new(0);
static PROMPT_DY: AtomicI32 = AtomicI32::new(0);
static CAPTURED: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static RAW_WINDOW: std::sync::atomic::AtomicPtr<std::ffi::c_void> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());
#[cfg(windows)]
static RETAKE_WINDOW: std::sync::atomic::AtomicPtr<std::ffi::c_void> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());
#[cfg(windows)]
static LAST_RETAKE_POLL_US: AtomicU64 = AtomicU64::new(0);

#[cfg(windows)]
#[derive(Clone, Copy)]
struct MouseCapture {
    window: HWND,
    transparent: HCURSOR,
    class_cursor: usize,
    reported_motion: bool,
}

#[cfg(windows)]
thread_local! {
    static MOUSE_CAPTURE: std::cell::Cell<Option<MouseCapture>> =
        const { std::cell::Cell::new(None) };
}
static STORE_INIT: AtomicBool = AtomicBool::new(false);
static MNK_LIVE_ENABLED: AtomicBool = AtomicBool::new(true);
static REBIND_CAPTURING: AtomicBool = AtomicBool::new(false);
static REBIND_MOUSE_VK: AtomicU8 = AtomicU8::new(0);
static CONFIG_REV: AtomicU64 = AtomicU64::new(0);
static SENS_BITS: AtomicU32 = AtomicU32::new(0);
static INVERT_Y: AtomicBool = AtomicBool::new(false);
static WHEEL_INVERT: AtomicBool = AtomicBool::new(false);
/// Vehicle camera auto-center mode (`vehicle_auto_center` / `LARP_VEHICLE_AUTO_CENTER`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum AutoCenterMode {
    /// Stock title behavior: auto-center vehicle camera normally.
    #[default]
    On = 0,
    /// Hold camera free for 1.5 s after mouse motion, then auto-center smoothly (GTA V PC feel).
    Auto = 1,
    /// Never auto-center vehicle camera while in a vehicle.
    Off = 2,
}

impl AutoCenterMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Auto => "auto",
            Self::Off => "off",
        }
    }

    pub fn ini_value(self) -> &'static str {
        match self {
            Self::On => "1",
            Self::Auto => "auto",
            Self::Off => "0",
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Auto,
            2 => Self::Off,
            _ => Self::On,
        }
    }

    pub fn parse(v: &str) -> Option<Self> {
        match v.trim().to_ascii_lowercase().as_str() {
            "auto" | "delay" | "pc" => Some(Self::Auto),
            "0" | "off" | "false" | "no" => Some(Self::Off),
            "1" | "on" | "true" | "yes" => Some(Self::On),
            _ => None,
        }
    }
}

static VEHICLE_AUTO_CENTER_MODE: AtomicU8 = AtomicU8::new(AutoCenterMode::Auto as u8);
/// `keyboard_driving` / `LARP_KEYBOARD_DRIVING` (off by default; `crate::vehicle`).
static KEYBOARD_DRIVING: AtomicBool = AtomicBool::new(false);
/// The capture was let go because the world map opened; taken back when it closes.
static MAP_RELEASED: AtomicBool = AtomicBool::new(false);
/// True while the player holds `right_stick_mouse` (default Alt) under
/// `LARP_MOUSE_CAMERA=direct` to steer the 360-degree Right Stick with the mouse.
static RIGHT_STICK_MOUSE_ACTIVE: AtomicBool = AtomicBool::new(false);
static DRAG_STICKS: Mutex<DragSticks> = Mutex::new(DragSticks::new());

fn lx_rdr2_controls() -> bool {
    static ENABLED: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| std::env::var("LX_RDR2_CONTROLS").is_ok_and(|value| value == "1"));
    *ENABLED
}
/// Cached map-open flag updated every 8 ms poll so high-rate `WM_INPUT` packets
/// avoid calling `mapmouse::is_map_active()` during live captured gameplay (with
/// a 50 ms staleness guard for hybrid `HOST_PAD_USED` sessions).
static MAP_OPEN_HINT: AtomicBool = AtomicBool::new(false);
static LAST_MAP_POLL_US: AtomicU64 = AtomicU64::new(0);
const MAP_HINT_MAX_AGE_US: u64 = 50_000;

pub fn right_stick_mouse_active() -> bool {
    RIGHT_STICK_MOUSE_ACTIVE.load(Ordering::Relaxed)
}

const MIN_SENS: f32 = 0.05;
const MAX_SENS: f32 = 10.0;

#[derive(Clone, Copy, Debug)]
pub(crate) struct ControlMeta {
    pub(crate) key: &'static str,
    names: &'static [&'static str],
    pub(crate) label: &'static str,
    pub(crate) about: &'static str,
    pub(crate) default_text: &'static str,
}

/// Ordered list of controls editable live in `F10 -> Controls`.
pub(crate) const CONTROLS: &[ControlMeta] = &[
    ControlMeta {
        key: "move_up",
        names: &["moveup", "move_up"],
        label: "Move forward / Gas",
        about: "Move forward on foot, or accelerate in a vehicle.",
        default_text: "W",
    },
    ControlMeta {
        key: "move_down",
        names: &["movedown", "move_down"],
        label: "Move backward / Brake",
        about: "Move backward on foot, or brake/reverse in a vehicle.",
        default_text: "S",
    },
    ControlMeta {
        key: "move_left",
        names: &["moveleft", "move_left"],
        label: "Move left / Steer left",
        about: "Strafe left on foot, or steer left in a vehicle.",
        default_text: "A",
    },
    ControlMeta {
        key: "move_right",
        names: &["moveright", "move_right"],
        label: "Move right / Steer right",
        about: "Strafe right on foot, or steer right in a vehicle.",
        default_text: "D",
    },
    ControlMeta {
        key: "sprint",
        names: &["a", "sprint"],
        label: "Sprint / Handbrake (A)",
        about: "Xbox A: sprint on foot, handbrake in vehicles, confirm in menus.",
        default_text: "Shift",
    },
    ControlMeta {
        key: "jump",
        names: &["x", "jump", "melee"],
        label: "Jump / Melee (X)",
        about: "Xbox X: jump/climb/melee on foot, switch weapon in vehicles.",
        default_text: "Space",
    },
    ControlMeta {
        key: "reload",
        names: &["b", "reload"],
        label: "Reload / Crouch / Back (B)",
        about: "Default game layout: reload, crouch on foot, and go back in menus (Classic PC binds this to Ctrl; R is puzzle drag).",
        default_text: "R",
    },
    ControlMeta {
        key: "enter_vehicle",
        names: &["y", "enter_vehicle"],
        label: "Enter / Hijack (Y)",
        about: "Xbox Y: enter, hijack, or exit vehicles.",
        default_text: "F",
    },
    ControlMeta {
        key: "interact",
        names: &["interact"],
        label: "Interact (D-pad Right)",
        about: "Context interact action (also drives D-pad Right).",
        default_text: "E",
    },
    ControlMeta {
        key: "weapon_wheel",
        names: &["lb", "weapon_wheel"],
        label: "Weapon wheel (LB)",
        about: "Left bumper: hold to open the weapon/item wheel.",
        default_text: "Tab",
    },
    ControlMeta {
        key: "cover",
        names: &["rb", "cover"],
        label: "Take cover",
        about: "Enter or leave cover on foot.",
        default_text: "Q",
    },
    ControlMeta {
        key: "crouch",
        names: &["ls", "crouch"],
        label: "Crouch / Horn (LS)",
        about: "Left stick click: crouch/stealth on foot, horn in vehicles.",
        default_text: "Ctrl",
    },
    ControlMeta {
        key: "look_behind",
        names: &["rs", "look_behind"],
        label: "Look behind (RS)",
        about: "Right stick click: look behind you (MMB also triggers RS).",
        default_text: "C",
    },
    ControlMeta {
        key: "focus",
        names: &["focus"],
        label: "Focus / Special (LS+RS)",
        about: "Presses LS + RS together in one button (CapsLock, Mouse4, Mouse5, or any key).",
        default_text: "CapsLock",
    },
    ControlMeta {
        key: "menu",
        names: &["menu", "start"],
        label: "Pause / Menu (Start)",
        about: "Open the pause menu.",
        default_text: "Esc",
    },
    ControlMeta {
        key: "map",
        names: &["map"],
        label: "World map",
        about: "Open the pause screen to access the world map.",
        default_text: "None",
    },
    ControlMeta {
        key: "radar",
        names: &["radar"],
        label: "Radar / HUD (D-pad Down)",
        about: "Send the title's D-pad Down action, as the Z key does for HUD information in GTA V.",
        default_text: "Z",
    },
    ControlMeta {
        key: "view",
        names: &["view", "back", "select"],
        label: "Camera / View (Back)",
        about: "Cycle camera distance or view mode.",
        default_text: "V",
    },
    ControlMeta {
        key: "dpad_up",
        names: &["dpadup", "dpad_up"],
        label: "D-pad Up (Phone)",
        about: "D-pad Up: phone / menu up.",
        default_text: "Up",
    },
    ControlMeta {
        key: "dpad_down",
        names: &["dpaddown", "dpad_down"],
        label: "D-pad Down",
        about: "D-pad Down: character switch / menu down.",
        default_text: "Down",
    },
    ControlMeta {
        key: "dpad_left",
        names: &["dpadleft", "dpad_left"],
        label: "D-pad Left",
        about: "D-pad Left: context action / menu left.",
        default_text: "Left",
    },
    ControlMeta {
        key: "dpad_right",
        names: &["dpadright", "dpad_right"],
        label: "D-pad Right",
        about: "D-pad Right: interact / menu right.",
        default_text: "Right",
    },
    ControlMeta {
        key: "shoot_key",
        names: &["rt", "shoot_key"],
        label: "Shoot fallback (RT)",
        about: "Optional keyboard key in addition to the default left mouse button.",
        default_text: "None",
    },
    ControlMeta {
        key: "aim_key",
        names: &["lt", "aim_key"],
        label: "Aim fallback (LT)",
        about: "Optional keyboard key in addition to the default right mouse button.",
        default_text: "None",
    },
    ControlMeta {
        key: "handbrake",
        names: &["handbrake"],
        label: "Driving handbrake (A)",
        about: "Vehicle handbrake when keyboard_driving=1 (yields to X in Cinematic Camera for Auto Drive).",
        default_text: "Space",
    },
    ControlMeta {
        key: "right_stick_up",
        names: &["rightstickup", "right_stick_up"],
        label: "Right Stick Up",
        about: "Right stick up while the mouse is idle (camera, minigames). Mouse & keyboard mode only.",
        default_text: "I",
    },
    ControlMeta {
        key: "right_stick_down",
        names: &["rightstickdown", "right_stick_down"],
        label: "Right Stick Down",
        about: "Right stick down while the mouse is idle (camera, minigames). Mouse & keyboard mode only.",
        default_text: "K",
    },
    ControlMeta {
        key: "right_stick_left",
        names: &["rightstickleft", "right_stick_left"],
        label: "Right Stick Left",
        about: "Right stick left while the mouse is idle (camera, minigames). Mouse & keyboard mode only.",
        default_text: "J",
    },
    ControlMeta {
        key: "right_stick_right",
        names: &["rightstickright", "right_stick_right"],
        label: "Right Stick Right",
        about: "Right stick right while the mouse is idle (camera, minigames). Mouse & keyboard mode only.",
        default_text: "L",
    },
    ControlMeta {
        key: "vehicle_horn",
        names: &["vehicle_horn"],
        label: "Vehicle horn",
        about: "Horn or siren while driving.",
        default_text: "E",
    },
    ControlMeta {
        key: "vehicle_radio",
        names: &["vehicle_radio"],
        label: "Vehicle radio",
        about: "Radio control while driving.",
        default_text: "Q",
    },
    ControlMeta {
        key: "vehicle_lights",
        names: &["vehicle_lights"],
        label: "Vehicle lights",
        about: "Vehicle light control while driving.",
        default_text: "H",
    },
    ControlMeta {
        key: "right_stick_mouse",
        names: &["rightstickmouse", "right_stick_mouse"],
        label: "Mouse -> Right stick",
        about: "Hold under LARP_MOUSE_CAMERA=direct to steer the 360-degree Right Stick with mouse (minigames).",
        default_text: "Alt",
    },
];

/// Bindings the LX reads from controls.ini without a rebind row.
const INI_ONLY_BINDINGS: &[&str] = &["pause", "confirm", "cancel", "left_stick_drag", "right_stick_drag"];

/// The canonical name and the names in the order the LX runtime checks them.
pub(crate) fn binding_spec(name: &str) -> Option<(&'static str, &'static [&'static str])> {
    CONTROLS.iter().find(|m| m.names.contains(&name)).map(|m| (m.key, m.names)).or_else(|| {
        INI_ONLY_BINDINGS.iter().find(|&&key| key == name).map(|key| (*key, std::slice::from_ref(key)))
    })
}

const MB_LEFT: u32 = 1 << 0;
const MB_RIGHT: u32 = 1 << 1;
const MB_MIDDLE: u32 = 1 << 2;
const MB_X1: u32 = 1 << 3;
const MB_X2: u32 = 1 << 4;

#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
struct Bindings {
    rdr2_on_foot: bool,
    map_key_speed_bits: u32,
    left_drag_vks: Vec<u8>,
    right_drag_vks: Vec<u8>,
    // Map of virtual key code -> button bit
    buttons: Vec<(u8, u32)>,
    walking_buttons: Vec<(u8, u32)>,
    driving_buttons: Vec<(u8, u32)>,
    headlights_button: u32,
    /// Keys or side mouse buttons that press LS + RS simultaneously (Focus / Special).
    focus_vks: Vec<u8>,
    left_trigger_vk: u8,
    right_trigger_vk: u8,
    /// Keyboard fallback for the right stick (default I/K/J/L).
    right_stick_up: Vec<u8>,
    right_stick_down: Vec<u8>,
    right_stick_left: Vec<u8>,
    right_stick_right: Vec<u8>,
    move_up: u8,
    move_down: u8,
    move_left: u8,
    move_right: u8,
    /// Vehicle handbrake key when `keyboard_driving = 1` (default Space -> Xbox A,
    /// yielding back to Xbox X in Cinematic Camera so holding Space enables Auto Drive).
    handbrake_vk: u8,
    wheel_phone_back: bool,
    /// Modifier held under `LARP_MOUSE_CAMERA=direct` to steer the analog Right Stick
    /// with the mouse (carjacking, lockpicking, fishing; default Alt).
    right_stick_mouse_vk: u8,
}

impl Bindings {
    fn map_key_speed(&self) -> f32 {
        f32::from_bits(self.map_key_speed_bits)
    }
}

pub(crate) fn parse_vk(name: &str) -> Option<u8> {
    let s = name.trim().to_ascii_uppercase();
    if s.len() == 1 {
        let b = s.as_bytes()[0];
        if b.is_ascii_alphanumeric() {
            return Some(b);
        }
    }
    if let Some(hex) = s.strip_prefix("0X") {
        if let Ok(v) = u8::from_str_radix(hex, 16) {
            return Some(v);
        }
    }
    match s.as_str() {
        "MOUSE1" | "LMB" | "LEFTMOUSE" => Some(0x01),
        "MOUSE2" | "RMB" | "RIGHTMOUSE" => Some(0x02),
        "MOUSE3" | "MMB" => Some(0x04),
        "MOUSE4" | "XBUTTON1" => Some(0x05),
        "MOUSE5" | "XBUTTON2" => Some(0x06),
        "SPACE" | "SPACEBAR" => Some(0x20),
        "SHIFT" => Some(0x10),
        "LSHIFT" | "LEFT_SHIFT" | "LEFTSHIFT" => Some(0xA0),
        "RSHIFT" | "RIGHT_SHIFT" | "RIGHTSHIFT" => Some(0xA1),
        "CTRL" | "CNTRL" | "CONTROL" => Some(0x11),
        "LCTRL" | "LCONTROL" | "LEFT_CTRL" | "LEFTCTRL" => Some(0xA2),
        "RCTRL" | "RCONTROL" | "RIGHT_CTRL" | "RIGHTCTRL" => Some(0xA3),
        "ALT" | "MENU" => Some(0x12),
        "LALT" | "LMENU" | "LEFT_ALT" | "LEFTALT" => Some(0xA4),
        "RALT" | "RMENU" | "RIGHT_ALT" | "RIGHTALT" => Some(0xA5),
        "TAB" => Some(0x09),
        "ENTER" | "RETURN" => Some(0x0D),
        "ESC" | "ESCAPE" => Some(0x1B),
        "BACKSPACE" | "BACK" => Some(0x08),
        "UP" | "ARROW_UP" => Some(0x26),
        "DOWN" | "ARROW_DOWN" => Some(0x28),
        "LEFT" | "ARROW_LEFT" => Some(0x25),
        "RIGHT" | "ARROW_RIGHT" => Some(0x27),
        "CAPSLOCK" | "CAPS" => Some(0x14),
        "INSERT" | "INS" => Some(0x2D),
        "DELETE" | "DEL" => Some(0x2E),
        "HOME" => Some(0x24),
        "END" => Some(0x23),
        "PAGEUP" | "PGUP" => Some(0x21),
        "PAGEDOWN" | "PGDN" => Some(0x22),
        "F1" => Some(0x70),
        "F2" => Some(0x71),
        "F3" => Some(0x72),
        "F4" => Some(0x73),
        "F5" => Some(0x74),
        "F6" => Some(0x75),
        "F7" => Some(0x76),
        "F8" => Some(0x77),
        "F9" => Some(0x78),
        "F10" => Some(0x79),
        "F11" => Some(0x7A),
        "F12" => Some(0x7B),
        "NUM0" | "NUMPAD0" => Some(0x60),
        "NUM1" | "NUMPAD1" => Some(0x61),
        "NUM2" | "NUMPAD2" => Some(0x62),
        "NUM3" | "NUMPAD3" => Some(0x63),
        "NUM4" | "NUMPAD4" => Some(0x64),
        "NUM5" | "NUMPAD5" => Some(0x65),
        "NUM6" | "NUMPAD6" => Some(0x66),
        "NUM7" | "NUMPAD7" => Some(0x67),
        "NUM8" | "NUMPAD8" => Some(0x68),
        "NUM9" | "NUMPAD9" => Some(0x69),
        "MINUS" | "-" => Some(0xBD),
        "EQUALS" | "PLUS" | "=" => Some(0xBB),
        "COMMA" | "," => Some(0xBC),
        "PERIOD" | "DOT" | "." => Some(0xBE),
        "SLASH" | "/" => Some(0xBF),
        "SEMICOLON" | ";" => Some(0xBA),
        "LBRACKET" | "[" => Some(0xDB),
        "RBRACKET" | "]" => Some(0xDD),
        "BACKSLASH" | "\\" => Some(0xDC),
        "GRAVE" | "TILDE" | "`" => Some(0xC0),
        "QUOTE" | "'" => Some(0xDE),
        _ => None,
    }
}

pub(crate) fn vk_name(vk: u8) -> String {
    if vk.is_ascii_uppercase() || vk.is_ascii_digit() {
        return (vk as char).to_string();
    }
    match vk {
        0x01 => "Mouse1".to_owned(),
        0x02 => "Mouse2".to_owned(),
        0x04 => "Mouse3".to_owned(),
        0x05 => "Mouse4".to_owned(),
        0x06 => "Mouse5".to_owned(),
        0x20 => "Space".to_owned(),
        0x10 => "Shift".to_owned(),
        0xA0 => "LShift".to_owned(),
        0xA1 => "RShift".to_owned(),
        0x11 => "Ctrl".to_owned(),
        0xA2 => "LCtrl".to_owned(),
        0xA3 => "RCtrl".to_owned(),
        0x12 => "Alt".to_owned(),
        0xA4 => "LAlt".to_owned(),
        0xA5 => "RAlt".to_owned(),
        0x09 => "Tab".to_owned(),
        0x0D => "Enter".to_owned(),
        0x1B => "Esc".to_owned(),
        0x08 => "Backspace".to_owned(),
        0x26 => "Up".to_owned(),
        0x28 => "Down".to_owned(),
        0x25 => "Left".to_owned(),
        0x27 => "Right".to_owned(),
        0x14 => "CapsLock".to_owned(),
        0x2D => "Insert".to_owned(),
        0x2E => "Delete".to_owned(),
        0x24 => "Home".to_owned(),
        0x23 => "End".to_owned(),
        0x21 => "PageUp".to_owned(),
        0x22 => "PageDown".to_owned(),
        0x70..=0x7B => format!("F{}", vk - 0x70 + 1),
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        0xBD => "Minus".to_owned(),
        0xBB => "Equals".to_owned(),
        0xBC => "Comma".to_owned(),
        0xBE => "Period".to_owned(),
        0xBF => "Slash".to_owned(),
        0xBA => "Semicolon".to_owned(),
        0xDB => "LBracket".to_owned(),
        0xDD => "RBracket".to_owned(),
        0xDC => "Backslash".to_owned(),
        0xC0 => "Grave".to_owned(),
        0xDE => "Quote".to_owned(),
        other => format!("0x{other:02X}"),
    }
}

pub(crate) fn normalize_rebind_vk(vk: u8) -> u8 {
    match vk {
        0xA0 | 0xA1 => 0x10, // LShift / RShift -> Shift
        0xA2 | 0xA3 => 0x11, // LCtrl / RCtrl -> Ctrl
        0xA4 | 0xA5 => 0x12, // LAlt / RAlt -> Alt
        other => other,
    }
}

fn parse_ini_text(text: &str) -> HashMap<String, String> {
    let mut custom = HashMap::new();
    for line in text.trim_start_matches('\u{FEFF}').lines() {
        let t = line.split([';', '#']).next().unwrap_or("").trim();
        if t.is_empty() || t.starts_with('[') {
            continue;
        }
        if let Some((k, v)) = t.split_once('=') {
            let key = k.trim().trim_start_matches('\u{FEFF}').to_ascii_lowercase();
            let val = v.trim().to_owned();
            if !key.is_empty() && !val.is_empty() {
                custom.insert(key, val);
            }
        }
    }
    custom
}

/// The text of the `controls.ini` at `path`, or none when it cannot be read:
/// UTF-16 by its byte order mark (LE or BE), else UTF-8 with any byte that
/// is not (a code page's accented letter in a comment) replaced. The keys
/// and values are ASCII, so no binding is lost to the encoding.
fn read_controls(path: &Path) -> Option<String> {
    std::fs::read(path)
        .ok()
        .map(|bytes| decode_controls(&bytes))
}

/// A `controls.ini`'s bytes as text, as [`read_controls`] decodes them.
pub(crate) fn decode_controls(bytes: &[u8]) -> String {
    let utf16 = |rest: &[u8], word: fn([u8; 2]) -> u16| {
        let words = rest.chunks_exact(2).map(|c| word([c[0], c[1]]));
        char::decode_utf16(words)
            .map(|c| c.unwrap_or('\u{FFFD}'))
            .collect()
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn key_held(keys: &[KeyState], vk: u8) -> bool {
    // `gameinput::host::keys()` intentionally omits generic VK_SHIFT/CONTROL/MENU
    // (0x10..=0x12) and reports left/right virtual keys (0xA0..=0xA5) instead.
    match vk {
        0x10 => keys.iter().any(|k| matches!(k.virtual_key, 0x10 | 0xA0 | 0xA1)),
        0x11 => keys.iter().any(|k| matches!(k.virtual_key, 0x11 | 0xA2 | 0xA3)),
        0x12 => keys.iter().any(|k| matches!(k.virtual_key, 0x12 | 0xA4 | 0xA5)),
        _ => keys.iter().any(|k| k.virtual_key == vk),
    }
}

#[derive(Clone)]
struct LiveStore {
    path: PathBuf,
    raw_text: String,
    entries: HashMap<String, String>,
    bindings: Arc<Bindings>,
    sens: f32,
    invert_y: bool,
    wheel_invert: bool,
    vehicle_auto_center: AutoCenterMode,
    keyboard_driving: bool,
    enabled: bool,
}

fn default_controls_save_path() -> PathBuf {
    if let Ok(explicit) = std::env::var("LARP_CONTROLS_INI") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(bin) = exe.parent() {
            if bin
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("bin"))
                && let Some(root) = bin.parent()
            {
                return root.join("controls.ini");
            }
            return bin.join("controls.ini");
        }
    }
    PathBuf::from("controls.ini")
}

fn build_bindings(custom: &HashMap<String, String>) -> Bindings {
    build_bindings_for(custom, lx_rdr2_controls())
}

fn is_unbound(text: &str) -> bool {
    text.eq_ignore_ascii_case("none") || text.eq_ignore_ascii_case("unbound")
}

/// The first LX spelling with a valid value. None means use the native default,
/// while Some(empty) explicitly disables the binding.
fn configured_keys(custom: &HashMap<String, String>, key: &str) -> Option<Vec<u8>> {
    let (key, names) = binding_spec(key)?;
    for raw in names.iter().filter_map(|name| custom.get(*name)) {
        let text = raw.trim();
        if is_unbound(text) {
            return Some(Vec::new());
        }
        let keys: Vec<_> = text.split(',').filter_map(parse_vk).collect();
        if !keys.is_empty() {
            return Some(keys);
        }
    }
    // The LX already treats these present-but-invalid rows as overriding
    // RDR2's additional focus key or the preset drag keys.
    match key {
        "focus" if custom.contains_key(key) => Some(vec![0x14]),
        "left_stick_drag" | "right_stick_drag" if custom.contains_key(key) => Some(Vec::new()),
        _ => None,
    }
}

fn build_bindings_for(custom: &HashMap<String, String>, rdr2_on_foot: bool) -> Bindings {
    let key_for = |key: &str, default: u8| {
        configured_keys(custom, key).unwrap_or_else(|| (default != 0).then_some(default).into_iter().collect())
    };

    // Supports both larp controls.ini names (sprint, jump, enter_vehicle, ...)
    // and Darner bindings.ini names (A, X, Y, B, LB, RB, LS, RS, Menu, View, DpadUp, MoveUp, ...),
    // including comma-separated multi-key binds (e.g. `A = Shift, Enter`).
    let mut buttons: Vec<(u8, u32)> = Vec::new();
    let mut push_bind = |key: &str, default: u8, bit: u32| {
        for vk in key_for(key, default) {
            buttons.push((vk, bit));
        }
    };
    push_bind("menu", 0x1B, MENU);
    push_bind("pause", b'P', MENU);
    push_bind("view", b'V', VIEW);
    push_bind("map", if rdr2_on_foot { b'M' } else { 0 }, MENU);
    push_bind("radar", if rdr2_on_foot { 0xa4 } else { b'Z' }, DOWN);
    push_bind("sprint", 0x10, A);
    push_bind("confirm", 0x0D, A);
    push_bind("jump", 0x20, X);
    push_bind("reload", b'R', B);
    push_bind("cancel", 0x08, B);
    push_bind("enter_vehicle", b'F', Y);
    push_bind("weapon_wheel", 0x09, LEFT_SHOULDER);
    push_bind("crouch", 0x11, LEFT_STICK);
    push_bind("look_behind", b'C', RIGHT_STICK);
    push_bind("dpad_up", 0x26, UP);
    push_bind("dpad_down", 0x28, DOWN);
    push_bind("dpad_left", 0x25, LEFT);
    push_bind("dpad_right", 0x27, RIGHT);
    let bind = |key: &str, default: u8, bit| {
        key_for(key, default).into_iter().map(move |vk| (vk, bit))
    };
    let walking_buttons = bind("interact", b'E', RIGHT)
        .chain(bind("cover", b'Q', RIGHT_SHOULDER))
        .collect();
    let uses_classic_pc = buttons.iter().any(|&(vk, bit)| (vk == 0x20 && bit == A) || (is_ctrl_vk(vk) && bit == B));
    let headlights_button = if uses_classic_pc { B } else { X };
    let driving_buttons = bind("vehicle_horn", b'E', LEFT_STICK)
        .chain(bind("vehicle_radio", b'Q', LEFT))
        .chain(bind("vehicle_lights", b'H', RIGHT))
        .collect();

    let single_key = |key: &str, default: u8| {
        configured_keys(custom, key).map_or(default, |keys| keys.first().copied().unwrap_or(0))
    };

    let focus_vks = configured_keys(custom, "focus")
        .unwrap_or_else(|| if rdr2_on_foot { vec![0x14, 0x04] } else { vec![0x14] });
    let drag = |key: &str, defaults: &[u8]| configured_keys(custom, key).unwrap_or_else(|| defaults.to_vec());
    Bindings {
        rdr2_on_foot,
        map_key_speed_bits: custom.get("map_key_speed")
            .and_then(|v| parse_map_key_speed(v))
            .unwrap_or(1.0)
            .to_bits(),
        left_drag_vks: drag("left_stick_drag", if rdr2_on_foot { &[0x05, 0x76] } else { &[] }),
        right_drag_vks: drag("right_stick_drag", if rdr2_on_foot { &[0x06, 0x75] } else { &[] }),
        buttons,
        walking_buttons,
        driving_buttons,
        headlights_button,
        focus_vks,
        left_trigger_vk: single_key("aim_key", 0),
        right_trigger_vk: single_key("shoot_key", 0),
        right_stick_up: key_for("right_stick_up", b'I'),
        right_stick_down: key_for("right_stick_down", b'K'),
        right_stick_left: key_for("right_stick_left", b'J'),
        right_stick_right: key_for("right_stick_right", b'L'),
        move_up: single_key("move_up", b'W'),
        move_down: single_key("move_down", b'S'),
        move_left: single_key("move_left", b'A'),
        move_right: single_key("move_right", b'D'),
        handbrake_vk: single_key("handbrake", 0x20),
        wheel_phone_back: !custom.get("wheel_phone_back").is_some_and(|value| {
            matches!(value.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")
        }),
        right_stick_mouse_vk: single_key("right_stick_mouse", if rdr2_on_foot { 0 } else { 0x12 }),
    }
}

/// Updates `key = value` inside an INI text in place while preserving comments,
/// sections, and unrelated lines. Removes duplicate `aliases` so old alias keys
/// cannot shadow a newly edited value.
fn upsert_ini_key(text: &str, key: &str, aliases: &[&str], value: &str) -> String {
    edit_ini_key(text, key, aliases, Some(value))
}

/// An omitted value removes the canonical name and all of its aliases.
fn edit_ini_key(text: &str, key: &str, aliases: &[&str], value: Option<&str>) -> String {
    let matches_target = |k: &str| -> bool {
        k.eq_ignore_ascii_case(key) || aliases.iter().any(|a| k.eq_ignore_ascii_case(a))
    };
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out_lines: Vec<String> = Vec::new();
    let mut replaced = false;
    for raw_line in text.trim_start_matches('\u{FEFF}').lines() {
        let trimmed = raw_line.trim();
        let code = trimmed.split([';', '#']).next().unwrap_or("").trim();
        if !code.is_empty()
            && !code.starts_with('[')
            && let Some((lhs, _)) = code.split_once('=')
            && matches_target(lhs.trim())
        {
            if !replaced {
                if let Some(value) = value {
                    out_lines.push(format!("{key} = {value}"));
                }
                replaced = true;
            }
            continue;
        }
        out_lines.push(raw_line.to_owned());
    }
    if !replaced && let Some(value) = value {
        if out_lines.is_empty() {
            out_lines.push("# Mouse & Keyboard controls for larp (editable live via F10 -> Controls)".to_owned());
        }
        out_lines.push(format!("{key} = {value}"));
    }
    let mut joined = out_lines.join(eol);
    if !out_lines.is_empty() {
        joined.push_str(eol);
    }
    joined
}

fn save_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("ini.new");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

fn sync_atomics(s: &LiveStore) {
    SENS_BITS.store(s.sens.to_bits(), Ordering::Relaxed);
    INVERT_Y.store(s.invert_y, Ordering::Relaxed);
    WHEEL_INVERT.store(s.wheel_invert, Ordering::Relaxed);
    VEHICLE_AUTO_CENTER_MODE.store(s.vehicle_auto_center as u8, Ordering::Relaxed);
    crate::vehicle::set_auto_center_mode(s.vehicle_auto_center);
    KEYBOARD_DRIVING.store(s.keyboard_driving, Ordering::Relaxed);
    let was_enabled = MNK_LIVE_ENABLED.swap(s.enabled, Ordering::Relaxed);
    if was_enabled && !s.enabled {
        crate::mapmouse::on_mnk_disabled();
        crate::mousehook::clear_motion();
    }
    CONFIG_REV.fetch_add(1, Ordering::Release);
    STORE_INIT.store(true, Ordering::Release);
}

fn store() -> &'static Mutex<LiveStore> {
    static STORE: OnceLock<Mutex<LiveStore>> = OnceLock::new();
    STORE.get_or_init(|| {
        let mut sens = std::env::var("LARP_MOUSE_SENS")
            .or_else(|_| std::env::var("DARNER_MOUSE_SENS"))
            .ok()
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v > 0.05)
            .unwrap_or(1.0);
        let mut invert_y = std::env::var("LARP_MOUSE_INVERT_Y")
            .or_else(|_| std::env::var("DARNER_MOUSE_INVERT_Y"))
            .is_ok_and(|v| v.trim() == "1");
        let mut wheel_inv = std::env::var("LARP_WHEEL_SCROLL_INVERT")
            .or_else(|_| std::env::var("DARNER_WHEEL_SCROLL_INVERT"))
            .is_ok_and(|v| v.trim() == "1");
        let mut auto_center = default_vehicle_auto_center();
        let mut keyboard_driving =
            std::env::var("LARP_KEYBOARD_DRIVING").is_ok_and(|v| v.trim() == "1");
        let mut enabled = controls_mode() != ControlsMode::Pad;

        let mut custom: HashMap<String, String> = HashMap::new();
        let mut raw_text = String::new();
        let mut loaded_path: Option<PathBuf> = None;
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Ok(explicit) = std::env::var("LARP_CONTROLS_INI") {
            let trimmed = explicit.trim();
            if !trimmed.is_empty() {
                candidates.push(PathBuf::from(trimmed));
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(root) = exe.parent().and_then(|p| p.parent()) {
                candidates.push(root.join("controls.ini"));
                candidates.push(root.join("data").join("7952987A").join("controls.ini"));
            }
            if let Some(bin) = exe.parent() {
                candidates.push(bin.join("controls.ini"));
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd.join("controls.ini"));
        }
        let mut tried: Vec<String> = Vec::new();
        for path in &candidates {
            tried.push(path.display().to_string());
            if let Some(text) = read_controls(path) {
                custom = parse_ini_text(&text);
                raw_text = text;
                loaded_path = Some(path.clone());
                tracing::info!(
                    path = %path.display(),
                    entries = custom.len(),
                    "loaded custom controls.ini"
                );
                break;
            }
        }
        if custom.is_empty() {
            tracing::warn!(
                searched = %tried.join("; "),
                "no controls.ini found (default keybinds in use). To customise keys, copy controls.example.ini to controls.ini in your Larp folder (next to options.ini), or set LARP_CONTROLS_INI to its full path"
            );
        }

        if let Some(v) = custom
            .get("sensitivity")
            .or_else(|| custom.get("mouse_sensitivity"))
            .and_then(|s| s.parse::<f32>().ok())
        {
            if v.is_finite() && v >= 0.01 {
                sens = v;
            }
        }
        if let Some(v) = custom.get("invert_y") {
            invert_y = v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("on");
        }
        if let Some(v) = custom.get("wheel_invert") {
            wheel_inv = v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("on");
        }
        if let Some(v) = custom.get("vehicle_auto_center")
            && let Some(mode) = AutoCenterMode::parse(v)
        {
            auto_center = mode;
        }
        if controls_mode() == ControlsMode::Auto
            && let Some(v) = custom.get("enabled")
        {
            enabled = !(v == "0" || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("off"));
        }
        if let Some(v) = custom.get("keyboard_driving") {
            keyboard_driving = v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("on");
        }

        let bindings = Arc::new(build_bindings(&custom));
        tracing::info!(
            sensitivity = sens,
            invert_y,
            wheel_invert = wheel_inv,
            binds = bindings.buttons.len(),
            "mouse & keyboard config ready"
        );

        let live = LiveStore {
            path: loaded_path.unwrap_or_else(default_controls_save_path),
            raw_text,
            entries: custom,
            bindings,
            sens,
            invert_y,
            wheel_invert: wheel_inv,
            vehicle_auto_center: auto_center,
            keyboard_driving,
            enabled,
        };
        sync_atomics(&live);
        Mutex::new(live)
    })
}

/// Returns the active bindings snapshot (cached per thread via `CONFIG_REV` so
/// the 8 ms poll never contends on `store()` unless settings were edited).
fn load_config() -> Arc<Bindings> {
    if !STORE_INIT.load(Ordering::Acquire) {
        let _ = store();
    }
    thread_local! {
        static CACHE: std::cell::RefCell<Option<(u64, Arc<Bindings>)>> = const { std::cell::RefCell::new(None) };
    }
    let rev = CONFIG_REV.load(Ordering::Acquire);
    CACHE.with(|cell| {
        if let Some((cached_rev, ref b)) = *cell.borrow()
            && cached_rev == rev
        {
            return Arc::clone(b);
        }
        let guard = store().lock().unwrap_or_else(|e| e.into_inner());
        let b = Arc::clone(&guard.bindings);
        let cur_rev = CONFIG_REV.load(Ordering::Acquire);
        drop(guard);
        *cell.borrow_mut() = Some((cur_rev, Arc::clone(&b)));
        b
    })
}

fn mutate_and_save(f: impl FnOnce(&mut LiveStore)) -> Result<PathBuf, String> {
    let mut guard = store().lock().unwrap_or_else(|e| e.into_inner());
    f(&mut guard);
    guard.bindings = Arc::new(build_bindings(&guard.entries));
    let saved = save_atomic(&guard.path, &guard.raw_text);
    sync_atomics(&guard);
    saved.map(|()| guard.path.clone()).map_err(|e| e.to_string())
}

pub(crate) fn controls_path() -> PathBuf {
    store().lock().unwrap_or_else(|e| e.into_inner()).path.clone()
}

pub(crate) fn set_capturing_rebind(capturing: bool) {
    REBIND_CAPTURING.store(capturing, Ordering::Relaxed);
    REBIND_MOUSE_VK.store(0, Ordering::Relaxed);
}

pub(crate) fn take_rebind_mouse_vk() -> Option<u8> {
    match REBIND_MOUSE_VK.swap(0, Ordering::Relaxed) {
        0 => None,
        vk => Some(vk),
    }
}

pub(crate) fn live_enabled() -> bool {
    mnk_enabled()
}

pub(crate) fn set_live_enabled(on: bool) -> Result<PathBuf, String> {
    if controls_mode() == ControlsMode::Pad {
        return Err("fixed by LARP_CONTROLS=pad".to_owned());
    }
    mutate_and_save(|s| {
        s.enabled = on;
        let val = if on { "1" } else { "0" };
        s.entries.insert("enabled".to_owned(), val.to_owned());
        s.raw_text = upsert_ini_key(&s.raw_text, "enabled", &[], val);
    })
}

pub(crate) fn set_sensitivity(sens: f32) -> Result<PathBuf, String> {
    let clamped = sens.clamp(MIN_SENS, MAX_SENS);
    mutate_and_save(|s| {
        s.sens = clamped;
        let val = format!("{clamped:.2}");
        s.entries.insert("sensitivity".to_owned(), val.clone());
        s.entries.remove("mouse_sensitivity");
        s.raw_text = upsert_ini_key(&s.raw_text, "sensitivity", &["mouse_sensitivity"], &val);
    })
}

pub(crate) fn adjust_sensitivity(factor: f32) -> f32 {
    let cur = look_sensitivity();
    let next = (cur * factor).clamp(MIN_SENS, MAX_SENS);
    let _ = set_sensitivity(next);
    next
}

/// The F10 menu wrote `key` to `controls.ini`: the live store takes it too, or the
/// next key rebind would save the old value back over it.
pub(crate) fn note_menu_value(key: &str, value: &str) {
    let mut s = store().lock().unwrap_or_else(|e| e.into_inner());
    let on = value == "1";
    match key {
        "sensitivity" => match value.parse::<f32>() {
            Ok(v) => {
                s.sens = v.clamp(MIN_SENS, MAX_SENS);
                s.entries.remove("mouse_sensitivity");
            }
            Err(_) => return,
        },
        "invert_y" => s.invert_y = on,
        "wheel_invert" => s.wheel_invert = on,
        "vehicle_auto_center" => {
            s.vehicle_auto_center = match value {
                "auto" => AutoCenterMode::Auto,
                "0" => AutoCenterMode::Off,
                _ => AutoCenterMode::On,
            }
        }
        _ => return,
    }
    let aliases: &[&str] = if key == "sensitivity" { &["mouse_sensitivity"] } else { &[] };
    s.entries.insert(key.to_owned(), value.to_owned());
    s.raw_text = upsert_ini_key(&s.raw_text, key, aliases, value);
    sync_atomics(&s);
}

pub(crate) fn set_invert_y(on: bool) -> Result<PathBuf, String> {
    mutate_and_save(|s| {
        s.invert_y = on;
        let val = if on { "1" } else { "0" };
        s.entries.insert("invert_y".to_owned(), val.to_owned());
        s.raw_text = upsert_ini_key(&s.raw_text, "invert_y", &[], val);
    })
}

pub(crate) fn wheel_invert() -> bool {
    let _ = load_config();
    WHEEL_INVERT.load(Ordering::Relaxed)
}

pub(crate) fn set_wheel_invert(on: bool) -> Result<PathBuf, String> {
    mutate_and_save(|s| {
        s.wheel_invert = on;
        let val = if on { "1" } else { "0" };
        s.entries.insert("wheel_invert".to_owned(), val.to_owned());
        s.raw_text = upsert_ini_key(&s.raw_text, "wheel_invert", &[], val);
    })
}

pub(crate) fn set_vehicle_auto_center_mode(mode: AutoCenterMode) -> Result<PathBuf, String> {
    mutate_and_save(|s| {
        s.vehicle_auto_center = mode;
        let val = mode.ini_value();
        s.entries
            .insert("vehicle_auto_center".to_owned(), val.to_owned());
        s.raw_text = upsert_ini_key(&s.raw_text, "vehicle_auto_center", &[], val);
    })
}

/// Saves whether W/S should drive the vehicle throttle and brake. The hook
/// reads this preference at title startup, so the setting takes effect after a restart.
pub(crate) fn set_keyboard_driving(on: bool) -> Result<PathBuf, String> {
    mutate_and_save(|s| {
        s.keyboard_driving = on;
        let val = if on { "1" } else { "0" };
        s.entries
            .insert("keyboard_driving".to_owned(), val.to_owned());
        s.raw_text = upsert_ini_key(&s.raw_text, "keyboard_driving", &[], val);
    })
}

fn key_text(keys: &[u8]) -> String {
    keys.iter().copied().map(vk_name).collect::<Vec<_>>().join(", ")
}

fn default_binding_text(meta: &ControlMeta, rdr2_on_foot: bool) -> &'static str {
    match (rdr2_on_foot, meta.key) {
        (true, "map") => "M",
        (true, "radar") => "LAlt",
        (true, "focus") => "CapsLock, Mouse3",
        (true, "right_stick_mouse") => "None",
        _ => meta.default_text,
    }
}

fn shown_binding(s: &LiveStore, meta: &ControlMeta) -> String {
    match configured_keys(&s.entries, meta.key) {
        None => default_binding_text(meta, s.bindings.rdr2_on_foot).to_owned(),
        Some(keys) if keys.is_empty() => "(unbound)".to_owned(),
        Some(keys) => {
            let single = matches!(
                meta.key,
                "move_up" | "move_down" | "move_left" | "move_right"
                    | "aim_key" | "shoot_key" | "handbrake" | "right_stick_mouse"
            );
            key_text(if single { &keys[..1] } else { &keys })
        }
    }
}

pub(crate) fn format_binding(control_key: &str) -> String {
    let Some(meta) = CONTROLS.iter().find(|m| m.key == control_key) else {
        return "(unknown)".to_owned();
    };
    let guard = store().lock().unwrap_or_else(|e| e.into_inner());
    shown_binding(&guard, meta)
}

pub(crate) fn rebind_control(control_key: &str, raw_vk: u8) -> Result<(String, PathBuf), String> {
    let meta = CONTROLS
        .iter()
        .find(|m| m.key == control_key)
        .ok_or_else(|| format!("unknown control: {control_key}"))?;
    let vk = normalize_rebind_vk(raw_vk);
    let name = vk_name(vk);
    let mut text = String::new();
    let path = mutate_and_save(|s| {
        // The control's other keys stay: only its first key is replaced (cover's
        // "Q, MOUSE3" rebound to E is "E, MOUSE3"). (Darner b8296fb4.)
        let current = configured_keys(&s.entries, meta.key)
            .map_or_else(|| default_binding_text(meta, s.bindings.rdr2_on_foot).to_owned(), |keys| key_text(&keys));
        text = rebound_text(&current, &name);
        for &name in meta.names {
            s.entries.remove(name);
        }
        s.entries.insert(meta.key.to_owned(), text.clone());
        s.raw_text = upsert_ini_key(&s.raw_text, meta.key, meta.names, &text);
    })?;
    Ok((text, path))
}

/// A control's key text after a menu rebind to `name`: `current` unchanged when it
/// has `name` already, else `name` in place of its first key, the others kept.
fn rebound_text(current: &str, name: &str) -> String {
    let keys: Vec<&str> = current
        .split(',')
        .map(str::trim)
        .filter(|k| !k.is_empty() && !k.eq_ignore_ascii_case("none") && !k.eq_ignore_ascii_case("unbound"))
        .collect();
    if keys.iter().any(|k| k.eq_ignore_ascii_case(name)) {
        return keys.join(", ");
    }
    std::iter::once(name).chain(keys.into_iter().skip(1)).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod rebind_text_tests {
    use super::rebound_text;

    #[test]
    fn a_rebind_keeps_the_other_keys() {
        assert_eq!(rebound_text("Q, MOUSE3", "E"), "E, MOUSE3");
        assert_eq!(rebound_text("Q, MOUSE3", "MOUSE3"), "Q, MOUSE3");
        assert_eq!(rebound_text("none", "E"), "E");
        assert_eq!(rebound_text("Shift", "E"), "E");
    }
}

pub(crate) fn clear_control(control_key: &str) -> Result<PathBuf, String> {
    let meta = CONTROLS
        .iter()
        .find(|m| m.key == control_key)
        .ok_or_else(|| format!("unknown control: {control_key}"))?;
    mutate_and_save(|s| {
        for &name in meta.names {
            s.entries.remove(name);
        }
        s.entries.insert(meta.key.to_owned(), "none".to_owned());
        s.raw_text = upsert_ini_key(&s.raw_text, meta.key, meta.names, "none");
    })
}

/// A legacy backup may name a preset. LX exports its actual bindings because
/// the native defaults depend on the active layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Profile {
    Classic,
    StandardFps,
    Custom,
}

impl Profile {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "classic" | "standard" => Some(Self::Classic),
            "standard-fps" | "standard_fps" => Some(Self::StandardFps),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(crate) struct ControlsImport {
    pub(crate) profile: Option<Profile>,
    pub(crate) enabled: Option<bool>,
    pub(crate) sensitivity: Option<f32>,
    pub(crate) invert_y: Option<bool>,
    pub(crate) wheel_invert: Option<bool>,
    pub(crate) vehicle_auto_center: Option<AutoCenterMode>,
    pub(crate) keyboard_driving: Option<bool>,
    pub(crate) wheel_phone_back: Option<bool>,
    pub(crate) map_key_speed: Option<f32>,
    /// A canonical control and checked key text, or None to remove its override.
    pub(crate) binds: Vec<(&'static str, Option<String>)>,
}

impl ControlsImport {
    pub(crate) fn count(&self) -> usize {
        self.binds.len()
            + [
                self.profile.is_some(),
                self.enabled.is_some(),
                self.sensitivity.is_some(),
                self.invert_y.is_some(),
                self.wheel_invert.is_some(),
                self.vehicle_auto_center.is_some(),
                self.keyboard_driving.is_some(),
                self.wheel_phone_back.is_some(),
                self.map_key_speed.is_some(),
            ]
            .into_iter()
            .filter(|&set| set)
            .count()
    }
}

/// The map's keyboard stick multiplier. Missing or invalid values keep full deflection.
pub(crate) fn parse_map_key_speed(text: &str) -> Option<f32> {
    text.trim().parse::<f32>().ok().filter(|factor| (0.1..=1.0).contains(factor))
}

pub(crate) fn map_key_speed() -> f32 {
    load_config().map_key_speed()
}

/// Settings-file binding text. Validate every token before editing a live file.
pub(crate) fn clean_binding(text: &str) -> Option<String> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("default") {
        return Some("default".to_owned());
    }
    if is_unbound(text) {
        return Some("none".to_owned());
    }
    let mut keys = Vec::new();
    for part in text.split(',') {
        let key = parse_vk(part)?;
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    Some(key_text(&keys))
}

fn all_binding_names() -> impl Iterator<Item = &'static str> {
    CONTROLS.iter().map(|meta| meta.key).chain(INI_ONLY_BINDINGS.iter().copied())
}

fn binding_text(entries: &HashMap<String, String>, key: &str) -> String {
    match configured_keys(entries, key) {
        None => "default".to_owned(),
        Some(keys) if keys.is_empty() => "none".to_owned(),
        Some(keys) => key_text(&keys),
    }
}

fn ini_flag(on: bool) -> &'static str {
    if on { "1" } else { "0" }
}

/// All persistent Controls values, read under one lock.
pub(crate) fn backup_controls() -> Vec<(&'static str, String)> {
    let guard = store().lock().unwrap_or_else(|e| e.into_inner());
    control_entries(&guard)
}

fn control_entries(s: &LiveStore) -> Vec<(&'static str, String)> {
    let enabled = !s.entries.get("enabled").is_some_and(|v| {
        v == "0" || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("off")
    });
    let mut values = vec![
        ("profile", "custom".to_owned()),
        ("enabled", ini_flag(enabled).to_owned()),
        ("sensitivity", s.sens.to_string()),
        ("invert_y", ini_flag(s.invert_y).to_owned()),
        ("wheel_invert", ini_flag(s.wheel_invert).to_owned()),
        ("vehicle_auto_center", s.vehicle_auto_center.ini_value().to_owned()),
        ("keyboard_driving", ini_flag(s.keyboard_driving).to_owned()),
        ("wheel_phone_back", ini_flag(s.bindings.wheel_phone_back).to_owned()),
        ("map_key_speed", s.bindings.map_key_speed().to_string()),
    ];
    values.extend(all_binding_names().map(|key| (key, binding_text(&s.entries, key))));
    values
}

fn save_controls_import(current: &mut LiveStore, import: &ControlsImport) -> std::io::Result<()> {
    let mut next = current.clone();
    // Keep other keys, including on-disk edits made after the runtime loaded.
    next.raw_text = match std::fs::read(&current.path) {
        Ok(bytes) => decode_controls(&bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => current.raw_text.clone(),
        Err(e) => return Err(e),
    };
    let text = &mut next.raw_text;
    if matches!(import.profile, Some(Profile::Classic | Profile::StandardFps)) {
        for key in all_binding_names() {
            let (_, names) = binding_spec(key).expect("binding metadata");
            *text = edit_ini_key(text, key, names, None);
        }
        if import.profile == Some(Profile::StandardFps) {
            *text = upsert_ini_key(text, "crouch", &[], "Shift");
            *text = upsert_ini_key(text, "sprint", &[], "Ctrl");
        }
    }
    for (key, value) in &import.binds {
        if let Some((key, names)) = binding_spec(key) {
            *text = edit_ini_key(text, key, names, value.as_deref());
        }
    }
    for (key, value, live) in [
        ("enabled", import.enabled, &mut next.enabled),
        ("invert_y", import.invert_y, &mut next.invert_y),
        ("wheel_invert", import.wheel_invert, &mut next.wheel_invert),
        ("keyboard_driving", import.keyboard_driving, &mut next.keyboard_driving),
    ] {
        if let Some(on) = value {
            *live = on;
            *text = upsert_ini_key(text, key, &[], ini_flag(on));
        }
    }
    if let Some(on) = import.wheel_phone_back {
        *text = upsert_ini_key(text, "wheel_phone_back", &[], ini_flag(on));
    }
    if let Some(factor) = import.map_key_speed {
        *text = upsert_ini_key(text, "map_key_speed", &[], &factor.to_string());
    }
    if let Some(value) = import.sensitivity {
        next.sens = value;
        *text = upsert_ini_key(text, "sensitivity", &["mouse_sensitivity"], &value.to_string());
    }
    if let Some(mode) = import.vehicle_auto_center {
        next.vehicle_auto_center = mode;
        *text = upsert_ini_key(text, "vehicle_auto_center", &[], mode.ini_value());
    }

    next.entries = parse_ini_text(&next.raw_text);
    next.bindings = Arc::new(build_bindings_for(&next.entries, current.bindings.rdr2_on_foot));
    // Publish only after the config was committed.
    save_atomic(&next.path, &next.raw_text)?;
    *current = next;
    Ok(())
}

pub(crate) fn import_controls(import: &ControlsImport) -> Result<PathBuf, String> {
    let mut guard = store().lock().unwrap_or_else(|e| e.into_inner());
    save_controls_import(&mut guard, import).map_err(|error| error.to_string())?;
    sync_atomics(&guard);
    Ok(guard.path.clone())
}

#[cfg(test)]
mod backup_binding_tests {
    use super::*;

    fn store_from(path: PathBuf, text: &str, rdr2: bool) -> LiveStore {
        let entries = parse_ini_text(text);
        let bindings = Arc::new(build_bindings_for(&entries, rdr2));
        LiveStore {
            path, raw_text: text.to_owned(), entries, bindings, sens: 1.0, invert_y: false,
            wheel_invert: false, vehicle_auto_center: AutoCenterMode::Auto, keyboard_driving: false, enabled: true,
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("larp-controls-{name}-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn f10_and_runtime_keep_lx_legacy_precedence() {
        let text = "moveup = Up, Mouse4
move_up = Down
menu = nope
start = F1
                    x = F2
jump = F3
melee = Mouse3
view = none
back = F4
                    focus = invalid
left_stick_drag = invalid
";
        let s = store_from(PathBuf::new(), text, true);
        let meta = CONTROLS.iter().find(|m| m.key == "move_up").unwrap();
        assert_eq!(s.bindings.move_up, 0x26);
        assert_eq!(shown_binding(&s, meta), "Up");
        assert_eq!(binding_text(&s.entries, "move_up"), "Up, Mouse4");
        assert_eq!(binding_text(&s.entries, "menu"), "F1");
        assert_eq!(binding_text(&s.entries, "view"), "none");
        assert_eq!(binding_text(&s.entries, "jump"), "F2");
        let x: Vec<_> = s.bindings.buttons.iter().filter(|&&(_, bit)| bit == X).copied().collect();
        assert_eq!(x, [(0x71, X)]);
        assert_eq!(s.bindings.focus_vks, [0x14]);
        assert!(s.bindings.left_drag_vks.is_empty());
        assert_eq!(binding_text(&s.entries, "focus"), "CapsLock");
        assert_eq!(binding_text(&s.entries, "left_stick_drag"), "none");
    }

    #[test]
    fn backup_restores_default_explicit_and_none_without_losing_native_controls() {
        let original = store_from(
            PathBuf::new(),
            "moveup = W, Mouse5
jump = F4
melee = Mouse3
confirm = F8
pause = P
map = none
             radar = SEMICOLON
vehicle_horn = H
vehicle_radio = F6
vehicle_lights = NONE
             right_stick_mouse = RAlt
right_stick_up = I, U
left_stick_drag = Mouse4, F7
wheel_phone_back = 0
",
            true,
        );
        let dir = scratch("roundtrip");
        let path = dir.join("controls.ini");
        let stale = "; keep this comment
moveup = Up
move_up = J
x = F2
melee = Q
                     cancel = F8
pause = F8
map = F9
custom_keep = original
";
        std::fs::write(&path, stale).unwrap();
        let mut target = store_from(path.clone(), stale, true);
        // An external edit after loading must survive an import as well.
        std::fs::write(&path, format!("{stale}custom_keep = latest
")).unwrap();
        let entries = control_entries(&original);
        let import = ControlsImport {
            profile: Some(Profile::Custom),
            wheel_phone_back: Some(false),
            binds: entries.into_iter().filter_map(|(key, text)| {
                binding_spec(key)?;
                Some((key, (text != "default").then_some(text)))
            }).collect(),
            ..Default::default()
        };
        save_controls_import(&mut target, &import).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert_eq!(target.bindings, original.bindings);
        for (key, expected) in [
            ("move_up", "W, Mouse5"), ("jump", "F4"), ("pause", "P"), ("map", "none"),
            ("cancel", "default"), ("radar", "Semicolon"), ("confirm", "F8"),
            ("vehicle_horn", "H"), ("vehicle_radio", "F6"), ("vehicle_lights", "none"),
            ("left_stick_drag", "Mouse4, F7"), ("right_stick_mouse", "RAlt"),
        ] {
            assert_eq!(binding_text(&target.entries, key), expected);
        }
        for dead in ["moveup", "x", "melee", "cancel"] {
            assert!(!target.entries.contains_key(dead), "{dead} in {saved}");
        }
        assert!(saved.contains("; keep this comment"));
        assert_eq!(target.entries.get("custom_keep").map(String::as_str), Some("latest"));
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn importing_native_preset_keeps_layout_defaults_and_explicit_overrides() {
        let dir = scratch("preset");
        let path = dir.join("controls.ini");
        let mut s = store_from(path.clone(), "map = F9
radar = F8
melee = F7
custom = keep
", true);
        let import = ControlsImport {
            profile: Some(Profile::StandardFps),
            binds: vec![("sprint", Some("LAlt".to_owned()))],
            ..Default::default()
        };
        save_controls_import(&mut s, &import).unwrap();
        assert_eq!(binding_text(&s.entries, "map"), "default");
        assert_eq!(binding_text(&s.entries, "jump"), "default");
        assert!(s.bindings.buttons.contains(&(b'M', MENU)));
        assert!(s.bindings.buttons.contains(&(0xa4, DOWN)));
        assert!(s.bindings.buttons.contains(&(0xa4, A)));
        assert!(s.bindings.buttons.contains(&(0x10, LEFT_STICK)));
        assert_eq!(s.entries.get("custom").map(String::as_str), Some("keep"));
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn map_key_speed_uses_the_same_file_and_backup_as_bindings() {
        let dir = scratch("map-key-speed");
        let path = dir.join("controls.ini");
        let raw = "# Keep this comment\nmoveup = E\nwheel_invert = 1\n";
        std::fs::write(&path, raw).unwrap();
        let mut live = store_from(path.clone(), raw, true);
        assert_eq!(live.bindings.map_key_speed(), 1.0);

        let import = ControlsImport { map_key_speed: Some(0.4), ..Default::default() };
        save_controls_import(&mut live, &import).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("# Keep this comment\nmoveup = E\nwheel_invert = 1"));
        assert_eq!(live.bindings.move_up, b'E');
        assert!(live.bindings.rdr2_on_foot);
        assert_eq!(build_bindings_for(&parse_ini_text(&saved), true).map_key_speed(), 0.4);
        assert!(control_entries(&live).contains(&("map_key_speed", "0.4".to_owned())));

        let blocked = path.with_extension("ini.new");
        std::fs::create_dir(&blocked).unwrap();
        let failed = ControlsImport { map_key_speed: Some(0.75), ..Default::default() };
        assert!(save_controls_import(&mut live, &failed).is_err());
        assert_eq!(live.bindings.map_key_speed(), 0.4);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);

        std::fs::remove_dir(blocked).unwrap();
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn a_failed_controls_write_preserves_disk_and_live_bindings() {
        let dir = scratch("failure");
        let path = dir.join("controls.ini");
        let blocked = path.with_extension("ini.new");
        let text = "confirm = F8
unknown = keep
";
        std::fs::write(&path, text).unwrap();
        std::fs::create_dir(&blocked).unwrap();
        let mut s = store_from(path.clone(), text, true);
        let before = s.clone();
        let import = ControlsImport { binds: vec![("confirm", None)], ..Default::default() };
        assert!(save_controls_import(&mut s, &import).is_err());
        assert_eq!(s.raw_text, before.raw_text);
        assert!(Arc::ptr_eq(&s.bindings, &before.bindings));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        std::fs::remove_dir(blocked).unwrap();
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}

fn default_vehicle_auto_center() -> AutoCenterMode {
    std::env::var("LARP_VEHICLE_AUTO_CENTER")
        .or_else(|_| std::env::var("DARNER_VEHICLE_AUTO_CENTER"))
        .ok()
        .and_then(|value| AutoCenterMode::parse(&value))
        .unwrap_or(AutoCenterMode::Auto)
}

fn default_controls_ini_text(keyboard_driving: bool) -> String {
    let mut lines = vec![
        "# Mouse & Keyboard controls for larp (editable live via F10 -> Controls)".to_owned(),
        "enabled = 1".to_owned(),
        "sensitivity = 1.00".to_owned(),
        "invert_y = 0".to_owned(),
        "wheel_invert = 0".to_owned(),
        format!(
            "keyboard_driving = {}",
            if keyboard_driving { "1" } else { "0" }
        ),
    ];
    for m in CONTROLS {
        lines.push(format!("{} = {}", m.key, m.default_text));
    }
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

pub(crate) fn reset_defaults() -> Result<PathBuf, String> {
    mutate_and_save(|s| {
        s.raw_text = default_controls_ini_text(s.keyboard_driving);
        s.entries = parse_ini_text(&s.raw_text);
        s.sens = 1.0;
        s.invert_y = false;
        s.wheel_invert = false;
        s.vehicle_auto_center = default_vehicle_auto_center();
        s.enabled = controls_mode() != ControlsMode::Pad;
    })
}

pub(crate) fn reset_standard_fps() -> Result<PathBuf, String> {
    mutate_and_save(|s| {
        let mut text = default_controls_ini_text(s.keyboard_driving);
        text = upsert_ini_key(&text, "crouch", &["ls"], "Shift");
        text = upsert_ini_key(&text, "sprint", &["a"], "Ctrl");
        s.raw_text = text;
        s.entries = parse_ini_text(&s.raw_text);
        s.sens = 1.0;
        s.invert_y = false;
        s.wheel_invert = false;
        s.vehicle_auto_center = default_vehicle_auto_center();
        s.enabled = controls_mode() != ControlsMode::Pad;
    })
}

/// The keys mouse & keyboard binds to each gamepad control (`controls.ini`,
/// or the defaults), first choice first: what the key-cap prompts show
/// (`larp_game::prompts::use_bound_keys`). Right-stick directions include the
/// keyboard fallback as well as mouse look.
pub fn bound_keys() -> Vec<(larp_core::pad::PadControl, Vec<u8>)> {
    let cfg = load_config();
    bound_keys_of(&cfg)
}

fn mapped_buttons(cfg: &Bindings, driving: bool) -> impl Iterator<Item = &(u8, u32)> {
    let contextual = if driving { &cfg.driving_buttons } else { &cfg.walking_buttons };
    contextual.iter().chain(&cfg.buttons)
}

fn bound_keys_of(cfg: &Bindings) -> Vec<(larp_core::pad::PadControl, Vec<u8>)> {
    use larp_core::pad::PadControl as C;
    // Virtual keys of the mouse buttons, as `prompts::key_label` names them.
    const VK_LBUTTON: u8 = 0x01;
    const VK_RBUTTON: u8 = 0x02;
    const VK_MBUTTON: u8 = 0x04;
    const VK_XBUTTON1: u8 = 0x05;
    const VK_XBUTTON2: u8 = 0x06;

    // In the order `load_config` binds them, which puts a control's named
    // action (sprint, enter_vehicle, interact, ...) before its extra keys.
    let keys = |bit: u32| -> Vec<u8> {
        let mut found: Vec<u8> = Vec::new();
        for &(vk, bound) in mapped_buttons(cfg, false) {
            if bound == bit && !found.contains(&vk) {
                found.push(vk);
            }
        }
        found
    };
    // A side mouse button that moves the right stick no longer also presses
    // the shoulder fallback it would otherwise have.
    let shoulder = |bit: u32| -> Vec<u8> {
        let mut found = keys(bit);
        found.retain(|&vk| !(matches!(vk, VK_XBUTTON1 | VK_XBUTTON2) && movement_key(cfg, vk)));
        found
    };
    let then = |mut first: Vec<u8>, more: &[u8]| -> Vec<u8> {
        for &vk in more {
            if vk != 0 && !first.contains(&vk) {
                first.push(vk);
            }
        }
        first
    };
    let one = |vk: u8| if vk != 0 { vec![vk] } else { Vec::new() };
    let mouse_claimed = |vk: u8| {
        mapped_buttons(cfg, false).any(|&(k, _)| k == vk)
            || cfg.focus_vks.contains(&vk)
            || cfg.left_trigger_vk == vk
            || cfg.right_trigger_vk == vk
            || cfg.left_drag_vks.contains(&vk)
            || cfg.right_drag_vks.contains(&vk)
            || movement_key(cfg, vk)
    };
    let then_mouse = |first: Vec<u8>, vk: u8| -> Vec<u8> {
        if mouse_claimed(vk) {
            first
        } else {
            then(first, &[vk])
        }
    };
    vec![
        (C::Menu, keys(MENU)),
        (C::View, keys(VIEW)),
        (C::A, keys(A)),
        (C::B, keys(B)),
        (C::X, keys(X)),
        (C::Y, keys(Y)),
        (C::Up, keys(UP)),
        (C::Down, keys(DOWN)),
        (C::Left, keys(LEFT)),
        (C::Right, keys(RIGHT)),
        (C::LeftShoulder, then_mouse(shoulder(LEFT_SHOULDER), VK_XBUTTON1)),
        (C::RightShoulder, then_mouse(shoulder(RIGHT_SHOULDER), VK_XBUTTON2)),
        (C::LeftStick, keys(LEFT_STICK)),
        (C::RightStick, then_mouse(keys(RIGHT_STICK), VK_MBUTTON)),
        // The mouse buttons are the triggers first (`mnk_pad`): aim and shoot.
        (C::LeftTrigger, then(vec![VK_RBUTTON], &[cfg.left_trigger_vk])),
        (C::RightTrigger, then(vec![VK_LBUTTON], &[cfg.right_trigger_vk])),
        (C::LeftStickUp, one(cfg.move_up)),
        (C::LeftStickDown, one(cfg.move_down)),
        (C::LeftStickLeft, one(cfg.move_left)),
        (C::LeftStickRight, one(cfg.move_right)),
        (C::RightStickUp, cfg.right_stick_up.clone()),
        (C::RightStickDown, cfg.right_stick_down.clone()),
        (C::RightStickLeft, cfg.right_stick_left.clone()),
        (C::RightStickRight, cfg.right_stick_right.clone()),
    ]
}

pub fn mouse_captured() -> bool {
    CAPTURED.load(Ordering::Relaxed)
}

pub(super) fn discard_motion() {
    RAW_MOTION.store(0, Ordering::Relaxed);
    WHEEL_ACCUM.store(0, Ordering::Relaxed);
    WHEEL_GAP.store(false, Ordering::Relaxed);
    MOUSE_PRESSED.store(0, Ordering::Relaxed);
    // A puzzle drag or the right-stick hold ends with the motion: nothing of it
    // is left for the next capture. (larp 9112afa7.)
    RIGHT_STICK_MOUSE_ACTIVE.store(false, Ordering::Relaxed);
    *DRAG_STICKS.lock().unwrap_or_else(|e| e.into_inner()) = DragSticks::new();
    crate::mousehook::clear_motion();
    let mut f = LOOK_FILTER.lock().unwrap_or_else(|e| e.into_inner());
    f.vx = 0.0;
    f.vy = 0.0;
    f.last = None;
    f.last_motion = None;
}

/// The look sensitivity (`controls.ini` `sensitivity`, `LARP_MOUSE_SENS`; 1.0 by default),
/// also the direct camera's multiplier (`mousehook`).
pub fn look_sensitivity() -> f32 {
    let _ = load_config();
    f32::from_bits(SENS_BITS.load(Ordering::Relaxed)).max(0.01)
}

/// Vehicle camera auto-center mode (`vehicle_auto_center`, `LARP_VEHICLE_AUTO_CENTER`).
pub fn vehicle_auto_center_mode() -> AutoCenterMode {
    let _ = load_config();
    AutoCenterMode::from_u8(VEHICLE_AUTO_CENTER_MODE.load(Ordering::Relaxed))
}

/// Whether the title's vehicle camera auto-center is enabled (`on` or `auto`).
pub fn vehicle_auto_center() -> bool {
    vehicle_auto_center_mode() != AutoCenterMode::Off
}

/// Whether keyboard driving is asked for (`keyboard_driving`,
/// `LARP_KEYBOARD_DRIVING`; off by default). `crate::vehicle::keyboard_driving`
/// says whether it is on.
pub fn keyboard_driving_wanted() -> bool {
    let _ = load_config();
    KEYBOARD_DRIVING.load(Ordering::Relaxed)
}

/// Whether the mouse's vertical look is inverted (`invert_y`).
pub fn look_invert_y() -> bool {
    let _ = load_config();
    INVERT_Y.load(Ordering::Relaxed)
}

#[cfg(windows)]
fn register_raw_mouse(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    if let Some(owner) = raw_sink::source() {
        return owner == hwnd;
    }
    if hwnd.is_null() {
        return false;
    }
    if RAW_WINDOW.load(Ordering::Relaxed) == hwnd {
        return true;
    }

    let _ = load_config();
    if !set_raw_target(hwnd, 0) {
        tracing::warn!(error = %std::io::Error::last_os_error(), "mouse: Raw Input registration failed");
        return false;
    }

    RAW_WINDOW.store(hwnd, Ordering::Relaxed);
    tracing::info!("mouse: Raw Input registered for KB+M camera control");
    true
}

#[cfg(windows)]
fn set_raw_target(hwnd: HWND, flags: u32) -> bool {
    use windows_sys::Win32::UI::Input::{RAWINPUTDEVICE, RegisterRawInputDevices};
    let device = RAWINPUTDEVICE {
        usUsagePage: 0x01, // HID_USAGE_PAGE_GENERIC
        usUsage: 0x02,     // HID_USAGE_GENERIC_MOUSE
        dwFlags: flags,
        hwndTarget: hwnd,
    };
    // SAFETY: the window is live, or NULL for explicit removal of this game's mouse registration.
    unsafe { RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32) != 0 }
}

#[cfg(windows)]
fn clip_client(hwnd: HWND) -> bool {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::{ClipCursor, GetClientRect};

    // SAFETY: the window is ours and the coordinate buffers are initialized.
    unsafe {
        let mut client = RECT::default();
        if GetClientRect(hwnd, &mut client) == 0 || client.right <= 0 || client.bottom <= 0 {
            return false;
        }
        let mut top_left = POINT { x: client.left, y: client.top };
        let mut bottom_right = POINT { x: client.right, y: client.bottom };
        if ClientToScreen(hwnd, &mut top_left) == 0 || ClientToScreen(hwnd, &mut bottom_right) == 0 {
            return false;
        }
        ClipCursor(&RECT {
            left: top_left.x,
            top: top_left.y,
            right: bottom_right.x,
            bottom: bottom_right.y,
        }) != 0
    }
}

/// When the captured cursor's clip was last checked (µs, `super::now`).
#[cfg(windows)]
static CLIP_CHECKED_AT: AtomicU64 = AtomicU64::new(0);
/// How often [`keep_clipped`] checks the clip at most, unless forced.
#[cfg(windows)]
const CLIP_CHECK_US: u64 = 50_000;

/// Whether a check of the clip is due at `now`, the last at `last` (µs).
#[cfg(windows)]
fn clip_check_due(now: u64, last: u64, force: bool) -> bool {
    force || now.saturating_sub(last) >= CLIP_CHECK_US
}

/// Puts the captured cursor's clip back if it is not the window's client
/// area any more (larp #3189). Windows drops or replaces a clip when another
/// window takes the front even for a moment, or on position and display
/// changes; the cursor then moved freely and clicks landed behind the game.
/// Checked on raw mouse input at most every 50 ms, and at once on those
/// messages; only while this window is in front.
#[cfg(windows)]
fn keep_clipped(hwnd: HWND, force: bool) {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetClipCursor, GetForegroundWindow};

    let now = super::now();
    if !clip_check_due(now, CLIP_CHECKED_AT.load(Ordering::Relaxed), force) {
        return;
    }
    CLIP_CHECKED_AT.store(now, Ordering::Relaxed);
    // SAFETY: plain calls on our window with local out values.
    unsafe {
        if GetForegroundWindow() != hwnd {
            return;
        }
        let mut client = RECT::default();
        if GetClientRect(hwnd, &mut client) == 0 || client.right <= 0 || client.bottom <= 0 {
            return;
        }
        let mut top_left = POINT { x: client.left, y: client.top };
        let mut bottom_right = POINT { x: client.right, y: client.bottom };
        if ClientToScreen(hwnd, &mut top_left) == 0 || ClientToScreen(hwnd, &mut bottom_right) == 0 {
            return;
        }
        let mut clip = RECT::default();
        let same = GetClipCursor(&mut clip) != 0
            && (clip.left, clip.top, clip.right, clip.bottom)
                == (top_left.x, top_left.y, bottom_right.x, bottom_right.y);
        if !same {
            let _ = clip_client(hwnd);
        }
    }
}

#[cfg(windows)]
fn capture_for(hwnd: HWND) -> Option<MouseCapture> {
    MOUSE_CAPTURE.with(|state| state.get().filter(|capture| capture.window == hwnd))
}

#[cfg(windows)]
fn report_mouse(capture: MouseCapture, relative: Option<bool>) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{CURSORINFO, CURSOR_SHOWING, GetCursorInfo};

    let mut info = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
    // SAFETY: GetCursorInfo writes a CURSORINFO initialized with its size.
    let visible = (unsafe { GetCursorInfo(&mut info) } != 0).then_some(
        info.flags & CURSOR_SHOWING != 0
            && !info.hCursor.is_null()
            && info.hCursor != capture.transparent,
    );
    if let Some(relative) = relative {
        tracing::info!(?visible, relative, "mouse: first movement while captured");
    } else {
        tracing::info!(?visible, "mouse: captured for camera look");
    }
}

/// Capture belongs to the window thread. Nudge it after a temporary release
/// so opening and closing the map with a pad needs no mouse movement.
#[cfg(windows)]
pub(super) fn retake_after_release() {
    use windows_sys::Win32::UI::WindowsAndMessaging as wm;

    let hwnd = RETAKE_WINDOW.load(Ordering::Relaxed);
    if hwnd.is_null() || crate::settings::is_open() {
        return;
    }
    let now = super::now();
    if LAST_RETAKE_POLL_US.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |last| {
        (last == 0 || now.saturating_sub(last) >= 100_000).then_some(now)
    }).is_err() {
        return;
    }
    // The window thread checks focus, map state and input mode again on receipt.
    if unsafe { wm::GetForegroundWindow() } == hwnd {
        unsafe { wm::PostMessageW(hwnd, wm::WM_NULL, 0, 0) };
    }
}

#[cfg(windows)]
fn clear_mouse_retake(hwnd: HWND) {
    let _ = RETAKE_WINDOW.compare_exchange(
        hwnd, std::ptr::null_mut(), Ordering::Relaxed, Ordering::Relaxed,
    );
}

#[cfg(windows)]
fn release_for_ui(hwnd: HWND, reason: &'static str) {
    if capture_for(hwnd).is_some() {
        RETAKE_WINDOW.store(hwnd, Ordering::Relaxed);
        release_mouse(hwnd, reason);
    }
}

#[cfg(windows)]
fn capture_mouse(hwnd: HWND) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateCursor, GCLP_HCURSOR, GetForegroundWindow, SetClassLongPtrW, SetCursor,
    };

    if capture_for(hwnd).is_some() {
        clear_mouse_retake(hwnd);
        return true;
    }
    if unsafe { GetForegroundWindow() } != hwnd || !register_raw_mouse(hwnd) || !clip_client(hwnd) {
        return false;
    }
    // AND preserves the underlying screen and XOR leaves it unchanged.
    const MASK_BYTES: usize = 32 * 32 / 8;
    let transparent = unsafe {
        CreateCursor(
            std::ptr::null_mut(), 0, 0, 32, 32,
            [0xff_u8; MASK_BYTES].as_ptr().cast(),
            [0_u8; MASK_BYTES].as_ptr().cast(),
        )
    };
    if transparent.is_null() {
        tracing::warn!(error = %std::io::Error::last_os_error(), "mouse: transparent cursor unavailable");
    }
    // Keep Windows' class fallback transparent during client-area hits.
    let class_cursor = unsafe {
        let previous = SetClassLongPtrW(hwnd, GCLP_HCURSOR, transparent as isize);
        SetCursor(transparent);
        previous as usize
    };
    let capture = MouseCapture { window: hwnd, transparent, class_cursor, reported_motion: false };
    MOUSE_CAPTURE.with(|state| state.set(Some(capture)));
    CAPTURED.store(true, Ordering::Relaxed);
    MAP_RELEASED.store(false, Ordering::Relaxed);
    clear_mouse_retake(hwnd);
    if raw_sink::start(hwnd) {
        tracing::info!("mouse: captured camera uses a dedicated input queue");
    }
    report_mouse(capture, None);
    true
}

#[cfg(windows)]
fn keep_cursor_hidden(capture: MouseCapture) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursor, SetCursor};

    // SAFETY: the capture owns the cursor until release.
    unsafe {
        if GetCursor() != capture.transparent {
            SetCursor(capture.transparent);
        }
    }
}

#[cfg(windows)]
fn release_mouse(hwnd: HWND, reason: &'static str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        ClipCursor, DestroyCursor, GCLP_HCURSOR, IDC_ARROW, LoadCursorW, SetClassLongPtrW, SetCursor,
    };

    let Some(capture) = capture_for(hwnd) else { return };
    MOUSE_CAPTURE.with(|state| state.set(None));
    CAPTURED.store(false, Ordering::Relaxed);
    if raw_sink::enabled() && raw_sink::stop(hwnd) && !set_raw_target(hwnd, 0) {
        use windows_sys::Win32::UI::Input::RIDEV_REMOVE;
        let _ = set_raw_target(std::ptr::null_mut(), RIDEV_REMOVE);
        RAW_WINDOW.store(std::ptr::null_mut(), Ordering::Relaxed);
    }
    // SAFETY: restore the class cursor before destroying our private cursor.
    unsafe {
        SetClassLongPtrW(hwnd, GCLP_HCURSOR, capture.class_cursor as isize);
        ClipCursor(std::ptr::null());
        let cursor = if capture.class_cursor == 0 {
            LoadCursorW(std::ptr::null_mut(), IDC_ARROW)
        } else {
            capture.class_cursor as HCURSOR
        };
        SetCursor(cursor);
        if !capture.transparent.is_null() {
            DestroyCursor(capture.transparent);
        }
    }
    MOUSE_BUTTONS.store(0, Ordering::Relaxed);
    RIGHT_STICK_MOUSE_ACTIVE.store(false, Ordering::Relaxed);
    *DRAG_STICKS.lock().unwrap_or_else(|e| e.into_inner()) = DragSticks::new();
    discard_motion();
    PROMPT_DX.store(0, Ordering::Relaxed);
    PROMPT_DY.store(0, Ordering::Relaxed);
    if let Ok(mut filter) = LOOK_FILTER.lock() {
        filter.vx = 0.0;
        filter.vy = 0.0;
        filter.last = None;
        filter.last_motion = None;
    }
    tracing::info!(reason, "mouse: released");
}

/// Whether the pointer over the window's client area is the arrow: while the F1 menu is
/// open, whatever the input mode (as Larp's window has it), so its tabs, rows and buttons
/// can be clicked. With mouse and keyboard off the pad's hidden pointer is otherwise kept, and
/// with them on the capture is let go but the window names no pointer of its own.
#[cfg(windows)]
fn menu_arrow(message: u32, lparam: isize, menu_open: bool) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging as wm;
    menu_open && message == wm::WM_SETCURSOR && (lparam as u16) == wm::HTCLIENT as u16
}

#[cfg(windows)]
fn read_raw_mouse(lparam: isize) -> Option<(i32, i32, bool)> {
    use windows_sys::Win32::UI::Input::{
        GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTHEADER, RID_INPUT, RIM_TYPEMOUSE,
    };
    let mut raw = std::mem::MaybeUninit::<RAWINPUT>::zeroed();
    let mut size = size_of::<RAWINPUT>() as u32;
    // SAFETY: WM_INPUT supplies the handle, and raw holds one complete mouse packet.
    let got = unsafe { GetRawInputData(lparam as HRAWINPUT, RID_INPUT, raw.as_mut_ptr().cast(),
        &mut size, size_of::<RAWINPUTHEADER>() as u32) };
    if got != size_of::<RAWINPUT>() as u32 {
        return None;
    }
    // SAFETY: GetRawInputData wrote a full structure. Only the mouse field is read for that type.
    let raw = unsafe { raw.assume_init() };
    if raw.header.dwType != RIM_TYPEMOUSE as u32 {
        return None;
    }
    let mouse = unsafe { raw.data.mouse };
    Some((mouse.lLastX, mouse.lLastY, mouse.usFlags & 1 == 0))
}

#[cfg(windows)]
fn record_relative_motion(dx: i32, dy: i32) {
    add_raw_motion(dx, dy);
    if super::prompt_input::enabled() {
        PROMPT_DX.fetch_add(dx, Ordering::Relaxed);
        PROMPT_DY.fetch_add(dy, Ordering::Relaxed);
    }
    if dx != 0 || dy != 0 {
        crate::vehicle::note_mouse_motion();
    }
    if deliberate_motion(dx, dy) {
        super::note_input(super::LastInput::KeyboardMouse);
    }
    if !RIGHT_STICK_MOUSE_ACTIVE.load(Ordering::Relaxed) {
        crate::mousehook::add_motion(dx, dy);
    }
}

#[cfg(windows)]
pub fn handle_window_message(
    hwnd: windows_sys::Win32::Foundation::HWND,
    message: u32,
    wparam: usize,
    lparam: isize,
) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging as wm;

    if pad_cursor::handle(hwnd, message, wparam, lparam) {
        return true;
    }
    if !mnk_enabled() {
        clear_mouse_retake(hwnd);
        if CAPTURED.load(Ordering::Relaxed) {
            release_mouse(hwnd, "mouse input disabled");
        }
        return false;
    }
    let _ = register_raw_mouse(hwnd);
    let hint_fresh = {
        let last = LAST_MAP_POLL_US.load(Ordering::Acquire);
        last != 0 && super::now().saturating_sub(last) <= MAP_HINT_MAX_AGE_US
    };
    let on_map = if message == wm::WM_INPUT
        && mouse_captured()
        && !MAP_RELEASED.load(Ordering::Relaxed)
        && hint_fresh
        && !MAP_OPEN_HINT.load(Ordering::Relaxed)
    {
        false
    } else {
        crate::mapmouse::is_map_active()
    };
    if on_map {
        // A click or the wheel is the player going back to the mouse.
        if matches!(
            message,
            wm::WM_LBUTTONDOWN
                | wm::WM_RBUTTONDOWN
                | wm::WM_MBUTTONDOWN
                | wm::WM_XBUTTONDOWN
                | wm::WM_MOUSEWHEEL
        ) {
            super::note_input(super::LastInput::KeyboardMouse);
        }
        let pad_keeps = mouse_captured() && pad_used_last();
        if mouse_captured() && !pad_keeps {
            release_for_ui(hwnd, "world map opened");
            MAP_RELEASED.store(true, Ordering::Relaxed);
        }
        if !pad_keeps && matches!(
            message,
            wm::WM_MOUSEMOVE
                | wm::WM_LBUTTONDOWN
                | wm::WM_LBUTTONUP
                | wm::WM_RBUTTONDOWN
                | wm::WM_RBUTTONUP
                | wm::WM_MBUTTONDOWN
                | wm::WM_MBUTTONUP
                | wm::WM_XBUTTONDOWN
                | wm::WM_MOUSEWHEEL
        ) {
            if matches!(message, wm::WM_LBUTTONDOWN | wm::WM_RBUTTONDOWN) {
                PROMPT_CLICK.store(true, Ordering::Relaxed);
            }
            crate::mapmouse::on_message(hwnd, message, wparam, lparam);
            return false;
        }
    } else if RETAKE_WINDOW.load(Ordering::Relaxed) == hwnd
        && matches!(message, wm::WM_MOUSEMOVE | wm::WM_INPUT | wm::WM_NULL)
        && !crate::settings::is_open()
        && !REBIND_CAPTURING.load(Ordering::Relaxed)
        && capture_mouse(hwnd)
    {
        MAP_RELEASED.store(false, Ordering::Relaxed);
    }

    if !crate::settings::is_open()
        && matches!(
            message,
            wm::WM_LBUTTONDOWN
                | wm::WM_RBUTTONDOWN
                | wm::WM_MBUTTONDOWN
                | wm::WM_XBUTTONDOWN
                | wm::WM_MOUSEWHEEL
        )
    {
        super::note_input(super::LastInput::KeyboardMouse);
    }

    match message {
        wm::WM_SETFOCUS => {
            register_raw_mouse(hwnd);
            false
        }
        wm::WM_KILLFOCUS | wm::WM_CANCELMODE => {
            MAP_RELEASED.store(false, Ordering::Relaxed);
            crate::mapmouse::on_focus_lost();
            release_for_ui(hwnd, "focus or capture lost");
            false
        }
        wm::WM_SIZE if wparam == wm::SIZE_MINIMIZED as usize => {
            release_for_ui(hwnd, "window minimized");
            false
        }
        wm::WM_SIZE | wm::WM_MOVE | wm::WM_WINDOWPOSCHANGED | wm::WM_DISPLAYCHANGE => {
            if let Some(capture) = capture_for(hwnd) {
                if clip_client(hwnd) {
                    keep_cursor_hidden(capture);
                } else {
                    release_mouse(hwnd, "window no longer has a usable client area");
                }
            }
            false
        }
        wm::WM_NCDESTROY => {
            clear_mouse_retake(hwnd);
            release_mouse(hwnd, "window destroyed");
            let _ = RAW_WINDOW.compare_exchange(
                hwnd, std::ptr::null_mut(), Ordering::Relaxed, Ordering::Relaxed,
            );
            false
        }
        wm::WM_ACTIVATE | wm::WM_ACTIVATEAPP => {
            if (wparam & 0xFFFF) == 0 {
                MAP_RELEASED.store(false, Ordering::Relaxed);
                crate::mapmouse::on_focus_lost();
                release_for_ui(hwnd, "window deactivated");
            }
            false
        }
        wm::WM_SETCURSOR if lparam as u16 == wm::HTCLIENT as u16 => {
            capture_for(hwnd).is_some_and(|capture| {
                keep_cursor_hidden(capture);
                true
            })
        }
        wm::WM_MOUSEMOVE => {
            if let Some(capture) = capture_for(hwnd) {
                if raw_sink::source() == Some(hwnd) {
                    keep_clipped(hwnd, false);
                }
                keep_cursor_hidden(capture);
            }
            false
        }
        wm::WM_LBUTTONDOWN => {
            if crate::settings::is_open() || REBIND_CAPTURING.load(Ordering::Relaxed) {
                return false;
            }
            PROMPT_CLICK.store(true, Ordering::Relaxed);
            if !mouse_captured() && super::maps_keys() {
                return capture_mouse(hwnd);
            }
            mouse_down(MB_LEFT);
            false
        }
        wm::WM_LBUTTONUP => {
            MOUSE_BUTTONS.fetch_and(!MB_LEFT, Ordering::Relaxed);
            false
        }
        wm::WM_RBUTTONDOWN => {
            mouse_down(MB_RIGHT);
            false
        }
        wm::WM_RBUTTONUP => {
            MOUSE_BUTTONS.fetch_and(!MB_RIGHT, Ordering::Relaxed);
            false
        }
        wm::WM_MBUTTONDOWN => {
            if REBIND_CAPTURING.load(Ordering::Relaxed) {
                REBIND_MOUSE_VK.store(0x04, Ordering::Relaxed);
                return true;
            }
            mouse_down(MB_MIDDLE);
            false
        }
        wm::WM_MBUTTONUP => {
            MOUSE_BUTTONS.fetch_and(!MB_MIDDLE, Ordering::Relaxed);
            false
        }
        wm::WM_XBUTTONDOWN => {
            let hi = (wparam >> 16) as u16;
            if REBIND_CAPTURING.load(Ordering::Relaxed) {
                if hi == 1 {
                    REBIND_MOUSE_VK.store(0x05, Ordering::Relaxed);
                    return true;
                } else if hi == 2 {
                    REBIND_MOUSE_VK.store(0x06, Ordering::Relaxed);
                    return true;
                }
            }
            if hi == 1 {
                mouse_down(MB_X1);
            } else if hi == 2 {
                mouse_down(MB_X2);
            }
            false
        }
        wm::WM_XBUTTONUP => {
            let hi = (wparam >> 16) as u16;
            if hi == 1 {
                MOUSE_BUTTONS.fetch_and(!MB_X1, Ordering::Relaxed);
            } else if hi == 2 {
                MOUSE_BUTTONS.fetch_and(!MB_X2, Ordering::Relaxed);
            }
            false
        }
        wm::WM_MOUSEWHEEL => {
            if CAPTURED.load(Ordering::Relaxed) {
                let delta = ((wparam >> 16) as u16) as i16;
                let signed = if WHEEL_INVERT.load(Ordering::Relaxed) {
                    -i32::from(delta)
                } else {
                    i32::from(delta)
                };
                WHEEL_ACCUM.fetch_add(signed, Ordering::Relaxed);
            }
            false
        }
        wm::WM_SYSKEYDOWN if wparam == 0x79 => {
            release_for_ui(hwnd, "F10 settings");
            false
        }
        wm::WM_KEYDOWN => {
            let is_repeat = (lparam & (1 << 30)) != 0;
            if wparam == 0x1B {
                if !on_map && !crate::settings::is_open() {
                    clear_mouse_retake(hwnd);
                }
                release_mouse(hwnd, "Escape");
            } else if wparam == 0x79 {
                release_for_ui(hwnd, "F10 settings");
            } else if !is_repeat
                && !crate::settings::is_open()
                && !REBIND_CAPTURING.load(Ordering::Relaxed)
            {
                if wparam == 0x74 /* VK_F5 */ && story_menu_hosted() {
                    // F5 opens the LX story menu: it must not also flip the on-foot
                    // override, which would leave keyboard driving off after one press.
                    return false;
                } else if wparam == 0x74 /* VK_F5 */ {
                    let next = !FORCE_ON_FOOT_MODE.fetch_xor(true, Ordering::SeqCst);
                    tracing::info!(active = next, "mouse: force on-foot mode toggled (F5)");
                    return true;
                } else if wparam == 0x75 /* VK_F6 */ {
                    clear_mouse_retake(hwnd);
                    if mouse_captured() {
                        release_mouse(hwnd, "F6");
                    } else {
                        let _ = capture_mouse(hwnd);
                    }
                    return true;
                } else if wparam == 0x77 /* VK_F8 */ && crate::vehicle::auto_center_hook_active() {
                    let next = crate::vehicle::cycle_auto_center();
                    let _ = set_vehicle_auto_center_mode(next);
                    return true;
                } else if mouse_captured() {
                    if wparam == 0xDB /* '[' */ {
                        let next = adjust_sensitivity(1.0 / 1.15);
                        tracing::info!(sensitivity = next, "mouse sensitivity decreased");
                        return true;
                    } else if wparam == 0xDD /* ']' */ {
                        let next = adjust_sensitivity(1.15);
                        tracing::info!(sensitivity = next, "mouse sensitivity increased");
                        return true;
                    }
                }
            }
            false
        }
        wm::WM_INPUT => {
            let Some(mut capture) = capture_for(hwnd) else { return false };
            if raw_sink::source().is_some() {
                return false;
            }
            keep_clipped(hwnd, false);
            if let Some((dx, dy, relative)) = read_raw_mouse(lparam) {
                if !capture.reported_motion && (dx != 0 || dy != 0) {
                    keep_cursor_hidden(capture);
                    report_mouse(capture, Some(relative));
                    capture.reported_motion = true;
                    MOUSE_CAPTURE.with(|state| state.set(Some(capture)));
                }
                if relative {
                    record_relative_motion(dx, dy);
                }
            }
            false
        }
        _ => false,
    }
}

struct LookFilter {
    vx: f32,
    vy: f32,
    last: Option<Instant>,
    last_motion: Option<Instant>,
}

static LOOK_FILTER: Mutex<LookFilter> = Mutex::new(LookFilter {
    vx: 0.0,
    vy: 0.0,
    last: None,
    last_motion: None,
});

/// Converts raw mouse counts into a responsive right-stick vector using Darner's
/// velocity-filtered radial deadzone-clear curve (`0.24 + 0.76 * len.min(1.0)`).
/// Clearing the game's ~0.24 right-stick deadzone radially preserves exact aim
/// direction while keeping slow and fast mouse sweeps responsive (Issues #11, #30).
fn smooth_mouse_stick(dx: f32, dy: f32, sens: f32, invert_y: bool) -> (f32, f32) {
    let now = Instant::now();
    let (vx, vy) = {
        let mut f = LOOK_FILTER.lock().unwrap_or_else(|e| e.into_inner());
        let dt = f
            .last
            .replace(now)
            .map(|t| now.duration_since(t).as_secs_f32())
            .unwrap_or(0.004)
            .clamp(0.001, 0.05);
        if dx != 0.0 || dy != 0.0 {
            f.last_motion = Some(now);
        }
        if f.last_motion
            .is_none_or(|t| now.duration_since(t).as_millis() >= 40)
        {
            f.vx = 0.0;
            f.vy = 0.0;
            return (0.0, 0.0);
        }
        // Exponential smoothing (~20 ms tau, matching Darner's mnk.rs)
        let weight = 1.0 - (-dt / 0.020).exp();
        // Scale so `sensitivity = 1.0` maps ~800 counts/sec to full stick deflection
        // (responsive PC-like feel; scales linearly with `sensitivity` in controls.ini).
        let scale = sens * 0.00125 / dt;
        let y_sign = if invert_y { 1.0 } else { -1.0 };
        let target_x = dx * scale;
        let target_y = dy * y_sign * scale;
        f.vx += weight * (target_x - f.vx);
        f.vy += weight * (target_y - f.vy);
        (f.vx, f.vy)
    };

    let length = vx.hypot(vy);
    if length <= 0.001 {
        return (0.0, 0.0);
    }
    // Darner radial deadzone clear (0.24 floor, linear to 1.0) preserving exact angle.
    let gain = (0.24 + 0.76 * length.min(1.0)) / length;
    ((vx * gain).clamp(-1.0, 1.0), (vy * gain).clamp(-1.0, 1.0))
}

fn take_prompt_motion(dx: &AtomicI32, dy: &AtomicI32) -> bool {
    let dx = dx.swap(0, Ordering::Relaxed).unsigned_abs();
    let dy = dy.swap(0, Ordering::Relaxed).unsigned_abs();
    dx.saturating_add(dy) >= 5
}

/// Report each input sample once, independently of when the camera consumes it.
pub(super) fn prompt_activity() -> bool {
    let clicked = PROMPT_CLICK.swap(false, Ordering::Relaxed);
    let moved = take_prompt_motion(&PROMPT_DX, &PROMPT_DY);
    clicked || (mouse_captured() && moved)
}

#[cfg(test)]
#[test]
fn a_reported_mouse_sample_cannot_reclaim_the_prompts_on_later_polls() {
    let dx = AtomicI32::new(-3);
    let dy = AtomicI32::new(2);
    assert!(take_prompt_motion(&dx, &dy));
    assert!(!take_prompt_motion(&dx, &dy));
    dx.store(4, Ordering::Relaxed);
    assert!(!take_prompt_motion(&dx, &dy));
}

fn bound_vk_held(keys: &[KeyState], mb: u32, vk: u8) -> bool {
    match vk {
        0x01 => mb & MB_LEFT != 0,
        0x02 => mb & MB_RIGHT != 0,
        0x04 => mb & MB_MIDDLE != 0,
        0x05 => mb & MB_X1 != 0,
        0x06 => mb & MB_X2 != 0,
        _ => key_held(keys, vk),
    }
}

/// Whether `vk` names a mouse button (Mouse1..Mouse5), not a keyboard key.
fn is_mouse_vk(vk: u8) -> bool {
    matches!(vk, 0x01 | 0x02 | 0x04 | 0x05 | 0x06)
}

fn map_key_factor(speed: f32, on_map: bool, radial_open: bool) -> f32 {
    if on_map && !radial_open { speed } else { 1.0 }
}

/// Scale a resolved axis only when its active direction comes from the keyboard.
fn scale_key_axis(value: f32, factor: f32, mb: u32, negative: &[u8], positive: &[u8]) -> f32 {
    if factor == 1.0 || value == 0.0 {
        return value;
    }
    let direction = if value > 0.0 { positive } else { negative };
    if mb != 0 && direction.iter().any(|&vk| bound_vk_held(&[], mb, vk)) {
        value
    } else {
        value * factor
    }
}

/// `F5` temporarily overrides `keyboard_driving` back to on-foot bindings
/// (useful in scripted vehicle seats where the game expects normal prompts).
static FORCE_ON_FOOT_MODE: AtomicBool = AtomicBool::new(false);

/// The LX story menu (opened with F5) is hosted: `LX_MENU_DIR` is set.
fn story_menu_hosted() -> bool {
    std::env::var_os("LX_MENU_DIR").is_some_and(|v| !v.is_empty())
}

pub(super) fn vehicle_entry_held(keys: &[KeyState]) -> bool {
    let mouse = if CAPTURED.load(Ordering::Relaxed) {
        MOUSE_BUTTONS.load(Ordering::Relaxed)
    } else {
        0
    };
    if keys.is_empty() && mouse == 0 {
        return false;
    }
    entry_binding_held(&load_config(), keys, mouse)
}

fn entry_binding_held(cfg: &Bindings, keys: &[KeyState], mouse: u32) -> bool {
    cfg.buttons.iter().any(|&(vk, bit)| bit == Y && bound_vk_held(keys, mouse, vk))
}

fn normalize_unit_circle(x: f32, y: f32) -> (f32, f32) {
    let len = x.hypot(y);
    if len > 1.0 { (x / len, y / len) } else { (x, y) }
}

fn movement_key(cfg: &Bindings, vk: u8) -> bool {
    [cfg.move_up, cfg.move_down, cfg.move_left, cfg.move_right].contains(&vk)
        || [&cfg.right_stick_up, &cfg.right_stick_down, &cfg.right_stick_left, &cfg.right_stick_right]
            .iter()
            .any(|vks| vks.contains(&vk))
}

/// Keyboard fallback for the right stick (default `I/J/K/L`, rebindable in
/// F10), normalized to the unit circle, used while the mouse is idle. Mouse
/// buttons count too, like every other binding.
fn keyboard_right_stick(cfg: &Bindings, keys: &[KeyState], mb: u32, _flying: bool) -> (f32, f32) {
    let axis = |vks: &[u8]| -> f32 {
        if vks.iter().any(|&vk| bound_vk_held(keys, mb, vk)) { 1.0 } else { 0.0 }
    };
    normalize_unit_circle(
        axis(&cfg.right_stick_right) - axis(&cfg.right_stick_left),
        axis(&cfg.right_stick_up) - axis(&cfg.right_stick_down),
    )
}

fn eval_buttons(
    cfg: &Bindings,
    keys: &[KeyState],
    mb: u32,
    driving: bool,
    cinematic: bool,
    direct_active: bool,
) -> u32 {
    // At the wheel Shift / Ctrl lean, and the configurable handbrake key (default
    // Space) acts as Xbox A handbrake instead of its on-foot binding — yielding
    // back to its on-foot binding (Xbox X) in Cinematic Camera so holding Space
    // enables/disables Auto Drive as prompted on screen.
    let lean_key = |vk: u8| matches!(vk, 0x10 | 0x11 | 0xA0..=0xA3);
    let wheel_held = mapped_buttons(cfg, false)
        .any(|&(vk, bit)| bit == LEFT_SHOULDER && bound_vk_held(keys, mb, vk));
    let vehicle_bindings = driving && !wheel_held;
    let lean_active = driving && !cinematic;
    let handbrake_active = lean_active && cfg.handbrake_vk != 0;
    let mut buttons = mapped_buttons(cfg, vehicle_bindings)
        .filter(|&&(vk, _)| {
            !(lean_active && lean_key(vk))
                && !(handbrake_active && vk == cfg.handbrake_vk)
                && bound_vk_held(keys, mb, vk)
        })
        .fold(0u32, |all, &(_, bit)| all | bit);
    if handbrake_active && bound_vk_held(keys, mb, cfg.handbrake_vk) {
        buttons |= A;
    }

    if cfg.focus_vks.iter().copied().any(|vk| bound_vk_held(keys, mb, vk)) {
        buttons |= LEFT_STICK | RIGHT_STICK;
    }

    let mouse_claimed = |vk: u8| {
        mapped_buttons(cfg, vehicle_bindings).any(|&(k, _)| k == vk)
            || movement_key(cfg, vk)
            || cfg.focus_vks.contains(&vk)
            || (handbrake_active && cfg.handbrake_vk == vk)
            || (direct_active && cfg.right_stick_mouse_vk == vk)
            || cfg.left_drag_vks.contains(&vk)
            || cfg.right_drag_vks.contains(&vk)
            || cfg.left_trigger_vk == vk
            || cfg.right_trigger_vk == vk
    };
    if mb & MB_MIDDLE != 0 && !mouse_claimed(0x04) {
        buttons |= RIGHT_STICK;
    }
    if mb & MB_X1 != 0 && !mouse_claimed(0x05) {
        buttons |= LEFT_SHOULDER;
    }
    if mb & MB_X2 != 0 && !mouse_claimed(0x06) {
        buttons |= RIGHT_SHOULDER;
    }
    buttons
}

fn apply_driving_overrides(
    cfg: &Bindings,
    keys: &[KeyState],
    mb: u32,
    radial_wheel_active: bool,
    cinematic: bool,
    buttons: &mut u32,
    left_trigger: &mut f32,
    right_trigger: &mut f32,
    left_y: &mut f32,
) {
    let on = |vk: u8| -> f32 {
        if key_held(keys, vk) {
            1.0
        } else {
            0.0
        }
    };
    let pedal = |vk| f32::from(u8::from(bound_vk_held(keys, mb, vk)));
    // Move up / down are gas / brake, Shift / Ctrl lean, and the handbrake key
    // sends A (in `eval_buttons`). In normal driving, LMB fires RB without RMB
    // strobing the LB wheel; in Cinematic Camera, RMB / LMB stay LT / RT so
    // `SPEED 1 / 2 / 3 [RMB] [LMB]` prompts work directly alongside W / S.
    // While the radial wheel is open, leave the on-foot LT / RT triggers
    // (RMB / LMB) intact for cycling items inside a slot without letting W / S
    // latch the triggers or LMB fire RB.
    if !radial_wheel_active {
        if cinematic {
            *left_trigger = (*left_trigger).max(pedal(cfg.move_down));
            *right_trigger = (*right_trigger).max(pedal(cfg.move_up));
        } else {
            *left_trigger = on(cfg.left_trigger_vk).max(pedal(cfg.move_down));
            *right_trigger = on(cfg.right_trigger_vk).max(pedal(cfg.move_up));
            if (mb & MB_LEFT) != 0 {
                *buttons |= RIGHT_SHOULDER;
            }
            *left_y = on(0x10) - on(0x11);
        }
    }
}

// Keep the position of either stick until its drag is released.
// Adapted from Larp #4189 (GPL-3.0-or-later).
struct DragSticks {
    left: Option<(f32, f32)>,
    right: Option<(f32, f32)>,
    right_last: bool,
}

impl DragSticks {
    const fn new() -> Self {
        Self { left: None, right: None, right_last: false }
    }

    fn update(&mut self, left: bool, right: bool, motion: (f32, f32), invert_y: bool)
        -> (Option<(f32, f32)>, Option<(f32, f32)>)
    {
        if left && self.left.is_none() { self.right_last = false; }
        if right && self.right.is_none() { self.right_last = true; }

        let (dx, dy) = motion;
        let delta = (dx / 400.0, (if invert_y { dy } else { -dy }) / 400.0);
        let advance = |pos: &mut Option<(f32, f32)>, held: bool, moving: bool| {
            if !held {
                *pos = None;
                return None;
            }
            let (x, y) = pos.unwrap_or((0.0, 0.0));
            let (dx, dy) = if moving { delta } else { (0.0, 0.0) };
            let (x, y) = normalize_unit_circle(x + dx, y + dy);
            *pos = Some((x, y));
            let length = x.hypot(y);
            if length < 0.02 { return Some((0.0, 0.0)); }
            let deflection = 0.24 + 0.76 * length.min(1.0);
            Some((x / length * deflection, y / length * deflection))
        };
        (advance(&mut self.left, left, !right || !self.right_last),
         advance(&mut self.right, right, !left || self.right_last))
    }
}

fn pilot_pad(buttons: u32, keys: &[KeyState], mouse_flight: bool, mouse: (f32, f32)) -> PadState {
    let on = |vk| f32::from(u8::from(key_held(keys, vk)));
    let fire = on(0x20) > 0.0 || on(0x60) > 0.0;
    let mut buttons = if fire { (buttons & !X) | RIGHT_SHOULDER } else { buttons };
    if on(b'A') > 0.0 || on(0x67) > 0.0 { buttons |= X; }
    if on(b'D') > 0.0 || on(0x69) > 0.0 { buttons |= B; }
    if on(b'G') > 0.0 { buttons |= LEFT_STICK; }

    let (left_x, left_y) = if mouse_flight && mouse != (0.0, 0.0) { mouse } else {
        (on(0x66) - on(0x64), on(0x68) - on(0x65))
    };
    PadState {
        buttons,
        left_trigger: on(b'S'),
        right_trigger: on(b'W'),
        left_x,
        left_y,
        right_x: if mouse_flight { 0.0 } else { mouse.0 },
        right_y: if mouse_flight { 0.0 } else { mouse.1 },
    }
}

const WHEEL_PHONE_IDLE: std::time::Duration = std::time::Duration::from_secs(8);

#[derive(Default)]
struct WheelPhone {
    up_was_held: bool,
    last_input: Option<Instant>,
}

impl WheelPhone {
    fn step(&mut self, now: Instant, driving: bool, up_held: bool, phone_input: bool) -> bool {
        if !driving {
            *self = Self::default();
            return false;
        }
        if up_held && !self.up_was_held {
            self.last_input = Some(now);
        }
        self.up_was_held = up_held;
        if self.last_input.is_some_and(|last| now.saturating_duration_since(last) < WHEEL_PHONE_IDLE) {
            if phone_input {
                self.last_input = Some(now);
            }
            true
        } else {
            self.last_input = None;
            false
        }
    }
}

fn is_ctrl_vk(vk: u8) -> bool {
    matches!(vk, 0x11 | 0xa2 | 0xa3)
}

#[derive(Default)]
struct DriveBack {
    phone: WheelPhone,
    ctrl_start: Option<Instant>,
    ctrl_back_until: Option<Instant>,
}

impl DriveBack {
    fn ctrl_tap(&mut self, held: bool, now: Instant) -> bool {
        if held {
            self.ctrl_start.get_or_insert(now);
        } else if let Some(start) = self.ctrl_start.take()
            && now.saturating_duration_since(start) <= std::time::Duration::from_millis(250)
        {
            self.ctrl_back_until = Some(now + std::time::Duration::from_millis(100));
        }
        self.ctrl_back_until.is_some_and(|until| now < until)
    }
}

static DRIVE_BACK: std::sync::LazyLock<Mutex<DriveBack>> =
    std::sync::LazyLock::new(|| Mutex::new(DriveBack::default()));

fn apply_wheel_phone_back(cfg: &Bindings, keys: &[KeyState], buttons: &mut u32, left_y: &mut f32) {
    let bound_back = |family: &[u8]| {
        mapped_buttons(cfg, true).any(|&(vk, button)| button == B && family.contains(&vk) && key_held(keys, vk))
    };
    let shift_back = bound_back(&[0x10, 0xa0, 0xa1]);
    let ctrl_back = bound_back(&[0x11, 0xa2, 0xa3]);
    if shift_back || ctrl_back {
        *buttons |= B;
        let shift = !shift_back && key_held(keys, 0x10);
        let ctrl = !ctrl_back && key_held(keys, 0x11);
        *left_y = f32::from(u8::from(shift)) - f32::from(u8::from(ctrl));
    }
}

fn phone_input_held(cfg: &Bindings, keys: &[KeyState], mouse: u32) -> bool {
    cfg.buttons.iter().any(|&(vk, button)| {
        button & (UP | DOWN | LEFT | RIGHT | A | B) != 0
            && vk != cfg.handbrake_vk
            && !cfg.driving_buttons.iter().any(|&(vehicle_vk, bit)| vehicle_vk == vk && bit == LEFT)
            && bound_vk_held(keys, mouse, vk)
    })
}

/// The title sees a down/up burst once, even when the next poll only
/// arrives after both messages. Physical state still wins on later polls.
fn mouse_down(bit: u32) {
    MOUSE_BUTTONS.fetch_or(bit, Ordering::Relaxed);
    MOUSE_PRESSED.fetch_or(bit, Ordering::Relaxed);
}

fn polled_mouse_buttons(captured: bool) -> u32 {
    let pressed = MOUSE_PRESSED.swap(0, Ordering::Relaxed);
    if captured { MOUSE_BUTTONS.load(Ordering::Relaxed) | pressed } else { 0 }
}

/// Make each wheel notch a press followed by one neutral poll. Preserve
/// signed partial notches and bound the remaining backlog to eight.
fn wheel_press(accumulated: &AtomicI32, needs_gap: &AtomicBool) -> i32 {
    const NOTCH: i32 = 120;
    const BACKLOG: i32 = 8 * NOTCH;
    if needs_gap.swap(false, Ordering::Relaxed) {
        return 0;
    }
    let previous = accumulated.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
        Some((value - value.clamp(-NOTCH, NOTCH)).clamp(-BACKLOG, BACKLOG))
    }).expect("wheel update always returns a value");
    let pressed = previous.clamp(-NOTCH, NOTCH);
    needs_gap.store(pressed != 0, Ordering::Relaxed);
    pressed
}

#[cfg(test)]
#[test]
fn wheel_keeps_separate_presses_and_discards_excess_backlog() {
    let delta = AtomicI32::new(360);
    let gap = AtomicBool::new(false);
    let track: Vec<i32> = (0..7).map(|_| wheel_press(&delta, &gap)).collect();
    assert_eq!(track, [120, 0, 120, 0, 120, 0, 0]);
    delta.store(-30, Ordering::Relaxed);
    assert_eq!(wheel_press(&delta, &gap), -30);
    assert_eq!(wheel_press(&delta, &gap), 0);
    delta.store(i32::MAX, Ordering::Relaxed);
    assert_eq!((0..30).filter(|_| wheel_press(&delta, &gap) > 0).count(), 9);
}

/// Builds a `PadState` from PC Mouse & Keyboard when `LARP_CONTROLS=mnk` or mouse is captured.
pub(super) fn mnk_pad(keys: &[KeyState], in_vehicle: bool) -> PadState {
    let cfg = load_config();

    let direct_active = crate::mousehook::active();
    let captured = CAPTURED.load(Ordering::Relaxed);
    let on_map = crate::mapmouse::is_map_active();
    MAP_OPEN_HINT.store(on_map, Ordering::Relaxed);
    LAST_MAP_POLL_US.store(super::now(), Ordering::Release);
    let wheel_open = crate::mousehook::refresh_radial_wheel_cache();

    let mb = polled_mouse_buttons(captured);

    let on = |vk| f32::from(u8::from(bound_vk_held(keys, mb, vk)));
    let key_factor = map_key_factor(cfg.map_key_speed(), on_map, wheel_open);
    let scale_key = |value, negative: &[u8], positive: &[u8]| {
        scale_key_axis(value, key_factor, mb, negative, positive)
    };

    // Right-Stick mouse hold (default Alt) for carjacking / lockpicking / fishing
    // under `LARP_MOUSE_CAMERA=direct`: temporarily pauses direct camera look and
    // steers the 360-degree analog right stick directly with the mouse.
    let rs_mouse_held = direct_active
        && captured
        && cfg.right_stick_mouse_vk != 0
        && bound_vk_held(keys, mb, cfg.right_stick_mouse_vk)
        && !key_held(keys, 0x0D) // don't collide with Alt+Enter
        && !key_held(keys, 0x09); // don't collide with Alt+Tab
    let force_on_foot = FORCE_ON_FOOT_MODE.load(Ordering::Relaxed);
    let use_seat = !force_on_foot && (cfg.rdr2_on_foot || crate::vehicle::keyboard_driving());
    let seat = use_seat.then(crate::vehicle::seat);
    let flying = cfg.rdr2_on_foot && seat == Some(crate::vehicle::Seat::AircraftPilot);
    let drag_ok = captured && !flying && !wheel_open && !MAP_OPEN_HINT.load(Ordering::Relaxed);
    let left_drag = drag_ok && cfg.left_drag_vks.iter().any(|&vk| bound_vk_held(keys, mb, vk));
    let right_drag = drag_ok && (crate::minigame::right_stick_active()
        || cfg.right_drag_vks.iter().any(|&vk| bound_vk_held(keys, mb, vk)));
    let mouse_flight = flying && captured && mb & MB_LEFT != 0;
    let mouse_on_pad = rs_mouse_held || left_drag || right_drag || mouse_flight;
    let previously_on_pad = RIGHT_STICK_MOUSE_ACTIVE.swap(mouse_on_pad, Ordering::Relaxed);
    if mouse_on_pad != previously_on_pad {
        crate::mousehook::clear_motion();
        if previously_on_pad {
            RAW_MOTION.store(0, Ordering::Relaxed);
        }
    }

    let driving = !force_on_foot
        && if let Some(seat) = seat {
            match seat {
                crate::vehicle::Seat::Driver | crate::vehicle::Seat::BoatDriver => true,
                crate::vehicle::Seat::None => in_vehicle,
                _ => false,
            }
        } else {
            in_vehicle
        };
    let cinematic = driving && crate::vehicle::is_cinematic_camera_active();
    let keep_space = cinematic || seat == Some(crate::vehicle::Seat::BoatDriver);
    let mut buttons = eval_buttons(&cfg, keys, mb, driving, keep_space, direct_active);
    // Use F for the RDR2 melee action while focused. With the aim
    // released the same key can still enter a vehicle in the GTA V layout.
    if cfg.rdr2_on_foot && !driving && !flying && !wheel_open && mb & MB_RIGHT != 0
        && key_held(keys, b'F') && cfg.buttons.contains(&(b'F', Y))
    {
        buttons = (buttons & !Y) | X;
    }

    let wheel = wheel_press(&WHEEL_ACCUM, &WHEEL_GAP);
    // `LARP_WHEEL_RADIAL_PANELS=1`: the wheel steps the radial wheel's panels (#5304).
    static RADIAL_PANELS: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::env::var("LARP_WHEEL_RADIAL_PANELS").is_ok_and(|v| v.trim() == "1")
    });
    if wheel_open && wheel != 0 && *RADIAL_PANELS {
        buttons |= if wheel > 0 { LEFT_SHOULDER } else { RIGHT_SHOULDER };
    } else if driving && !cinematic && !wheel_open {
        if wheel > 0 {
            buttons |= cfg.headlights_button;
        }
    } else if wheel > 0 {
        buttons |= LEFT;
    } else if wheel < 0 {
        buttons |= RIGHT;
    }

    // Triggers: a mouse-button bind (e.g. `rt = Mouse4`) is read from the
    // mouse buttons; the hard LMB/RMB claims only stand while that trigger
    // is not itself bound to a mouse button, so rebinding a trigger frees
    // the mouse button it used to own.
    let bound_trigger = |vk: u8, hard_bit: u32| -> f32 {
        if bound_vk_held(keys, mb, vk) {
            1.0
        } else if !is_mouse_vk(vk) && mb & hard_bit != 0 {
            1.0
        } else {
            0.0
        }
    };
    let mut left_trigger = bound_trigger(cfg.left_trigger_vk, MB_RIGHT);
    let mut right_trigger = bound_trigger(cfg.right_trigger_vk, MB_LEFT);
    let mut left_y = scale_key(
        on(cfg.move_up) - on(cfg.move_down), &[cfg.move_down], &[cfg.move_up],
    );
    if driving {
        apply_driving_overrides(
            &cfg,
            keys,
            mb,
            wheel_open,
            cinematic,
            &mut buttons,
            &mut left_trigger,
            &mut right_trigger,
            &mut left_y,
        );
    }

    {
        let can_go_back = driving && !cinematic && !wheel_open && !on_map;
        let uses_phone = cfg.wheel_phone_back && can_go_back;
        let up_held = uses_phone && buttons & UP != 0;
        let phone_held = uses_phone && phone_input_held(&cfg, keys, mb);
        let now = Instant::now();
        let mut back = DRIVE_BACK.lock().unwrap_or_else(|e| e.into_inner());
        let phone_open = back.phone.step(now, uses_phone, up_held, phone_held);
        if phone_open {
            apply_wheel_phone_back(&cfg, keys, &mut buttons, &mut left_y);
        }
        if phone_open || !can_go_back {
            back.ctrl_start = None;
            back.ctrl_back_until = None;
        } else {
            let ctrl = mapped_buttons(&cfg, true).any(|&(vk, bit)| bit == B && is_ctrl_vk(vk) && key_held(keys, vk));
            if back.ctrl_tap(ctrl, now) {
                buttons |= B;
            }
        }
    }

    // The world map's clicks (`crate::mapmouse`): short presses of A, B, X,
    // LB, RB and the triggers.
    let map = crate::mapmouse::pad();
    for (pressed, bit) in [
        (map.a, A),
        (map.b, B),
        (map.x, X),
        (map.left_shoulder, LEFT_SHOULDER),
        (map.right_shoulder, RIGHT_SHOULDER),
    ] {
        if pressed {
            buttons |= bit;
        }
    }
    if map.left_trigger {
        left_trigger = 1.0;
    }
    if map.right_trigger {
        right_trigger = 1.0;
    }

    let (dx, dy) = take_raw_motion();
    let (dx, dy) = (dx as f32, dy as f32);
    let sens = f32::from_bits(SENS_BITS.load(Ordering::Relaxed)).max(0.01);
    // With the direct camera (LARP_MOUSE_CAMERA=direct) live, the mouse turns the camera
    // itself (`mousehook`), not the stick; in menus, the map, the weapon wheel, and while
    // holding `right_stick_mouse` (Alt) for minigames it stays here.
    let (mut rx, mut ry) = if (!mouse_on_pad && crate::mousehook::camera_live())
        || (pad_used_last() && MAP_OPEN_HINT.load(Ordering::Relaxed))
    {
        (0.0, 0.0)
    } else {
        smooth_mouse_stick(dx, dy, sens, INVERT_Y.load(Ordering::Relaxed))
    };

    let (drag_l, drag_r) = DRAG_STICKS.lock().unwrap_or_else(|e| e.into_inner()).update(
        left_drag, right_drag, (dx, dy), INVERT_Y.load(Ordering::Relaxed),
    );
    if flying {
        return pilot_pad(buttons, keys, mouse_flight, (rx, ry));
    }
    if let Some(right) = drag_r {
        (rx, ry) = right;
    } else if rx == 0.0 && ry == 0.0 {
        let (x, y) = keyboard_right_stick(&cfg, keys, mb, false);
        rx = scale_key(x, &cfg.right_stick_left, &cfg.right_stick_right);
        ry = scale_key(y, &cfg.right_stick_down, &cfg.right_stick_up);
    }
    let (left_x, left_y) = drag_l.unwrap_or_else(|| {
        let x = scale_key(on(cfg.move_right) - on(cfg.move_left), &[cfg.move_left], &[cfg.move_right]);
        (x, left_y)
    });

    PadState {
        buttons,
        left_trigger,
        right_trigger,
        left_x,
        left_y,
        right_x: rx,
        right_y: ry,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_key_speed_only_scales_keyboard_axes_in_the_world_map() {
        let factor = parse_map_key_speed("0.5").unwrap();
        assert_eq!(map_key_factor(factor, false, false), 1.0);
        assert_eq!(map_key_factor(factor, true, true), 1.0);
        assert_eq!(map_key_factor(factor, true, false), 0.5);
        assert_eq!(parse_map_key_speed(" 0.1 "), Some(0.1));
        for text in ["0", "1.5", "-1", "NaN", "inf", "fast", ""] {
            assert_eq!(parse_map_key_speed(text), None, "{text}");
        }
        assert_eq!(scale_key_axis(-1.0, factor, 0, &[b'A'], &[b'D']), -0.5);
        assert_eq!(scale_key_axis(0.0, factor, MB_X1, &[0x05], &[b'D']), 0.0);
        assert_eq!(scale_key_axis(1.0, factor, MB_X1, &[0x05], &[b'D']), 0.5);
        assert_eq!(scale_key_axis(-1.0, factor, MB_X1, &[0x05], &[b'D']), -1.0);

        let cfg = build_bindings(&parse_ini_text("right_stick_right = L, Mouse4\n"));
        let (x, y) = keyboard_right_stick(&cfg, &[ks(b'I'), ks(b'L')], 0, false);
        let sx = scale_key_axis(x, factor, 0, &cfg.right_stick_left, &cfg.right_stick_right);
        let sy = scale_key_axis(y, factor, 0, &cfg.right_stick_down, &cfg.right_stick_up);
        assert!((sx.hypot(sy) - 0.5).abs() < 1e-5);
        assert_eq!(scale_key_axis(x, factor, MB_X1, &cfg.right_stick_left, &cfg.right_stick_right), x);
    }

    fn ks(vk: u8) -> KeyState {
        KeyState {
            virtual_key: vk,
            ..Default::default()
        }
    }

    #[test]
    fn puzzle_axes_hold_their_angles_and_recenter_on_release() {
        let mut state = DragSticks::new();
        assert_eq!(state.update(true, false, (400.0, 0.0), false), (Some((1.0, 0.0)), None));
        let both = (Some((1.0, 0.0)), Some((0.0, 1.0)));
        assert_eq!(state.update(true, true, (0.0, -400.0), false), both);
        assert_eq!(state.update(true, true, (0.0, 0.0), false), both);
        assert_eq!(state.update(false, true, (0.0, 0.0), false), (None, both.1));
        assert_eq!(state.update(false, false, (0.0, 0.0), false), (None, None));
    }

    #[test]
    fn lx_rdr2_and_gta_aircraft_bindings_keep_distinct_controls() {
        let cfg = build_bindings_for(&HashMap::new(), true);
        assert!(cfg.buttons.contains(&(b'M', MENU)));
        assert!(cfg.focus_vks.contains(&0x04));
        let p = pilot_pad(0, &[ks(b'W'), ks(b'D'), ks(0x64)], false, (0.0, 0.0));
        assert_eq!((p.right_trigger, p.left_trigger, p.left_x, p.left_y), (1.0, 0.0, -1.0, 0.0));
        assert_ne!(p.buttons & B, 0);
    }

    #[cfg(windows)]
    #[test]
    fn invalid_window_does_not_claim_mouse_capture() {
        let invalid_window = std::ptr::null_mut();
        assert!(!register_raw_mouse(invalid_window));
        assert!(!capture_mouse(invalid_window));
        assert!(!mouse_captured());
    }

    #[test]
    fn ini_parses_with_utf8_bom_comments_and_sections() {
        let raw = "\u{FEFF}sensitivity = 2.5 ; fast\r\n[Controls]\r\njump = E # remap jump\r\nsprint = LSHIFT\r\n";
        let map = parse_ini_text(raw);
        assert_eq!(map.get("sensitivity").map(String::as_str), Some("2.5"));
        assert_eq!(map.get("jump").map(String::as_str), Some("E"));
        assert_eq!(map.get("sprint").map(String::as_str), Some("LSHIFT"));
    }

    /// A controls.ini in UTF-16 (PowerShell 5's `>` and `Out-File`, Notepad's
    /// "Unicode") or in a code page (an accented comment saved as ANSI) is
    /// read, not skipped as if there were none.
    #[test]
    fn a_controls_ini_that_is_not_utf8_is_read() {
        let dir = std::env::temp_dir().join(format!("larp-controls-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let text = "jump = E\r\nsensitivity = 2\r\n";
        let mut le = vec![0xFF, 0xFE];
        le.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        let mut be = vec![0xFE, 0xFF];
        be.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
        let ansi = b"; touche \xE9\r\njump = E\r\nsensitivity = 2\r\n".to_vec();
        for (name, bytes) in [("le.ini", le), ("be.ini", be), ("ansi.ini", ansi)] {
            let path = dir.join(name);
            std::fs::write(&path, bytes).expect("the file written");
            let map = parse_ini_text(&read_controls(&path).unwrap_or_default());
            let value = |key: &str| map.get(key).cloned();
            assert_eq!(value("jump").as_deref(), Some("E"), "{name}");
            assert_eq!(value("sensitivity").as_deref(), Some("2"), "{name}");
        }
        assert_eq!(read_controls(&dir.join("missing.ini")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resetting_bindings_does_not_override_the_launcher_camera_setting() {
        for keyboard_driving in [false, true] {
            let parsed = parse_ini_text(&default_controls_ini_text(keyboard_driving));
            assert!(!parsed.contains_key("vehicle_auto_center"));
        }
    }

    #[test]
    fn a_mouse_button_on_a_move_binding_does_not_open_the_weapon_wheel() {
        use larp_core::pad::PadControl as C;
        let cfg = build_bindings(&parse_ini_text("move_up = Mouse4\n"));
        assert_eq!(cfg.move_up, 0x05);
        assert!(bound_vk_held(&[], MB_X1, cfg.move_up));
        for driving in [false, true] {
            assert_eq!(eval_buttons(&cfg, &[], MB_X1, driving, false, false) & LEFT_SHOULDER, 0);
        }
        let bound = bound_keys_of(&cfg);
        assert!(keys_of(&bound, C::LeftStickUp).contains(&0x05));
        assert!(!keys_of(&bound, C::LeftShoulder).contains(&0x05));
    }

    #[test]
    fn reset_controls_text_preserves_keyboard_driving_on_and_off() {
        for (enabled, expected) in [(false, "0"), (true, "1")] {
            let parsed = parse_ini_text(&default_controls_ini_text(enabled));
            assert_eq!(
                parsed.get("keyboard_driving").map(String::as_str),
                Some(expected)
            );
        }
    }

    #[test]
    fn modifier_vks_match_left_and_right_host_keys() {
        // Host reports VK_LSHIFT (0xA0), VK_RCONTROL (0xA3), VK_LMENU (0xA4)
        let keys = [ks(0xA0), ks(0xA3), ks(0xA4)];
        assert!(key_held(&keys, 0x10), "generic SHIFT must match VK_LSHIFT");
        assert!(key_held(&keys, 0xA0), "explicit LSHIFT must match VK_LSHIFT");
        assert!(!key_held(&keys, 0xA1), "explicit RSHIFT must not match VK_LSHIFT");
        assert!(key_held(&keys, 0x11), "generic CTRL must match VK_RCONTROL");
        assert!(key_held(&keys, 0x12), "generic ALT must match VK_LMENU");
    }

    fn default_bindings() -> Bindings {
        build_bindings(&HashMap::new())
    }

    fn keys_of(
        bound: &[(larp_core::pad::PadControl, Vec<u8>)],
        control: larp_core::pad::PadControl,
    ) -> Vec<u8> {
        bound
            .iter()
            .find(|(c, _)| *c == control)
            .map(|(_, keys)| keys.clone())
            .unwrap_or_default()
    }

    #[test]
    fn prompts_get_the_keys_that_drive_each_control() {
        use larp_core::pad::PadControl as C;
        let bound = bound_keys_of(&default_bindings());
        // Issue #62: the prompts named the stand-in pad's keys (Y, X, C, F, ...)
        // while mouse & keyboard reads these.
        assert_eq!(keys_of(&bound, C::Y), vec![b'F']);
        assert_eq!(keys_of(&bound, C::X), vec![0x20]);
        assert_eq!(keys_of(&bound, C::A), vec![0x10, 0x0D]);
        assert_eq!(keys_of(&bound, C::Right), vec![b'E', 0x27]);
        assert_eq!(keys_of(&bound, C::LeftStick), vec![0x11]);
        assert_eq!(keys_of(&bound, C::RightStick), vec![b'C', 0x04]);
        assert_eq!(keys_of(&bound, C::LeftShoulder), vec![0x09, 0x05]);
        assert_eq!(keys_of(&bound, C::RightTrigger), vec![0x01]);
        assert_eq!(keys_of(&bound, C::LeftTrigger), vec![0x02]);
        assert_eq!(keys_of(&bound, C::LeftStickUp), vec![b'W']);
        assert_eq!(keys_of(&bound, C::RightStickUp), vec![b'I']);
        assert_eq!(keys_of(&bound, C::RightStickDown), vec![b'K']);
        assert_eq!(keys_of(&bound, C::RightStickLeft), vec![b'J']);
        assert_eq!(keys_of(&bound, C::RightStickRight), vec![b'L']);
    }

    #[test]
    fn a_key_bound_twice_to_one_control_is_listed_once() {
        use larp_core::pad::PadControl as C;
        let mut cfg = default_bindings();
        cfg.buttons.push((b'F', Y));
        cfg.right_trigger_vk = 0x01;
        let bound = bound_keys_of(&cfg);
        assert_eq!(keys_of(&bound, C::Y), vec![b'F']);
        assert_eq!(keys_of(&bound, C::RightTrigger), vec![0x01]);
    }

    #[test]
    fn gta_v_radar_and_pause_keep_distinct_bindings() {
        let defaults = build_bindings(&parse_ini_text(&default_controls_ini_text(false)));
        for driving in [false, true] {
            assert_eq!(eval_buttons(&defaults, &[ks(b'Z')], 0, driving, false, false), DOWN);
            assert_eq!(eval_buttons(&defaults, &[ks(0x28)], 0, driving, false, false), DOWN);
            assert_eq!(eval_buttons(&defaults, &[ks(b'P')], 0, driving, false, false), MENU);
            assert_eq!(eval_buttons(&defaults, &[ks(0x1B)], 0, driving, false, false), MENU);
        }

        let custom = build_bindings(&parse_ini_text("map = M\nradar = O\n"));
        assert_eq!(eval_buttons(&custom, &[ks(b'M')], 0, false, false, false), MENU);
        assert_eq!(eval_buttons(&custom, &[ks(b'O')], 0, false, false, false), DOWN);
        assert_eq!(eval_buttons(&custom, &[ks(b'Z')], 0, false, false, false), 0);
    }

    #[test]
    fn parse_vk_supports_extended_keys() {
        assert_eq!(parse_vk("SHIFT"), Some(0x10));
        assert_eq!(parse_vk("LSHIFT"), Some(0xA0));
        assert_eq!(parse_vk("RCTRL"), Some(0xA3));
        assert_eq!(parse_vk("F5"), Some(0x74));
        assert_eq!(parse_vk("NUM0"), Some(0x60));
        assert_eq!(parse_vk("0x45"), Some(0x45));
    }

    #[test]
    fn vk_name_round_trips_with_parse_vk() {
        for vk in [
            b'W', b'E', b'0', b'9', 0x20, 0x10, 0x11, 0x12, 0x09, 0x0D, 0x1B, 0x08, 0x25, 0x26,
            0x27, 0x28, 0x14, 0x2D, 0x2E, 0x24, 0x23, 0x21, 0x22, 0x70, 0x7B, 0x60, 0x69, 0xBD,
            0xBB, 0xBC, 0xBE, 0xBF, 0xBA, 0xDB, 0xDD, 0xDC, 0xC0, 0xDE,
        ] {
            let name = vk_name(vk);
            assert_eq!(parse_vk(&name), Some(vk), "round-trip failed for {vk:#x} ({name})");
        }
    }

    #[test]
    fn upsert_ini_key_preserves_comments_and_deduplicates_aliases() {
        let raw = "# User comment\n[Controls]\na = Shift\nsensitivity = 1.5\njump = Space\n";
        let updated = upsert_ini_key(raw, "sprint", &["a"], "Ctrl");
        assert!(updated.contains("# User comment"));
        assert!(updated.contains("[Controls]"));
        assert!(updated.contains("sprint = Ctrl"));
        assert!(!updated.contains("a = Shift"));
        assert!(updated.contains("sensitivity = 1.5"));
        let parsed = parse_ini_text(&updated);
        assert_eq!(parsed.get("sprint").map(String::as_str), Some("Ctrl"));
        assert!(!parsed.contains_key("a"));
    }

    #[test]
    fn unbound_value_clears_control_binding() {
        let map = parse_ini_text("jump = none\nsprint = unbound\nshoot_key = none\n");
        let b = build_bindings(&map);
        assert!(!b.buttons.iter().any(|&(_, bit)| bit == X));
        assert!(!b.buttons.iter().any(|&(vk, bit)| bit == A && vk == 0x10));
        assert_eq!(b.right_trigger_vk, 0);
    }

    #[test]
    fn focus_presses_ls_and_rs_and_mouse4_override_suppresses_default_lb() {
        // Default: CapsLock presses LS + RS, while Mouse4 keeps default LB.
        let def = build_bindings(&HashMap::new());
        assert_eq!(eval_buttons(&def, &[ks(0x14)], 0, false, false, false), LEFT_STICK | RIGHT_STICK);
        assert_eq!(eval_buttons(&def, &[], MB_X1, false, false, false), LEFT_SHOULDER);

        // Rebound to Mouse4: Mouse4 presses LS + RS only (does not also trigger LB).
        let map = parse_ini_text("focus = Mouse4\n");
        let b = build_bindings(&map);
        assert_eq!(eval_buttons(&b, &[], MB_X1, false, false, false), LEFT_STICK | RIGHT_STICK);
        assert_eq!(eval_buttons(&b, &[], MB_X2, false, false, false), RIGHT_SHOULDER);
        assert_eq!(parse_vk("Mouse4"), Some(0x05));
        assert_eq!(parse_vk("Mouse5"), Some(0x06));
        assert_eq!(vk_name(0x05), "Mouse4");
        assert_eq!(vk_name(0x06), "Mouse5");
    }

    #[test]
    fn example_controls_ini_leaves_the_variables_their_options() {
        // A line in controls.ini wins over its variable (`store`), and the
        // Keyboard + Mouse launchers set LARP_KEYBOARD_DRIVING=1 and
        // LARP_VEHICLE_AUTO_CENTER=0: a copy of the example must not undo them.
        let example = parse_ini_text(include_str!("../../../../../docs/controls.example.ini"));
        for key in ["sensitivity", "mouse_sensitivity", "invert_y", "wheel_invert", "vehicle_auto_center", "keyboard_driving"] {
            assert_eq!(example.get(key), None, "{key}");
        }
    }

    #[test]
    fn melee_alias_and_mouse_button_trigger_binds() {
        assert_eq!(parse_vk("Mouse1"), Some(0x01));
        assert_eq!(parse_vk("LMB"), Some(0x01));
        assert_eq!(parse_vk("Mouse2"), Some(0x02));
        assert_eq!(vk_name(0x01), "Mouse1");
        assert_eq!(vk_name(0x02), "Mouse2");
        // `melee = Mouse4`: Mouse4 presses X (melee), not the LB fallback.
        let map = parse_ini_text("melee = Mouse4\n");
        let b = build_bindings(&map);
        assert_eq!(eval_buttons(&b, &[], MB_X1, false, false, false), X);
        // `rt = Mouse4`: Mouse4 is claimed by the trigger, no LB fallback.
        let map = parse_ini_text("rt = Mouse4\n");
        let b = build_bindings(&map);
        assert_eq!(b.right_trigger_vk, 0x05);
        assert_eq!(eval_buttons(&b, &[], MB_X1, false, false, false), 0);
        // `right_stick_left = Mouse4`: Mouse4 moves the right stick only, and
        // no longer also presses the LB fallback (the weapon wheel).
        let b = build_bindings(&parse_ini_text("right_stick_left = Mouse4\n"));
        assert_eq!(eval_buttons(&b, &[], MB_X1, false, false, false), 0);
        assert_eq!(eval_buttons(&b, &[], MB_X2, false, false, false), RIGHT_SHOULDER);
        // The prompts agree: Mouse4 shows on the right-stick row, not on LB.
        use larp_core::pad::PadControl as C;
        let bound = bound_keys_of(&b);
        assert!(!keys_of(&bound, C::LeftShoulder).contains(&0x05));
        assert_eq!(keys_of(&bound, C::RightStickLeft), vec![0x05]);
        assert!(keys_of(&bound, C::RightShoulder).contains(&0x06));
        // `rt = Mouse4`: the trigger claims Mouse4, so the LB prompt drops it too.
        let b = build_bindings(&parse_ini_text("rt = Mouse4\n"));
        assert!(!keys_of(&bound_keys_of(&b), C::LeftShoulder).contains(&0x05));
    }

    #[test]
    fn driving_space_maps_to_a_handbrake_without_on_foot_binding() {
        let cfg = default_bindings();
        let buttons = eval_buttons(&cfg, &[ks(0x20)], 0, true, false, false);
        assert_ne!(buttons & A, 0, "Space should press A handbrake while driving");
        assert_eq!(buttons & X, 0, "Space must not also trigger on-foot X binding");
    }

    #[test]
    fn driving_uses_radio_horn_and_lights_without_firing() {
        let cfg = default_bindings();
        let evaluate = |key, driving| eval_buttons(&cfg, &[ks(key)], 0, driving, false, false);
        assert_eq!(evaluate(b'Q', false), RIGHT_SHOULDER);
        assert_eq!(evaluate(b'Q', true), LEFT);
        assert_eq!(evaluate(b'E', false), RIGHT);
        assert_eq!(evaluate(b'E', true), LEFT_STICK);
        assert_eq!(evaluate(b'H', false), 0);
        assert_eq!(evaluate(b'H', true), RIGHT);
        assert_eq!(evaluate(b'R', false), B);
        assert_eq!(evaluate(0x09, false), LEFT_SHOULDER);
        assert_eq!(evaluate(b'M', false), 0);
    }

    #[test]
    fn vehicle_entry_and_context_use_custom_keyboard_and_mouse_bindings() {
        let custom = parse_ini_text("enter_vehicle = G, Mouse4\nvehicle_horn = T\nvehicle_radio = none\n");
        let cfg = build_bindings(&custom);
        assert!(entry_binding_held(&cfg, &[ks(b'G')], 0));
        assert!(entry_binding_held(&cfg, &[], MB_X1));
        assert!(!entry_binding_held(&cfg, &[ks(b'F')], 0));
        assert_eq!(eval_buttons(&cfg, &[ks(b'T')], 0, true, false, false), LEFT_STICK);
        assert_eq!(eval_buttons(&cfg, &[ks(b'Q')], 0, true, false, false), 0);
    }

    #[test]
    fn driving_wheel_uses_the_on_foot_panel_button() {
        let cfg = default_bindings();
        let keys = [ks(0x09), ks(b'Q')];
        let buttons = eval_buttons(&cfg, &keys, 0, true, false, false);
        assert_ne!(buttons & LEFT_SHOULDER, 0);
        assert_ne!(buttons & RIGHT_SHOULDER, 0);
        assert_eq!(buttons & LEFT, 0);
    }

    #[test]
    fn vehicle_camera_and_mouse_movement_keep_their_bindings() {
        let cfg = build_bindings(&parse_ini_text("cancel = Ctrl\nmove_up = Mouse4\n"));
        let ctrl = [ks(0x11)];
        assert_ne!(eval_buttons(&cfg, &ctrl, 0, true, true, false) & B, 0);
        assert_eq!(eval_buttons(&cfg, &ctrl, 0, true, false, false) & B, 0);
        assert_eq!(eval_buttons(&cfg, &[], MB_X1, false, false, false), 0);
        let (mut buttons, mut lt, mut rt, mut ly) = (0, 0.0, 0.0, 0.5);
        apply_driving_overrides(&cfg, &[], MB_X1, false, true, &mut buttons, &mut lt, &mut rt, &mut ly);
        assert_eq!(rt, 1.0);
        assert_eq!(ly, 0.5);
    }


    #[test]
    fn driving_rmb_does_not_strobe_lb_while_lmb_fires_rb() {
        let cfg = default_bindings();
        let (mut buttons, mut lt, mut rt, mut ly) = (0u32, 1.0, 0.0, 0.0);
        apply_driving_overrides(&cfg, &[], MB_RIGHT, false, false, &mut buttons, &mut lt, &mut rt, &mut ly);
        assert_eq!(buttons & LEFT_SHOULDER, 0, "RMB must not press LB while driving");
        assert_eq!(lt, 0.0, "RMB must not apply brake trigger in keyboard driving");

        apply_driving_overrides(&cfg, &[], MB_LEFT, false, false, &mut buttons, &mut lt, &mut rt, &mut ly);
        assert_ne!(buttons & RIGHT_SHOULDER, 0, "LMB should press RB while driving");

        let mut wheel_buttons = 0u32;
        apply_driving_overrides(&cfg, &[], MB_LEFT, true, false, &mut wheel_buttons, &mut lt, &mut rt, &mut ly);
        assert_eq!(
            wheel_buttons & RIGHT_SHOULDER,
            0,
            "LMB must not press RB while the radial wheel is open"
        );

        // In Cinematic Camera, RMB / LMB stay LT / RT for Auto Drive speed controls.
        let (mut cin_buttons, mut cin_lt, mut cin_rt, mut cin_ly) = (0u32, 1.0, 1.0, 0.0);
        apply_driving_overrides(&cfg, &[], MB_LEFT | MB_RIGHT, false, true, &mut cin_buttons, &mut cin_lt, &mut cin_rt, &mut cin_ly);
        assert_eq!((cin_buttons, cin_lt, cin_rt), (0, 1.0, 1.0));
    }

    #[test]
    fn driving_radial_wheel_keeps_mouse_triggers_without_ws_latching() {
        let cfg = default_bindings();

        // While driving with the radial wheel open, on-foot mouse triggers
        // (RMB -> LT, LMB -> RT) stay intact for cycling items in a slot,
        // and LMB must not fire RB.
        let (mut buttons, mut lt, mut rt, mut ly) = (0u32, 1.0, 0.0, 0.0);
        apply_driving_overrides(
            &cfg,
            &[],
            MB_RIGHT,
            true,
            false,
            &mut buttons,
            &mut lt,
            &mut rt,
            &mut ly,
        );
        assert_eq!((buttons, lt, rt), (0, 1.0, 0.0));

        let (mut buttons, mut lt, mut rt, mut ly) = (0u32, 0.0, 1.0, 0.0);
        apply_driving_overrides(
            &cfg,
            &[],
            MB_LEFT,
            true,
            false,
            &mut buttons,
            &mut lt,
            &mut rt,
            &mut ly,
        );
        assert_eq!((buttons, lt, rt), (0, 0.0, 1.0));

        // Holding W / S while the radial wheel is open must not latch RT / LT
        // (which would otherwise block fresh LMB / RMB clicks or cycle items).
        let ws = [ks(b'W'), ks(b'S')];
        for cinematic in [false, true] {
            let (mut buttons, mut lt, mut rt, mut ly) = (0u32, 0.0, 0.0, 0.0);
            apply_driving_overrides(
                &cfg,
                &ws,
                0,
                true,
                cinematic,
                &mut buttons,
                &mut lt,
                &mut rt,
                &mut ly,
            );
            assert_eq!(
                (buttons, lt, rt),
                (0, 0.0, 0.0),
                "W/S must not drive LT/RT while radial wheel is open (cinematic={cinematic})"
            );
        }
    }

    #[test]
    fn driving_preserves_gas_brake_and_motorcycle_lean() {
        let cfg = default_bindings();
        let keys = [ks(b'W'), ks(0xA0)];
        let mut buttons = eval_buttons(&cfg, &keys, 0, true, false, false);
        let (mut lt, mut rt, mut ly) = (0.0, 0.0, 0.0);
        apply_driving_overrides(&cfg, &keys, 0, false, false, &mut buttons, &mut lt, &mut rt, &mut ly);
        assert_eq!((lt, rt, ly), (0.0, 1.0, 1.0));
        assert_eq!(buttons & A, 0, "Shift lean should suppress on-foot A binding");
    }

    #[test]
    fn scrolling_for_headlights_follows_the_layout_and_keeps_lx_vehicle_lights() {
        let normal = default_bindings();
        let classic = build_bindings(&parse_ini_text("cancel = Ctrl\n"));
        assert_eq!(normal.headlights_button, X);
        assert_eq!(classic.headlights_button, B);
        assert_eq!(eval_buttons(&classic, &[ks(b'H')], 0, true, false, false), RIGHT);
    }

    #[test]
    fn short_ctrl_tap_sends_back_and_long_hold_stays_as_lean() {
        use std::time::Duration;
        let mut state = DriveBack::default();
        let now = Instant::now();
        assert!(!state.ctrl_tap(true, now));
        assert!(state.ctrl_tap(false, now + Duration::from_millis(125)));
        assert!(!state.ctrl_tap(false, now + Duration::from_millis(225)));
        assert!(!state.ctrl_tap(true, now + Duration::from_millis(300)));
        assert!(!state.ctrl_tap(false, now + Duration::from_millis(551)));
    }

    #[test]
    fn wheel_phone_back_respects_the_bound_key_and_other_lean_direction() {
        let mut cfg = default_bindings();
        let ctrl = [ks(0xa2)];
        let mut buttons = 0;
        let mut lean = -1.0;
        apply_wheel_phone_back(&cfg, &ctrl, &mut buttons, &mut lean);
        assert_eq!((buttons, lean), (0, -1.0));

        cfg.buttons.push((0x11, B));
        apply_wheel_phone_back(&cfg, &ctrl, &mut buttons, &mut lean);
        assert_eq!((buttons, lean), (B, 0.0));
        apply_wheel_phone_back(&cfg, &[ks(0xa0), ks(0xa2)], &mut buttons, &mut lean);
        assert_eq!((buttons, lean), (B, 1.0));
        assert!(!phone_input_held(&cfg, &[ks(b'Q')], 0));
        assert!(!phone_input_held(&cfg, &[ks(0x20)], 0));
        assert!(phone_input_held(&cfg, &[ks(0x26)], 0));
    }

    #[test]
    fn wheel_phone_tracks_input_and_resets_after_leaving_the_seat() {
        let begins = Instant::now();
        let at = |seconds| begins + std::time::Duration::from_secs(seconds);
        let mut phone = WheelPhone::default();
        assert!(!phone.step(at(0), true, false, false));
        assert!(phone.step(at(1), true, true, true));
        assert!(phone.step(at(7), true, false, true));
        assert!(phone.step(at(14), true, false, false));
        assert!(!phone.step(at(15), true, false, false));
        assert!(phone.step(at(16), true, true, false));
        assert!(!phone.step(at(17), false, true, true));
    }

    #[test]
    fn driving_handbrake_sends_a_normally_and_yields_to_x_in_cinematic_mode() {
        let mut cfg = default_bindings();
        cfg.buttons.push((b'G', X));
        let space = [ks(0x20)];
        // On foot: Space remains X.
        assert_eq!(eval_buttons(&cfg, &space, 0, false, false, false), X);
        // Normal driving: Space becomes A (Handbrake) and suppresses X.
        assert_eq!(eval_buttons(&cfg, &space, 0, true, false, false), A);
        // Normal driving with secondary X key held simultaneously: keeps both A and X.
        let space_and_g = [ks(0x20), ks(b'G')];
        assert_eq!(eval_buttons(&cfg, &space_and_g, 0, true, false, false), A | X);
        // Cinematic camera in vehicle: Space yields back to X (Enable Auto Drive).
        assert_eq!(eval_buttons(&cfg, &space, 0, true, true, false), X);
        // Mouse4 bound to handbrake: stays LB on foot, pulls pure handbrake (A) while driving.
        let mut mb_cfg = default_bindings();
        mb_cfg.handbrake_vk = 0x05;
        assert_eq!(eval_buttons(&mb_cfg, &[], MB_X1, false, false, false), LEFT_SHOULDER);
        assert_eq!(eval_buttons(&mb_cfg, &[], MB_X1, true, false, false), A);
    }

    #[test]
    fn auto_center_mode_parses_all_aliases_and_normalizes_right_stick() {
        assert_eq!(AutoCenterMode::parse("auto"), Some(AutoCenterMode::Auto));
        assert_eq!(AutoCenterMode::parse("pc"), Some(AutoCenterMode::Auto));
        assert_eq!(AutoCenterMode::parse("0"), Some(AutoCenterMode::Off));
        assert_eq!(AutoCenterMode::parse("off"), Some(AutoCenterMode::Off));
        assert_eq!(AutoCenterMode::parse("1"), Some(AutoCenterMode::On));
        assert_eq!(AutoCenterMode::parse("true"), Some(AutoCenterMode::On));
        assert_eq!(AutoCenterMode::parse("invalid"), None);

        assert_eq!(normalize_unit_circle(1.0, 0.0), (1.0, 0.0));

        let defaults = build_bindings(&HashMap::new());
        assert_eq!(keyboard_right_stick(&defaults, &[ks(b'I')], 0, false), (0.0, 1.0));
        assert_eq!(keyboard_right_stick(&defaults, &[ks(b'K')], 0, false), (0.0, -1.0));
        assert_eq!(keyboard_right_stick(&defaults, &[ks(b'J')], 0, false), (-1.0, 0.0));
        assert_eq!(keyboard_right_stick(&defaults, &[ks(b'L')], 0, false), (1.0, 0.0));
        let (x, y) = keyboard_right_stick(&defaults, &[ks(b'I'), ks(b'L')], 0, false);
        assert!((x.hypot(y) - 1.0).abs() < 1e-5);

        let custom = build_bindings(&parse_ini_text(
            "right_stick_up = U\nright_stick_down = N\nright_stick_left = H\nright_stick_right = K\n",
        ));
        assert_eq!(keyboard_right_stick(&custom, &[ks(b'U')], 0, false), (0.0, 1.0));
        assert_eq!(keyboard_right_stick(&custom, &[ks(b'K')], 0, false), (1.0, 0.0));

        // A mouse button bound to a direction moves the stick like a key.
        let mouse = build_bindings(&parse_ini_text("right_stick_left = Mouse4\n"));
        assert_eq!(keyboard_right_stick(&mouse, &[], MB_X1, false), (-1.0, 0.0));
        assert_eq!(keyboard_right_stick(&mouse, &[], 0, false), (0.0, 0.0));
        let (dx, dy) = normalize_unit_circle(1.0, 1.0);
        assert!((dx.hypot(dy) - 1.0).abs() < 1e-5);
    }
}
