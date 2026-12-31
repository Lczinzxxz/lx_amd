//! Controllers on Windows: SDL's ([`sdl`]) with `SDL3.dll` beside the program, which reads Sony's and Nintendo's
//! pads as well as Xbox ones; XInput's four without it.

use std::sync::OnceLock;

use crate::winapi;

/// A normalized host snapshot, independent of the title's ABI. Y is up-positive.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ControllerState {
    pub buttons: u32,
    pub left_trigger: f32,
    pub right_trigger: f32,
    pub left_x: f32,
    pub left_y: f32,
    pub right_x: f32,
    pub right_y: f32,
    /// Buttons the title never sees (`GUIDE`, `TOUCHPAD`, `CREATE`), for mods. XInput tells only `CREATE` (Back).
    pub extras: u32,
}

// Extra buttons, as `PENGVIN_PAD_EXTRA_*`.
/// Guide, PS or Home.
pub const GUIDE: u32 = 1 << 0;
/// The touchpad's click.
pub const TOUCHPAD: u32 = 1 << 1;
/// The pad's own Back, View, Create or Share button, before the touchpad is made View.
pub const CREATE: u32 = 1 << 2;

// Face buttons are positions: A bottom, B right, X left, Y top.
pub const MENU: u32 = 0x1;
pub const VIEW: u32 = 0x2;
pub const A: u32 = 0x4;
pub const B: u32 = 0x8;
pub const X: u32 = 0x10;
pub const Y: u32 = 0x20;
pub const UP: u32 = 0x40;
pub const DOWN: u32 = 0x80;
pub const LEFT: u32 = 0x100;
pub const RIGHT: u32 = 0x200;
pub const LEFT_SHOULDER: u32 = 0x400;
pub const RIGHT_SHOULDER: u32 = 0x800;
pub const LEFT_STICK: u32 = 0x1000;
pub const RIGHT_STICK: u32 = 0x2000;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct XInputGamepad {
    buttons: u16,
    left_trigger: u8,
    right_trigger: u8,
    thumb_lx: i16,
    thumb_ly: i16,
    thumb_rx: i16,
    thumb_ry: i16,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct XInputState {
    packet_number: u32,
    gamepad: XInputGamepad,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct XInputVibration {
    left_motor_speed: u16,
    right_motor_speed: u16,
}

type FnGetState = unsafe extern "system" fn(u32, *mut XInputState) -> u32;
type FnSetState = unsafe extern "system" fn(u32, *mut XInputVibration) -> u32;

struct XInputLib {
    get_state: FnGetState,
    set_state: Option<FnSetState>,
}

fn load_xinput() -> Option<&'static XInputLib> {
    static LIB: OnceLock<Option<XInputLib>> = OnceLock::new();
    LIB.get_or_init(|| {
        for name in ["xinput1_4.dll", "xinput1_3.dll", "xinput9_1_0.dll"] {
            let wide = winapi::to_wide(name);
            // SAFETY: loads standard Windows XInput DLL.
            let h = unsafe { winapi::LoadLibraryW(wide.as_ptr()) };
            if h.is_null() {
                continue;
            }
            // Prefer ordinal #100 (XInputGetStateEx) for Guide button support, fall back to XInputGetState.
            // SAFETY: NUL-terminated symbol name / integer ordinal.
            let get_ptr = unsafe {
                let ex = winapi::GetProcAddress(h, 100usize as *const u8);
                if !ex.is_null() {
                    ex
                } else {
                    winapi::GetProcAddress(h, b"XInputGetState\0".as_ptr())
                }
            };
            if get_ptr.is_null() {
                continue;
            }
            // SAFETY: NUL-terminated symbol name.
            let set_ptr = unsafe { winapi::GetProcAddress(h, b"XInputSetState\0".as_ptr()) };
            return Some(XInputLib {
                // SAFETY: exact XInput ABI signatures.
                get_state: unsafe { std::mem::transmute::<*mut _, FnGetState>(get_ptr) },
                set_state: if set_ptr.is_null() {
                    None
                } else {
                    Some(unsafe { std::mem::transmute::<*mut _, FnSetState>(set_ptr) })
                },
            });
        }
        None
    })
    .as_ref()
}

fn norm_axis(v: i16) -> f32 {
    if v >= 0 {
        f32::from(v) / 32767.0
    } else {
        f32::from(v) / 32768.0
    }
}

fn map_state(gp: &XInputGamepad) -> ControllerState {
    let mut b = 0u32;
    let raw = gp.buttons;
    if raw & 0x0001 != 0 { b |= UP; }
    if raw & 0x0002 != 0 { b |= DOWN; }
    if raw & 0x0004 != 0 { b |= LEFT; }
    if raw & 0x0008 != 0 { b |= RIGHT; }
    if raw & 0x0010 != 0 { b |= MENU; }
    if raw & 0x0020 != 0 { b |= VIEW; }
    if raw & 0x0040 != 0 { b |= LEFT_STICK; }
    if raw & 0x0080 != 0 { b |= RIGHT_STICK; }
    if raw & 0x0100 != 0 { b |= LEFT_SHOULDER; }
    if raw & 0x0200 != 0 { b |= RIGHT_SHOULDER; }
    if raw & 0x1000 != 0 { b |= A; }
    if raw & 0x2000 != 0 { b |= B; }
    if raw & 0x4000 != 0 { b |= X; }
    if raw & 0x8000 != 0 { b |= Y; }
    ControllerState {
        buttons: b,
        left_trigger: f32::from(gp.left_trigger) / 255.0,
        right_trigger: f32::from(gp.right_trigger) / 255.0,
        left_x: norm_axis(gp.thumb_lx),
        left_y: norm_axis(gp.thumb_ly),
        right_x: norm_axis(gp.thumb_rx),
        right_y: norm_axis(gp.thumb_ry),
        extras: if b & VIEW != 0 { CREATE } else { 0 },
    }
}

/// Which button pictures the prompts show: the same choice as on Linux.
#[path = "input/icons.rs"]
pub mod icons;

#[path = "input/report.rs"]
pub mod report;

#[path = "input/sdl_windows.rs"]
mod sdl;

static SWITCH_LABELS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether A, B, X and Y of a Nintendo pad are taken by their labels rather than their places.
pub fn set_switch_labels(on: bool) {
    SWITCH_LABELS.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn switch_labels() -> bool {
    SWITCH_LABELS.load(std::sync::atomic::Ordering::Relaxed)
}

/// A pad's state when first read, and whether it was touched since.
struct Seen {
    id: u64,
    rest: ControllerState,
    used: bool,
}

#[derive(Default)]
pub struct Controllers {
    pads: Vec<sdl::Read>,
    seen: Vec<Seen>,
    focused: bool,
}

fn xinput_pads() -> Vec<sdl::Read> {
    let Some(lib) = load_xinput() else { return Vec::new() };
    (0..4u32)
        .filter_map(|slot| {
            let mut state = XInputState::default();
            // SAFETY: valid writable XInputState.
            let there = unsafe { (lib.get_state)(slot, &mut state) } == 0;
            there.then(|| sdl::Read::xbox(u64::from(slot) + 1, map_state(&state.gamepad)))
        })
        .collect()
}

fn xinput_rumble(id: u64, low: u16, high: u16) {
    let Some(set) = load_xinput().and_then(|lib| lib.set_state) else { return };
    let Some(slot) = id.checked_sub(1).filter(|&slot| slot < 4) else { return };
    let mut levels = XInputVibration { left_motor_speed: low, right_motor_speed: high };
    // SAFETY: valid XInputVibration pointer and slot index in 0..4.
    unsafe { set(slot as u32, &mut levels) };
}

impl Controllers {
    /// Every pad there is; at rest while the window is not in front.
    pub fn connected(&mut self, focused: bool) -> Vec<(u64, ControllerState)> {
        self.focused = focused;
        self.pads = sdl::read().unwrap_or_else(xinput_pads);
        self.seen.retain(|seen| self.pads.iter().any(|pad| pad.id == seen.id));
        for pad in &self.pads {
            let Some(seen) = self.seen.iter_mut().find(|seen| seen.id == pad.id) else {
                self.seen.push(Seen { id: pad.id, rest: pad.state, used: false });
                continue;
            };
            let axes = |s: ControllerState| [s.left_x, s.left_y, s.right_x, s.right_y, s.left_trigger, s.right_trigger];
            seen.used |= pad.state.buttons & !seen.rest.buttons != 0
                || pad.create_pressed
                || axes(pad.state).into_iter().zip(axes(seen.rest)).any(|(at, start)| (at - start).abs() > 0.3);
        }
        self.pads.iter().map(|pad| (pad.id, if focused { pad.state } else { ControllerState::default() })).collect()
    }

    /// `connected`, without the pads nobody has touched since they appeared (as evdev's).
    pub fn in_use(&mut self, focused: bool) -> Vec<(u64, ControllerState)> {
        let mut pads = self.connected(focused);
        pads.retain(|&(id, _)| self.seen.iter().any(|seen| seen.id == id && seen.used));
        pads
    }

    pub fn rumble(&mut self, id: u64, low: u16, high: u16) {
        if !sdl::rumble(id, low, high) {
            xinput_rumble(id, low, high);
        }
    }

    /// A pad that cannot be read is left out of `connected`, so every listed one is readable.
    pub fn is_readable(&self, _id: u64) -> bool {
        true
    }

    /// The pad whose vibration goes to the grips of a Steam Controller as sound: the only one that Steam or SDL shows of
    /// such a controller, while it is played with. [`steam::grips`] looks for the controller itself.
    pub fn steam_grips(&self, seats: &[Option<u64>], strength: f32) -> Option<u64> {
        let mut candidates = self.pads.iter().filter(|pad| pad.steam);
        let pad = candidates.next().map(|pad| pad.id).filter(|id| self.focused && candidates.next().is_none() && seats.contains(&Some(*id)));
        let playing = steam::grips::route(pad.map(|_| 0), strength);
        pad.filter(|_| playing)
    }

    fn pad(&self, id: u64) -> Option<&sdl::Read> {
        self.pads.iter().find(|pad| pad.id == id)
    }

    fn icons(&self, id: u64) -> icons::Family {
        icons::shown(self.pad(id).map_or(icons::Family::Xbox, |pad| pad.family))
    }

    /// Whether the pad's prompts show PlayStation buttons: it is a PlayStation pad, or the player chose them.
    pub fn is_sony(&self, id: u64) -> bool {
        self.icons(id) == icons::Family::PlayStation
    }

    /// Whether the pad's prompts show Nintendo Switch buttons: it is a Switch pad, or the player chose them.
    pub fn is_nintendo(&self, id: u64) -> bool {
        self.icons(id) == icons::Family::Nintendo
    }

    /// Whether the pad's prompts show Steam Controller buttons: the player chose them.
    pub fn is_steam(&self, id: u64) -> bool {
        self.icons(id) == icons::Family::Steam
    }

    pub fn has_switch_labels(&self, id: u64) -> bool {
        self.pad(id).is_some_and(|pad| pad.family == icons::Family::Nintendo)
    }

    pub fn by_label(&self, id: u64, state: ControllerState) -> ControllerState {
        if !switch_labels() || !self.has_switch_labels(id) {
            return state;
        }
        let swapped = [(A, B), (B, A), (X, Y), (Y, X)];
        let faces = swapped.iter().fold(0, |bits, &(from, to)| if state.buttons & from != 0 { bits | to } else { bits });
        ControllerState { buttons: state.buttons & !(A | B | X | Y) | faces, ..state }
    }

    /// Which connection pad `id` is.
    pub fn plugged(&self, id: u64) -> Option<pad::Plugged> {
        self.pad(id).map(|pad| pad::Plugged::new(pad.id))
    }

    /// Whether a pad's input comes through another one: SDL shows a pad that a remapper doubles only once.
    pub fn remapped(&self, _pad: &pad::Plugged) -> bool {
        false
    }

    pub fn ids_of(&self, pad: &pad::Plugged) -> Option<(u16, u16)> {
        self.ids(pad.id())
    }

    /// The maker of pad `id`; its product is not told apart.
    pub fn ids(&self, id: u64) -> Option<(u16, u16)> {
        const SONY: u16 = 0x054c;
        const NINTENDO: u16 = 0x057e;
        const OTHER: u16 = 0x045e;
        let vendor = match self.pad(id)?.family {
            icons::Family::PlayStation => SONY,
            icons::Family::Nintendo => NINTENDO,
            _ => OTHER,
        };
        Some((vendor, 0))
    }

    pub fn may_be_sony(&self, id: u64) -> bool {
        self.pad(id).is_none_or(|pad| pad.family == icons::Family::PlayStation)
    }

    /// Per seat: whether the pad seated there pressed Create (a camera change) on this read.
    pub fn create_pressed<const N: usize>(&self, seats: &[Option<u64>; N]) -> [bool; N] {
        seats.map(|seat| seat.and_then(|id| self.pad(id)).is_some_and(|pad| pad.create_pressed))
    }

    /// The name of each pad there is now, for a list of them.
    pub fn names(&mut self) -> Vec<String> {
        self.connected(true);
        self.pads.iter().map(|pad| pad.name.to_string()).collect()
    }
}

pub mod pad {
    use std::path::{Path, PathBuf};

    use super::report::Output;
    pub(super) use super::steam::steam_grip_clients;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Kind {
        DualSense,
        DualSenseEdge,
        DualShock4,
        Other,
    }

    impl Kind {
        pub fn is_dualsense(self) -> bool {
            matches!(self, Kind::DualSense | Kind::DualSenseEdge)
        }
    }

    /// One connection of a pad: SDL numbers each anew.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Plugged(u64);

    impl Plugged {
        pub(super) fn new(id: u64) -> Self {
            Self(id)
        }

        pub(super) fn id(&self) -> u64 {
            self.0
        }

        /// The pad a [`Found::event`] names; 0, which SDL gives to none, for any other name.
        pub fn at(event: &Path) -> Self {
            Self(event.to_str().and_then(|name| name.strip_prefix(PREFIX)?.parse().ok()).unwrap_or(0))
        }

        pub fn still(&self) -> bool {
            super::sdl::found().iter().any(|pad| pad.id == self.0)
        }
    }

    const PREFIX: &str = "sdl:";

    pub(super) fn event(id: u64) -> PathBuf {
        format!("{PREFIX}{id}").into()
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Found {
        /// What Linux has a device file for: the connection's number.
        pub event: PathBuf,
        pub kind: Kind,
        pub name: String,
        pub usb: bool,
        pub(super) id: u64,
    }

    impl Found {
        pub fn is_usb(&self) -> bool {
            self.usb
        }

        pub fn is_bluetooth(&self) -> bool {
            !self.usb
        }

        /// SDL leaves out the copies that remappers make.
        pub fn is_virtual(&self) -> bool {
            false
        }
    }

    /// A Sony pad's triggers and lights.
    pub struct SonyOutput {
        found: Found,
        sent: Option<Output>,
    }

    impl SonyOutput {
        pub fn open(found: &Found) -> std::io::Result<Self> {
            Ok(Self { found: found.clone(), sent: None })
        }

        /// What the pad has already is not sent.
        pub fn set_outputs(&mut self, out: &Output) -> std::io::Result<()> {
            if self.sent.as_ref() != Some(out) {
                super::sdl::outputs(&self.found, out)?;
                self.sent = Some(*out);
            }
            Ok(())
        }
    }

    impl Drop for SonyOutput {
        /// Another pad has the outputs now: this one's triggers must not stay stiff.
        fn drop(&mut self) {
            use super::report::Trigger;
            if self.sent.is_some_and(|out| out.triggers.iter().flatten().any(|effect| *effect != Trigger::Off)) {
                let _ = super::sdl::outputs(&self.found, &Output { triggers: [Some(Trigger::Off); 2], ..Output::default() });
            }
        }
    }

    /// The pads the last read found (`Controllers`), as the paths of Linux's device trees say it there.
    pub fn scan(_dev: &std::path::Path, _sys: &std::path::Path) -> Vec<Found> {
        super::sdl::found()
    }

    pub fn access_problem(_found: &Found) -> Option<String> {
        None
    }

    /// Lets go of every motor and trigger as the program ends.
    pub fn stop_active_hid_rumble() {
        super::steam::grips::stop();
        super::sdl::let_go();
        for id in 1..=4 {
            super::xinput_rumble(id, 0, 0);
        }
    }
}

pub use sdl::audio;

#[path = "input/steam_windows.rs"]
pub mod steam;
