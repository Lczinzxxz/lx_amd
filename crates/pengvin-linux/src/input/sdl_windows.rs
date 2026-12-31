//! Pads through SDL 3 (`SDL3.dll` beside the program): Xbox pads by XInput as before, and those XInput does not
//! list, read by SDL's own drivers over USB and Bluetooth: DualShock 4, DualSense, Switch Pro and Joy-Con pads,
//! and many more. SDL takes a pad that Steam or another remapper shows twice only once.
//!
//! SDL starts at the first look at the pads and is asked on the thread that looks, under one lock; it listens for
//! pads that come and go on a thread of its own. Which of its functions such a program needs is Darner's finding
//! (`gameinput/sdl.rs`, GPL-3.0-or-later).

use std::ffi::{CStr, c_char, c_int, c_void};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError};
use std::time::{Duration, Instant};

use super::icons::Family;
use super::pad::{Found, Kind};
use super::report::{self, Output, Trigger};
use super::{
    A, B, CREATE, ControllerState, DOWN, GUIDE, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, RIGHT, RIGHT_SHOULDER,
    RIGHT_STICK, TOUCHPAD, UP, VIEW, X, Y,
};
use crate::winapi;

type Gamepad = *mut c_void;

const INIT_AUDIO: u32 = 0x10;
const INIT_GAMEPAD: u32 = 0x2000;

const HINTS: [(&CStr, &CStr); 5] = [
    // SDL would set the system's timer for the whole process.
    (c"SDL_TIMER_RESOLUTION", c"0"),
    (c"SDL_NO_SIGNAL_HANDLERS", c"1"),
    // Whether the window is in front is judged by who asks.
    (c"SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS", c"1"),
    // The thread that looks has no messages to hear of new pads by.
    (c"SDL_JOYSTICK_THREAD", c"1"),
    (c"SDL_JOYSTICK_HIDAPI", c"1"),
];

/// `SDL_GamepadButton` by place, and ours.
const BUTTONS: [(c_int, u32); 14] = [
    (0, A),
    (1, B),
    (2, X),
    (3, Y),
    (4, VIEW),
    (6, MENU),
    (7, LEFT_STICK),
    (8, RIGHT_STICK),
    (9, LEFT_SHOULDER),
    (10, RIGHT_SHOULDER),
    (11, UP),
    (12, DOWN),
    (13, LEFT),
    (14, RIGHT),
];
const GUIDE_BUTTON: c_int = 5;
const TOUCHPAD_BUTTON: c_int = 20;
const VALVE: u16 = 0x28de;

/// How often SDL is asked which pads there are.
const LIST_EVERY: Duration = Duration::from_millis(250);
/// SDL plays a rumble for a time; ours hold until the next, so one is asked for again before it ends.
const RUMBLE_MS: u32 = 5000;
const RUMBLE_AGAIN: Duration = Duration::from_secs(3);

macro_rules! api {
    ($($field:ident: $name:literal => fn($($arg:ty),*) $(-> $out:ty)?,)*) => {
        struct Api {
            $($field: unsafe extern "C" fn($($arg),*) $(-> $out)?,)*
        }

        impl Api {
            /// The functions of the module `dll`, or the name of one it lacks.
            fn bind(dll: winapi::HMODULE) -> Result<Api, &'static CStr> {
                Ok(Api {
                    $($field: {
                        // SAFETY: a loaded module and a name ended by a NUL.
                        let found = unsafe { winapi::GetProcAddress(dll, $name.as_ptr().cast()) };
                        if found.is_null() {
                            return Err($name);
                        }
                        // SAFETY: SDL 3's function of that name, as its headers declare it.
                        unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($arg),*) $(-> $out)?>(found) }
                    },)*
                })
            }
        }
    };
}

#[repr(C)]
#[derive(Default)]
struct AudioSpec {
    format: c_int,
    channels: c_int,
    rate: c_int,
}

api! {
    version: c"SDL_GetVersion" => fn() -> c_int,
    main_ready: c"SDL_SetMainReady" => fn(),
    hint: c"SDL_SetHint" => fn(*const c_char, *const c_char) -> bool,
    init: c"SDL_InitSubSystem" => fn(u32) -> bool,
    error: c"SDL_GetError" => fn() -> *const c_char,
    free: c"SDL_free" => fn(*mut c_void),
    joystick_events: c"SDL_SetJoystickEventsEnabled" => fn(bool),
    gamepad_events: c"SDL_SetGamepadEventsEnabled" => fn(bool),
    update: c"SDL_UpdateGamepads" => fn(),
    list: c"SDL_GetGamepads" => fn(*mut c_int) -> *mut u32,
    open: c"SDL_OpenGamepad" => fn(u32) -> Gamepad,
    close: c"SDL_CloseGamepad" => fn(Gamepad),
    connected: c"SDL_GamepadConnected" => fn(Gamepad) -> bool,
    name: c"SDL_GetGamepadName" => fn(Gamepad) -> *const c_char,
    kind: c"SDL_GetGamepadTypeForID" => fn(u32) -> c_int,
    vendor: c"SDL_GetGamepadVendorForID" => fn(u32) -> u16,
    product: c"SDL_GetGamepadProductForID" => fn(u32) -> u16,
    connection: c"SDL_GetGamepadConnectionState" => fn(Gamepad) -> c_int,
    touchpads: c"SDL_GetNumGamepadTouchpads" => fn(Gamepad) -> c_int,
    button: c"SDL_GetGamepadButton" => fn(Gamepad, c_int) -> bool,
    axis: c"SDL_GetGamepadAxis" => fn(Gamepad, c_int) -> i16,
    rumble: c"SDL_RumbleGamepad" => fn(Gamepad, u16, u16, u32) -> bool,
    light: c"SDL_SetGamepadLED" => fn(Gamepad, u8, u8, u8) -> bool,
    effect: c"SDL_SendGamepadEffect" => fn(Gamepad, *const c_void, c_int) -> bool,
    audio_devices: c"SDL_GetAudioPlaybackDevices" => fn(*mut c_int) -> *mut u32,
    audio_name: c"SDL_GetAudioDeviceName" => fn(u32) -> *const c_char,
    audio_format: c"SDL_GetAudioDeviceFormat" => fn(u32, *mut AudioSpec, *mut c_int) -> bool,
    audio_open: c"SDL_OpenAudioDeviceStream" => fn(u32, *const AudioSpec, *const c_void, *mut c_void) -> *mut c_void,
    audio_start: c"SDL_ResumeAudioStreamDevice" => fn(*mut c_void) -> bool,
    audio_put: c"SDL_PutAudioStreamData" => fn(*mut c_void, *const c_void, c_int) -> bool,
    audio_queued: c"SDL_GetAudioStreamQueued" => fn(*mut c_void) -> c_int,
    audio_close: c"SDL_DestroyAudioStream" => fn(*mut c_void),
}

/// One pad as it was read.
#[derive(Clone)]
pub(super) struct Read {
    pub id: u64,
    pub state: ControllerState,
    pub family: Family,
    /// A Sony pad's Create went down with this read.
    pub create_pressed: bool,
    /// One of Valve's: a Steam Controller, or the pad Steam shows for one.
    pub steam: bool,
    pub name: Arc<str>,
}

impl Read {
    pub(super) fn xbox(id: u64, state: ControllerState) -> Read {
        static NAME: OnceLock<Arc<str>> = OnceLock::new();
        let name = NAME.get_or_init(|| "XInput controller".into()).clone();
        Read { id, state, family: Family::Xbox, create_pressed: false, steam: false, name }
    }
}

struct Pad {
    id: u32,
    gamepad: Gamepad,
    name: Arc<str>,
    family: Family,
    kind: Kind,
    usb: bool,
    steam: bool,
    /// Its click is View, and Create a camera change, as on Linux.
    touchpad: bool,
    create_down: bool,
    rumble: Option<((u16, u16), Instant)>,
    triggers_held: bool,
}

// SAFETY: SDL's gamepads may be used from any thread; ours are only under the lock.
unsafe impl Send for Pad {}

#[derive(Default)]
struct Pads {
    open: Vec<Pad>,
    listed: Option<Instant>,
    /// Pads SDL could not open, not tried again while it lists them.
    refused: Vec<u32>,
}

struct Sdl {
    api: Api,
    pads: Mutex<Pads>,
}

static SDL: OnceLock<Option<Sdl>> = OnceLock::new();

/// SDL, started at the first call; `None` where there is no `SDL3.dll` or it does not start.
fn sdl() -> Option<&'static Sdl> {
    SDL.get_or_init(|| match start() {
        Ok(sdl) => Some(sdl),
        Err(why) => {
            tracing::warn!("controllers: only those of XInput: {why}");
            None
        }
    })
    .as_ref()
}

fn start() -> Result<Sdl, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let path = exe.with_file_name("SDL3.dll");
    let wide = winapi::to_wide(&path.to_string_lossy());
    // SAFETY: a path ended by a zero.
    let dll = unsafe { winapi::LoadLibraryW(wide.as_ptr()) };
    if dll.is_null() {
        return Err(format!("SDL3.dll does not load: {}", std::io::Error::last_os_error()));
    }
    let api = Api::bind(dll).map_err(|name| format!("SDL3.dll has no {}", name.to_string_lossy()))?;
    // SAFETY: SDL's functions, with strings ended by a NUL.
    unsafe {
        (api.main_ready)();
        for (name, value) in HINTS {
            (api.hint)(name.as_ptr(), value.as_ptr());
        }
        if !(api.init)(INIT_GAMEPAD) {
            return Err(format!("SDL's gamepads do not start: {}", api.why()));
        }
        // The pads are asked; nobody reads SDL's events.
        (api.joystick_events)(false);
        (api.gamepad_events)(false);
        let version = (api.version)();
        tracing::info!("controllers: SDL {}.{}.{}", version / 1_000_000, version / 1000 % 1000, version % 1000);
    }
    Ok(Sdl { api, pads: Mutex::default() })
}

/// A string of SDL's.
///
/// # Safety
/// `text` is null or ended by a NUL.
unsafe fn string(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: the caller's promise.
    unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
}

impl Api {
    fn why(&self) -> String {
        // SAFETY: SDL's own string, good until this thread's next call.
        unsafe { string((self.error)()) }
    }

    /// The ids `list` gives.
    fn ids(&self, list: unsafe extern "C" fn(*mut c_int) -> *mut u32) -> Option<Vec<u32>> {
        let mut count = 0;
        // SAFETY: SDL writes the count and gives an array of that many, which is freed once copied.
        unsafe {
            let ids = list(&mut count);
            if ids.is_null() {
                return None;
            }
            let copied = std::slice::from_raw_parts(ids, count.max(0) as usize).to_vec();
            (self.free)(ids.cast());
            Some(copied)
        }
    }

    fn state(&self, pad: &mut Pad) -> (ControllerState, bool) {
        // SAFETY: an open gamepad and SDL's numbers for buttons and axes.
        let (held, axis) = (|button| unsafe { (self.button)(pad.gamepad, button) }, |axis| f32::from(unsafe { (self.axis)(pad.gamepad, axis) }) / 32767.0);
        let mut buttons = BUTTONS.iter().filter(|&&(button, _)| held(button)).fold(0, |all, &(_, bit)| all | bit);
        let mut extras = if held(GUIDE_BUTTON) { GUIDE } else { 0 };
        let create = buttons & VIEW != 0;
        if create {
            extras |= CREATE;
        }
        let mut create_pressed = false;
        if pad.touchpad {
            create_pressed = create && !pad.create_down;
            buttons &= !VIEW;
            if held(TOUCHPAD_BUTTON) {
                buttons |= VIEW;
                extras |= TOUCHPAD;
            }
        }
        pad.create_down = create;
        let stick = |at| axis(at).clamp(-1.0, 1.0);
        let state = ControllerState {
            buttons,
            left_x: stick(0),
            left_y: -stick(1),
            right_x: stick(2),
            right_y: -stick(3),
            left_trigger: axis(4).clamp(0.0, 1.0),
            right_trigger: axis(5).clamp(0.0, 1.0),
            extras,
        };
        (state, create_pressed)
    }

    fn open_pad(&self, id: u32) -> Option<Pad> {
        // SAFETY: an id SDL lists; the gamepad is used only where it opened.
        unsafe {
            let (kind, product) = ((self.kind)(id), (self.product)(id));
            let gamepad = (self.open)(id);
            if gamepad.is_null() {
                tracing::warn!(vendor = format_args!("{:04x}", (self.vendor)(id)), product = format_args!("{product:04x}"), "controllers: one does not open: {}", self.why());
                return None;
            }
            let (family, kind) = named(kind, product);
            let name = string((self.name)(gamepad));
            const WIRED: c_int = 1;
            let usb = (self.connection)(gamepad) == WIRED;
            tracing::info!(%name, ?family, ?kind, usb, "controllers: one connected");
            Some(Pad {
                id,
                gamepad,
                name: name.into(),
                family,
                kind,
                usb,
                steam: (self.vendor)(id) == VALVE,
                touchpad: family == Family::PlayStation && (self.touchpads)(gamepad) > 0,
                create_down: false,
                rumble: None,
                triggers_held: false,
            })
        }
    }
}

/// The button pictures and the outputs of a pad of SDL's `SDL_GamepadType` `kind`.
fn named(kind: c_int, product: u16) -> (Family, Kind) {
    const DUALSENSE_EDGE: u16 = 0x0df2;
    match kind {
        4 => (Family::PlayStation, Kind::Other),
        5 => (Family::PlayStation, Kind::DualShock4),
        6 if product == DUALSENSE_EDGE => (Family::PlayStation, Kind::DualSenseEdge),
        6 => (Family::PlayStation, Kind::DualSense),
        7..=10 => (Family::Nintendo, Kind::Other),
        _ => (Family::Xbox, Kind::Other),
    }
}

impl Sdl {
    fn pads(&self) -> MutexGuard<'_, Pads> {
        self.pads.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn read(&self) -> Vec<Read> {
        let api = &self.api;
        let mut pads = self.pads();
        let Pads { open, listed, refused } = &mut *pads;
        // SAFETY: plain calls; every gamepad in `open` is open until it is closed here, once.
        unsafe { (api.update)() };
        open.retain(|pad| {
            // SAFETY: as above.
            let there = unsafe { (api.connected)(pad.gamepad) };
            if !there {
                tracing::info!(name = %pad.name, "controllers: one disconnected");
                // SAFETY: as above.
                unsafe { (api.close)(pad.gamepad) };
            }
            there
        });
        if listed.is_none_or(|at| at.elapsed() >= LIST_EVERY) {
            *listed = Some(Instant::now());
            let ids = api.ids(api.list).unwrap_or_default();
            refused.retain(|id| ids.contains(id));
            for id in ids {
                if refused.contains(&id) || open.iter().any(|pad| pad.id == id) {
                    continue;
                }
                match api.open_pad(id) {
                    Some(pad) => open.push(pad),
                    None => refused.push(id),
                }
            }
        }
        open.iter_mut()
            .map(|pad| {
                if let Some((levels, at)) = &mut pad.rumble
                    && at.elapsed() >= RUMBLE_AGAIN
                {
                    *at = Instant::now();
                    // SAFETY: as above.
                    unsafe { (api.rumble)(pad.gamepad, levels.0, levels.1, RUMBLE_MS) };
                }
                let (state, create_pressed) = api.state(pad);
                Read { id: u64::from(pad.id), state, family: pad.family, create_pressed, steam: pad.steam, name: pad.name.clone() }
            })
            .collect()
    }
}

/// Every pad there is; `None` without SDL.
pub(super) fn read() -> Option<Vec<Read>> {
    Some(sdl()?.read())
}

/// Sets a pad's motors until the next call; false without SDL.
pub(super) fn rumble(id: u64, low: u16, high: u16) -> bool {
    let Some(sdl) = sdl() else { return false };
    if let Some(pad) = sdl.pads().open.iter_mut().find(|pad| u64::from(pad.id) == id) {
        let rest = (low, high) == (0, 0);
        if rest && pad.rumble.is_none() {
            return true;
        }
        pad.rumble = (!rest).then(|| ((low, high), Instant::now()));
        // SAFETY: an open gamepad.
        unsafe { (sdl.api.rumble)(pad.gamepad, low, high, if rest { 0 } else { RUMBLE_MS }) };
    }
    true
}

/// The pads the last read found.
pub(super) fn found() -> Vec<Found> {
    let Some(sdl) = sdl() else { return Vec::new() };
    let pads = sdl.pads();
    pads.open.iter().map(|pad| Found { event: super::pad::event(u64::from(pad.id)), kind: pad.kind, name: pad.name.to_string(), usb: pad.usb, id: u64::from(pad.id) }).collect()
}

/// Sends a Sony pad its trigger effects and lights.
pub(super) fn outputs(found: &Found, out: &Output) -> std::io::Result<()> {
    let gone = || std::io::Error::from(std::io::ErrorKind::NotConnected);
    let sdl = sdl().ok_or_else(gone)?;
    let mut pads = sdl.pads();
    let pad = pads.open.iter_mut().find(|pad| u64::from(pad.id) == found.id).ok_or_else(gone)?;
    pad.triggers_held = out.triggers.iter().flatten().any(|effect| *effect != Trigger::Off);
    sdl.api.send(pad, out).then_some(()).ok_or_else(|| std::io::Error::other(sdl.api.why()))
}

impl Api {
    fn send(&self, pad: &Pad, out: &Output) -> bool {
        // SAFETY: an open gamepad; the bytes live for the call.
        unsafe {
            match pad.kind {
                Kind::DualSense | Kind::DualSenseEdge => {
                    let bytes = report::effects(out);
                    (self.effect)(pad.gamepad, bytes.as_ptr().cast(), bytes.len() as c_int)
                }
                // The light bar is all it has.
                Kind::DualShock4 => out.light_bar.is_none_or(|[r, g, b]| (self.light)(pad.gamepad, r, g, b)),
                Kind::Other => true,
            }
        }
    }
}

/// Motors and triggers at rest as the program ends. A thread that ended with the lock held must not keep it here.
pub(super) fn let_go() {
    // It is not started for this.
    let Some(Some(sdl)) = SDL.get() else { return };
    let mut pads = match sdl.pads.try_lock() {
        Ok(pads) => pads,
        Err(TryLockError::Poisoned(pads)) => pads.into_inner(),
        Err(TryLockError::WouldBlock) => return,
    };
    let rest = Output { triggers: [Some(Trigger::Off); 2], ..Output::default() };
    for pad in &mut pads.open {
        if pad.rumble.take().is_some() {
            // SAFETY: an open gamepad.
            unsafe { (sdl.api.rumble)(pad.gamepad, 0, 0, 0) };
        }
        if std::mem::take(&mut pad.triggers_held) {
            sdl.api.send(pad, &rest);
        }
    }
}

pub mod audio {
    //! A wired DualSense as a sound card: its first two channels are the speaker, the other two the motors in its
    //! grips, which Windows shows as one four-channel output.

    use super::*;

    const F32: c_int = 0x8120;
    /// What is given ahead of what the pad has played: 21 ms.
    const AHEAD: usize = 1024;

    pub struct Backend {
        sdl: &'static Sdl,
    }

    impl Backend {
        pub fn load() -> std::io::Result<Self> {
            Ok(Self { sdl: sdl().ok_or_else(|| std::io::Error::other("no SDL3.dll"))? })
        }
    }

    /// As on Linux, where it borrows the backend.
    pub struct Player<'a> {
        sdl: &'static Sdl,
        stream: *mut c_void,
        backend: std::marker::PhantomData<&'a Backend>,
    }

    impl<'a> Player<'a> {
        pub fn open(backend: &'a Backend, card: u32, rate: u32) -> std::io::Result<Option<Self>> {
            let api = &backend.sdl.api;
            let spec = AudioSpec { format: F32, channels: 4, rate: rate as c_int };
            // SAFETY: `spec` lives for the call; no callback. The stream is the player's alone.
            unsafe {
                let stream = (api.audio_open)(card, &spec, std::ptr::null(), std::ptr::null_mut());
                if stream.is_null() {
                    return Err(std::io::Error::other(api.why()));
                }
                let player = Self { sdl: backend.sdl, stream, backend: std::marker::PhantomData };
                if !(api.audio_start)(stream) {
                    return Err(std::io::Error::other(api.why()));
                }
                Ok(Some(player))
            }
        }

        /// Fills what the pad has room for, at most `buffer`; how many frames that was.
        pub fn play(&mut self, buffer: &mut [[f32; 4]], mut fill: impl FnMut(&mut [[f32; 4]])) -> std::io::Result<usize> {
            let api = &self.sdl.api;
            // SAFETY: the stream is open until the player goes.
            let queued = unsafe { (api.audio_queued)(self.stream) };
            let queued = usize::try_from(queued).map_err(|_| std::io::Error::other(api.why()))? / size_of::<[f32; 4]>();
            let frames = AHEAD.saturating_sub(queued).min(buffer.len());
            if frames == 0 {
                return Ok(0);
            }
            let data = &mut buffer[..frames];
            fill(data);
            // SAFETY: SDL copies the samples.
            if unsafe { (api.audio_put)(self.stream, data.as_ptr().cast(), size_of_val(data) as c_int) } {
                Ok(frames)
            } else {
                Err(std::io::Error::other(api.why()))
            }
        }
    }

    impl Drop for Player<'_> {
        fn drop(&mut self) {
            // SAFETY: opened by `open`, closed once; its device goes with it.
            unsafe { (self.sdl.api.audio_close)(self.stream) };
        }
    }

    pub mod dualsense {
        //! What Linux sends a DualSense beside its sound card. On Windows a wired one needs nothing more, and one on
        //! Bluetooth keeps the title's sound on the main output.

        use std::time::Duration;

        use super::super::super::pad::{Found, Plugged};

        pub const BLOCK: usize = 512;
        pub const PERIOD: Duration = Duration::from_nanos(10_666_667);

        /// `pengvin run` reports it on Linux, for sound over Bluetooth.
        pub enum OpusStatus {
            Ready,
            LibraryUnavailable,
            EncoderFailed,
        }

        pub fn opus_status() -> OpusStatus {
            OpusStatus::Ready
        }

        pub struct Link {
            on: bool,
        }

        impl Link {
            pub fn open(pad: &Found, _plugged: &Plugged) -> std::io::Result<Self> {
                if pad.is_usb() { Ok(Self { on: false }) } else { Err(std::io::Error::other("sound over Bluetooth is not there on Windows")) }
            }

            pub fn permit(&mut self) -> std::io::Result<bool> {
                Ok(true)
            }

            pub fn route(&mut self, on: bool) -> std::io::Result<()> {
                self.on = on;
                Ok(())
            }

            pub fn restart_voices(&mut self) -> std::io::Result<()> {
                Ok(())
            }

            pub fn send(&mut self, _pcm: &[[f32; 4]; BLOCK]) -> std::io::Result<usize> {
                Err(std::io::Error::other("sound over Bluetooth is not there on Windows"))
            }

            pub fn settled(&self) -> bool {
                true
            }

            pub fn speaker_ready(&self) -> bool {
                self.on
            }
        }
    }

    /// The four-channel output of the wired DualSense `pad`: the first by its name, as Windows ties none to a pad.
    pub fn usb_card(_sys: &std::path::Path, pad: &Found) -> Option<u32> {
        if !pad.usb {
            return None;
        }
        let api = &sdl()?.api;
        static STARTED: OnceLock<bool> = OnceLock::new();
        // SAFETY: a plain call; sound is only started once such a pad is there.
        if !*STARTED.get_or_init(|| unsafe { (api.init)(INIT_AUDIO) }) {
            return None;
        }
        api.ids(api.audio_devices)?.into_iter().find(|&device| {
            let (mut spec, mut frames) = (AudioSpec::default(), 0);
            // SAFETY: a device SDL lists; the format is written for the call.
            let (name, told) = unsafe { (string((api.audio_name)(device)), (api.audio_format)(device, &mut spec, &mut frames)) };
            told && spec.channels == 4 && (name.contains("DualSense") || name.contains("Wireless Controller"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pads_show_their_makers_buttons() {
        assert_eq!(named(6, 0x0ce6), (Family::PlayStation, Kind::DualSense));
        assert_eq!(named(6, 0x0df2), (Family::PlayStation, Kind::DualSenseEdge));
        assert_eq!(named(5, 0x09cc), (Family::PlayStation, Kind::DualShock4));
        assert_eq!(named(7, 0x2009), (Family::Nintendo, Kind::Other));
        assert_eq!(named(10, 0), (Family::Nintendo, Kind::Other));
        assert_eq!(named(3, 0x028e), (Family::Xbox, Kind::Other));
    }

    #[repr(C)]
    struct Virtual {
        version: u32,
        /// type, padding, vendor, product, axes, buttons, balls, hats, touchpads, sensors, padding (2).
        numbers: [u16; 12],
        masks: [u32; 2],
        name: *const c_char,
        touchpads: *const [u16; 4],
        sensors: *const c_void,
        userdata: *mut c_void,
        update: usize,
        player: usize,
        rumble: Option<unsafe extern "C" fn(*mut c_void, u16, u16) -> bool>,
        rumble_triggers: usize,
        light: Option<unsafe extern "C" fn(*mut c_void, u8, u8, u8) -> bool>,
        effect: Option<unsafe extern "C" fn(*mut c_void, *const c_void, c_int) -> bool>,
        sensors_on: usize,
        cleanup: usize,
    }

    static RUMBLED: Mutex<(u16, u16)> = Mutex::new((0, 0));
    static EFFECT: Mutex<Vec<u8>> = Mutex::new(Vec::new());

    unsafe extern "C" fn rumbled(_: *mut c_void, low: u16, high: u16) -> bool {
        *RUMBLED.lock().unwrap() = (low, high);
        true
    }

    unsafe extern "C" fn effect(_: *mut c_void, bytes: *const c_void, count: c_int) -> bool {
        // SAFETY: SDL hands on the bytes it was given.
        *EFFECT.lock().unwrap() = unsafe { std::slice::from_raw_parts(bytes.cast::<u8>(), count as usize) }.to_vec();
        true
    }

    /// SDL's own pads made of nothing: a DualSense and a Switch Pro pad are found, read and answered.
    /// Needs `SDL3.dll` beside the test program.
    #[test]
    fn pads_are_read_and_answered() {
        let Some(sdl) = sdl() else {
            println!("no SDL3.dll beside the test program: nothing tried");
            return;
        };
        // SAFETY: SDL 3's functions, as its headers declare them.
        unsafe {
            let dll = winapi::LoadLibraryW(winapi::to_wide("SDL3.dll").as_ptr());
            let of = |name: &CStr| winapi::GetProcAddress(dll, name.as_ptr().cast());
            let attach: unsafe extern "C" fn(*const Virtual) -> u32 = std::mem::transmute(of(c"SDL_AttachVirtualJoystick"));
            let joystick: unsafe extern "C" fn(Gamepad) -> *mut c_void = std::mem::transmute(of(c"SDL_GetGamepadJoystick"));
            let button: unsafe extern "C" fn(*mut c_void, c_int, bool) -> bool = std::mem::transmute(of(c"SDL_SetJoystickVirtualButton"));
            let axis: unsafe extern "C" fn(*mut c_void, c_int, i16) -> bool = std::mem::transmute(of(c"SDL_SetJoystickVirtualAxis"));
            let detach: unsafe extern "C" fn(u32) -> bool = std::mem::transmute(of(c"SDL_DetachVirtualJoystick"));
            assert_eq!(size_of::<Virtual>(), 136);
            let make = |name: &'static CStr, vendor, product, touchpads: u16| {
                let desc = Virtual {
                    version: size_of::<Virtual>() as u32,
                    numbers: [1, 0, vendor, product, 6, 21, 0, 0, touchpads, 0, 0, 0],
                    masks: [0; 2],
                    name: name.as_ptr(),
                    touchpads: &[2, 0, 0, 0],
                    sensors: std::ptr::null(),
                    userdata: std::ptr::null_mut(),
                    update: 0,
                    player: 0,
                    rumble: Some(rumbled),
                    rumble_triggers: 0,
                    light: None,
                    effect: Some(effect),
                    sensors_on: 0,
                    cleanup: 0,
                };
                let id = attach(&desc);
                assert_ne!(id, 0, "{}", sdl.api.why());
                id
            };
            let ids = [make(c"DualSense Wireless Controller", 0x054c, 0x0ce6, 1), make(c"Pro Controller", 0x057e, 0x2009, 0)];
            sdl.pads().listed = None;
            let of = |reads: Vec<Read>, id: u32| reads.into_iter().find(|read| read.id == u64::from(id)).expect("the pad is read");
            let first = sdl.read();
            assert_eq!(of(first.clone(), ids[0]).family, Family::PlayStation);
            assert_eq!(of(first, ids[1]).family, Family::Nintendo);
            let [sony, switch] = ids.map(|id| joystick(sdl.pads().open.iter().find(|pad| pad.id == id).unwrap().gamepad));

            assert!(button(sony, 0, true) && button(sony, 4, true) && axis(sony, 1, -32768) && axis(sony, 5, 32767));
            assert!(button(switch, 6, true) && button(switch, 14, true));
            let read = of(sdl.read(), ids[0]);
            assert_eq!((read.state.buttons, read.create_pressed), (A, true), "Create is no View on a pad with a touchpad");
            assert_eq!(read.state.extras & CREATE, CREATE);
            assert!(read.state.left_y > 0.99 && read.state.right_trigger > 0.99, "{:?}", read.state);
            assert!(!of(sdl.read(), ids[0]).create_pressed, "pressed once");
            assert!(button(sony, 20, true));
            assert_eq!(of(sdl.read(), ids[0]).state.buttons, A | VIEW);
            assert_eq!(of(sdl.read(), ids[1]).state.buttons, MENU | RIGHT);

            assert!(rumble(u64::from(ids[0]), 100, 200));
            assert_eq!(*RUMBLED.lock().unwrap(), (100, 200));
            let found = found().into_iter().find(|found| found.id == u64::from(ids[0])).unwrap();
            assert_eq!(found.kind, Kind::DualSense);
            let held = Output { triggers: [Some(Trigger::Feedback { position: 3, strength: 5 }), None], ..Output::default() };
            outputs(&found, &held).unwrap();
            assert_eq!(*EFFECT.lock().unwrap(), report::effects(&held));
            let_go();
            assert_eq!(*RUMBLED.lock().unwrap(), (0, 0));

            for id in ids {
                assert!(detach(id));
            }
            assert!(!sdl.read().iter().any(|read| ids.iter().any(|&id| read.id == u64::from(id))), "gone again");
        }
    }
}
