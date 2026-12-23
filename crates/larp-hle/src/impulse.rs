//! Impulse triggers on Xbox pads (`LARP_IMPULSE_TRIGGERS=1`, off unless set;
//! build 1.0.2.1 only, Windows only). Xbox One and Series pads have a motor
//! in each trigger. XInput cannot drive them, so the title's own trigger
//! levels (`SetRumble`'s third and fourth values) were dropped for these
//! pads. Here they reach the pad, together with feedback made from the
//! player's vehicle in the style of racing games:
//!
//! - left trigger: a light hum while braking, and 15 Hz ABS pulses under hard
//!   braking that slows the car fast or lets it slide;
//! - right trigger: traction loss at launch, the drift angle, a pulse at each
//!   upshift (estimated from the speed), and a shake from a damaged engine;
//! - both: a short pulse on impacts and landings.
//!
//! The vehicle is read once per script update, on the title's script thread:
//! an entry hook on the script update (`0x144f677a0`) takes its return, and
//! when it returns six of the title's script functions are called (the
//! player, the vehicle they are in, its speed, its speed in its own frame,
//! whether it is in the air, its engine health). Each function is found by
//! its RVA and checked by the hash its argument-count guard names. The pad's
//! own trigger pulls are gas and brake.
//!
//! The four motors go out through Windows.Gaming.Input, every 12 ms, while
//! exactly one Xbox pad is connected (one gamepad there and one XInput slot
//! taken); otherwise nothing changes and the grips stay on XInput.
//! Bluetooth pads may not expose their trigger motors to Windows; USB and the
//! Xbox wireless adapter do.
//!
//! `LARP_IMPULSE_GAIN=<0..2>` scales the vehicle feedback (1);
//! `LARP_IMPULSE_TEST=1` cycles the motors every 12 s (left trigger, right
//! trigger, both, grips, all four, silence); `LARP_IMPULSE_LOG=1` writes
//! the vehicle readings and trigger levels once a second.
//!
//! Ported from Darner (81d4687d, GPL-3.0): the vehicle feedback model and
//! its defaults, the script functions it reads, the call context layout and
//! the way handlers are recognised.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::scripthook::{self, Native};

use scripthook::BUILD_1_0_2_1;

const PLAYER_PED_ID: Native = Native { rva: 0x450_4480, hash: 0x6471_f11f_f69d_8a77 };
const GET_VEHICLE_PED_IS_IN: Native = Native { rva: 0x4bf_5050, hash: 0xe5d1_5782_9f6b_52fe };
const GET_ENTITY_SPEED: Native = Native { rva: 0x3c0_a900, hash: 0x5acc_207e_0494_5aef };
const GET_ENTITY_SPEED_VECTOR: Native = Native { rva: 0x3c0_a880, hash: 0x95be_623a_0d24_f67e };
const IS_ENTITY_IN_AIR: Native = Native { rva: 0x3c0_ded0, hash: 0xb68d_ff49_7791_c813 };
const GET_VEHICLE_ENGINE_HEALTH: Native = Native { rva: 0x4a8_65d0, hash: 0xbc4d_df7e_6f24_0053 };

const NATIVES: [Native; 6] = [
    PLAYER_PED_ID,
    GET_VEHICLE_PED_IS_IN,
    GET_ENTITY_SPEED,
    GET_ENTITY_SPEED_VECTOR,
    IS_ENTITY_IN_AIR,
    GET_VEHICLE_ENGINE_HEALTH,
];

/// The output period (about 80 Hz) and how often the pad is looked for.
const OUTPUT: Duration = Duration::from_millis(12);
const LOOK_FOR_PAD: Duration = Duration::from_secs(2);

/// The script update is hooked and the six functions were found.
static HOOKED: AtomicBool = AtomicBool::new(false);
/// An Xbox pad's four motors are ours (slot 0); see [`takes_slot`].
static DRIVING: AtomicBool = AtomicBool::new(false);
/// The vehicle feedback's trigger levels, f32 bits.
static VEHICLE_LT: AtomicU32 = AtomicU32::new(0);
static VEHICLE_RT: AtomicU32 = AtomicU32::new(0);
/// The title's trigger levels and grip motor speeds for slot 0, f32 bits
/// and two u16s.
static TITLE_LT: AtomicU32 = AtomicU32::new(0);
static TITLE_RT: AtomicU32 = AtomicU32::new(0);
static GRIP: AtomicU32 = AtomicU32::new(0);
/// Last time (ms since start) the readings were logged.
static LOGGED: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static ENGINE: RefCell<Engine> = RefCell::new(Engine::default());
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

/// Whether impulse triggers are wanted (`LARP_IMPULSE_TRIGGERS=1`, off unless
/// set: the pads' rumble stays on XInput as before).
pub fn enabled() -> bool {
    static ON: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| env("LARP_IMPULSE_TRIGGERS").is_some_and(|v| v == "1"));
    *ON
}

fn test_mode() -> bool {
    static ON: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| env("LARP_IMPULSE_TEST").is_some_and(|v| v == "1"));
    *ON
}

fn log_wanted() -> bool {
    static ON: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| env("LARP_IMPULSE_LOG").is_some_and(|v| v == "1"));
    *ON
}

fn gain() -> f32 {
    static GAIN: std::sync::LazyLock<f32> = std::sync::LazyLock::new(|| {
        env("LARP_IMPULSE_GAIN")
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|g| g.is_finite())
            .map_or(1.0, |g| g.clamp(0.0, 2.0))
    });
    *GAIN
}

fn start() -> Instant {
    static START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
    *START
}

fn now_ms() -> u64 {
    start().elapsed().as_millis() as u64
}

fn load(a: &AtomicU32) -> f32 {
    f32::from_bits(a.load(Ordering::Relaxed))
}

/// The pad slot whose motors the impulse output sets (all four, grips
/// included): the rumble thread leaves it alone and hands its grip speeds
/// over with [`grip`].
pub(crate) fn takes_slot(slot: usize) -> bool {
    slot == 0 && DRIVING.load(Ordering::Acquire)
}

/// The grip motor speeds the title asked for on slot 0.
pub(crate) fn grip(low: u16, high: u16) {
    GRIP.store(u32::from(low) << 16 | u32::from(high), Ordering::Relaxed);
}

/// The title's trigger levels from `SetRumble` for `slot`.
pub(crate) fn title_triggers(slot: usize, left: f32, right: f32) {
    if slot == 0 {
        TITLE_LT.store(left.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        TITLE_RT.store(right.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }
}

/// Hooks the script update and starts the output thread.
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(blake3_hex: &str, _base: usize) {
    if !enabled() {
        return;
    }
    if !cfg!(windows) {
        return;
    }
    let _ = start();
    // The output works on any build: it forwards the title's own levels.
    std::thread::Builder::new()
        .name("impulse triggers".into())
        .spawn(output_loop)
        .ok();
    if !blake3_hex.to_ascii_lowercase().starts_with(BUILD_1_0_2_1) {
        tracing::info!(
            "impulse triggers: the title's own trigger levels only (the vehicle feedback is for build 1.0.2.1)"
        );
        return;
    }
    if !scripthook::check(&NATIVES) {
        tracing::warn!("impulse triggers: the script update is not hooked or a script function is not where 1.0.2.1 has it; vehicle feedback off");
        return;
    }
    HOOKED.store(true, Ordering::Release);
    tracing::info!("impulse triggers: vehicle feedback on the script update");
}

/// Calls `native` (see [`scripthook::call`]).
///
/// # Safety
/// On the script thread, after its update; functions checked in [`install`].
unsafe fn call(native: Native, args: &[u64]) -> [u64; 4] {
    // SAFETY: the caller's promise.
    unsafe { scripthook::call(native, args) }
}

fn f32_low(word: u64) -> f32 {
    f32::from_bits(word as u32)
}

/// After each script update: reads the player's vehicle and updates the
/// trigger levels the output sends.
pub(crate) fn tick() {
    if !HOOKED.load(Ordering::Acquire) {
        return;
    }
    if !DRIVING.load(Ordering::Acquire) || test_mode() {
        ENGINE.with(|e| e.borrow_mut().reset());
        return;
    }
    // SAFETY: on the script thread, after its update; functions checked.
    let sample = unsafe {
        let ped = call(PLAYER_PED_ID, &[]);
        if ped[0] == 0 && ped[1] == 0 {
            None
        } else {
            let vehicle = call(GET_VEHICLE_PED_IS_IN, &[ped[0], ped[1], 0]);
            if vehicle[0] == 0 && vehicle[1] == 0 {
                Some(Sample::default())
            } else {
                let v = [vehicle[0], vehicle[1]];
                let speed = f32_low(call(GET_ENTITY_SPEED, &v)[0]);
                let air = call(IS_ENTITY_IN_AIR, &v)[0] & 0xff != 0;
                let health = f32_low(call(GET_VEHICLE_ENGINE_HEALTH, &v)[0]);
                let local = call(GET_ENTITY_SPEED_VECTOR, &[v[0], v[1], 1]);
                let (brake, throttle) = pad_triggers();
                Some(Sample {
                    valid: true,
                    airborne: air,
                    speed,
                    local: [f32_low(local[0]), f32_low(local[0] >> 32), f32_low(local[1])],
                    // The title's scale is 0 to 1000; 1 or below is taken as 0 to 1.
                    engine_health: if health > 1.0 { health / 1000.0 } else { health },
                    throttle,
                    brake,
                    now_ms: now_ms(),
                })
            }
        }
    };
    let sample = sample.unwrap_or_default();
    let (lt, rt) = ENGINE.with(|e| e.borrow_mut().update(&sample, &Config::with_gain(gain())));
    VEHICLE_LT.store(lt.to_bits(), Ordering::Relaxed);
    VEHICLE_RT.store(rt.to_bits(), Ordering::Relaxed);
    if log_wanted() {
        let now = now_ms();
        if now >= LOGGED.load(Ordering::Relaxed) + 1000 {
            LOGGED.store(now, Ordering::Relaxed);
            tracing::info!(
                in_vehicle = sample.valid,
                speed = sample.speed,
                air = sample.airborne,
                health = sample.engine_health,
                throttle = sample.throttle,
                brake = sample.brake,
                local = ?sample.local,
                vehicle = ?(lt, rt),
                title = ?(load(&TITLE_LT), load(&TITLE_RT)),
                "impulse triggers: readings"
            );
        }
    }
}

/// Brake and gas: the left and right trigger pulls of XInput slot 0.
#[cfg(windows)]
fn pad_triggers() -> (f32, f32) {
    use windows_sys::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};
    let mut state: XINPUT_STATE = unsafe { std::mem::zeroed() };
    // SAFETY: a plain out struct.
    if unsafe { XInputGetState(0, &mut state) } != 0 {
        return (0.0, 0.0);
    }
    (
        f32::from(state.Gamepad.bLeftTrigger) / 255.0,
        f32::from(state.Gamepad.bRightTrigger) / 255.0,
    )
}

#[cfg(not(windows))]
fn pad_triggers() -> (f32, f32) {
    (0.0, 0.0)
}

/// One Xbox pad connected: one XInput slot taken and one Windows.Gaming.Input
/// gamepad (the same pad, then).
#[cfg(windows)]
fn find_pad() -> Option<windows::Gaming::Input::Gamepad> {
    use windows_sys::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};
    let slots = (0..4u32)
        .filter(|&s| {
            let mut state: XINPUT_STATE = unsafe { std::mem::zeroed() };
            // SAFETY: a plain out struct.
            unsafe { XInputGetState(s, &mut state) == 0 }
        })
        .collect::<Vec<_>>();
    if slots != [0] {
        return None;
    }
    let pads = windows::Gaming::Input::Gamepad::Gamepads().ok()?;
    if pads.Size().ok()? != 1 {
        return None;
    }
    pads.GetAt(0).ok()
}

#[cfg(windows)]
fn output_loop() {
    use windows::Gaming::Input::GamepadVibration;
    let mut pad: Option<windows::Gaming::Input::Gamepad> = None;
    let mut looked = Instant::now().checked_sub(LOOK_FOR_PAD).unwrap_or_else(Instant::now);
    let mut said_none = false;
    let off = GamepadVibration { LeftMotor: 0.0, RightMotor: 0.0, LeftTrigger: 0.0, RightTrigger: 0.0 };
    loop {
        std::thread::sleep(OUTPUT);
        if looked.elapsed() >= LOOK_FOR_PAD {
            looked = Instant::now();
            let found = find_pad();
            match (&pad, &found) {
                (None, Some(_)) => {
                    tracing::info!("impulse triggers: an Xbox pad's trigger motors are driven (Windows.Gaming.Input)");
                    said_none = false;
                }
                (Some(old), None) => {
                    let _ = old.SetVibration(off);
                    tracing::info!("impulse triggers: no single Xbox pad any more; grips back on XInput");
                }
                _ => {}
            }
            if found.is_none() && pad.is_none() && !said_none && crate::modules::gameinput::xinput_pad_present() {
                said_none = true;
                tracing::info!(
                    "impulse triggers: waiting for exactly one Xbox pad (more than one, or none that Windows.Gaming.Input lists)"
                );
            }
            pad = found;
            DRIVING.store(pad.is_some(), Ordering::Release);
        }
        let Some(p) = &pad else { continue };
        let (low, high, lt, rt) = if test_mode() {
            test_levels(now_ms())
        } else {
            let grip = GRIP.load(Ordering::Relaxed);
            (
                f32::from((grip >> 16) as u16) / 65535.0,
                f32::from(grip as u16) / 65535.0,
                load(&VEHICLE_LT).max(load(&TITLE_LT)),
                load(&VEHICLE_RT).max(load(&TITLE_RT)),
            )
        };
        let _ = p.SetVibration(GamepadVibration {
            LeftMotor: f64::from(low.clamp(0.0, 1.0)),
            RightMotor: f64::from(high.clamp(0.0, 1.0)),
            LeftTrigger: f64::from(lt.clamp(0.0, 1.0)),
            RightTrigger: f64::from(rt.clamp(0.0, 1.0)),
        });
    }
}

#[cfg(not(windows))]
fn output_loop() {}

/// Stops the pad's four motors (on exit).
pub fn stop() {
    if DRIVING.swap(false, Ordering::AcqRel) {
        stop_pad();
    }
}

#[cfg(windows)]
fn stop_pad() {
    use windows::Gaming::Input::GamepadVibration;
    if let Some(p) = find_pad() {
        let _ = p.SetVibration(GamepadVibration { LeftMotor: 0.0, RightMotor: 0.0, LeftTrigger: 0.0, RightTrigger: 0.0 });
    }
}

#[cfg(not(windows))]
fn stop_pad() {}

/// `LARP_IMPULSE_TEST=1`: grips low/high and triggers left/right over a
/// 12 s cycle.
fn test_levels(now: u64) -> (f32, f32, f32, f32) {
    match now % 12_000 {
        0..2_000 => (0.0, 0.0, 1.0, 0.0),
        2_000..4_000 => (0.0, 0.0, 0.0, 1.0),
        4_000..6_000 => (0.0, 0.0, 1.0, 1.0),
        6_000..8_000 => (0.5, 0.5, 0.0, 0.0),
        8_000..10_000 => (1.0, 1.0, 1.0, 1.0),
        _ => (0.0, 0.0, 0.0, 0.0),
    }
}

/// One reading of the player's vehicle.
#[derive(Clone, Copy, Debug, Default)]
struct Sample {
    /// The player is in a vehicle.
    valid: bool,
    airborne: bool,
    /// m/s.
    speed: f32,
    /// Speed in the vehicle's frame: right, forward, up (m/s).
    local: [f32; 3],
    /// 0 to 1.
    engine_health: f32,
    throttle: f32,
    brake: f32,
    now_ms: u64,
}

/// The feedback's tuning (the defaults of the model this is ported from).
#[derive(Clone, Copy, Debug)]
struct Config {
    gain: f32,
    brake_gain: f32,
    abs_freq_hz: f32,
    abs_min_brake: f32,
    abs_gain: f32,
    abs_min_decel: f32,
    abs_min_slip_deg: f32,
    launch_min_throttle: f32,
    launch_gain: f32,
    launch_min_speed: f32,
    launch_max_speed: f32,
    drift_min_angle: f32,
    drift_gain: f32,
    drift_min_speed: f32,
    shift_gain: f32,
    damage_gain: f32,
    impact_gain: f32,
    landing_gain: f32,
    motor_floor: f32,
    max_trigger: f32,
}

impl Config {
    fn with_gain(gain: f32) -> Self {
        Self {
            gain,
            brake_gain: 0.14,
            abs_freq_hz: 15.0,
            abs_min_brake: 0.55,
            abs_gain: 0.25,
            abs_min_decel: 3.0,
            abs_min_slip_deg: 6.0,
            launch_min_throttle: 0.75,
            launch_gain: 0.45,
            launch_min_speed: 1.0,
            launch_max_speed: 22.0,
            drift_min_angle: 8.0,
            drift_gain: 0.55,
            drift_min_speed: 4.0,
            shift_gain: 0.28,
            damage_gain: 0.22,
            impact_gain: 0.60,
            landing_gain: 0.55,
            motor_floor: 0.08,
            max_trigger: 1.0,
        }
    }
}

/// A pulse that fades linearly from `strength` to 0 over `[start, end)`.
#[derive(Clone, Copy, Debug, Default)]
struct Pulse {
    start: u64,
    end: u64,
    strength: f32,
}

impl Pulse {
    fn at(&self, now: u64) -> f32 {
        if self.end <= self.start || now >= self.end {
            return 0.0;
        }
        let t = (now.saturating_sub(self.start)) as f32 / (self.end - self.start) as f32;
        self.strength * (1.0 - t.clamp(0.0, 1.0))
    }

    fn start(now: u64, ms: u64, strength: f32) -> Self {
        Self { start: now, end: now + ms, strength }
    }
}

/// The vehicle feedback model: trigger levels from successive readings.
#[derive(Clone, Copy, Debug, Default)]
struct Engine {
    have_prev: bool,
    prev_ms: u64,
    prev_speed: f32,
    prev_forward: f32,
    prev_vertical: f32,
    a_long: f32,
    was_air: bool,
    prev_gear: u32,
    abs_phase: f32,
    damage_phase: f32,
    shift: Pulse,
    impact: Pulse,
    landing: Pulse,
}

/// A gear guessed from the speed (m/s), for upshift pulses.
fn gear_for_speed(speed: f32) -> u32 {
    match speed {
        s if s < 5.0 => 1,
        s if s < 12.0 => 2,
        s if s < 22.0 => 3,
        s if s < 35.0 => 4,
        _ => 5,
    }
}

const TAU: f32 = std::f32::consts::TAU;

impl Engine {
    fn reset(&mut self) {
        *self = Self::default();
    }

    /// The left and right trigger levels for this reading.
    fn update(&mut self, s: &Sample, c: &Config) -> (f32, f32) {
        if !s.valid {
            self.reset();
            return (0.0, 0.0);
        }
        let [lateral, forward, vertical] = s.local;
        if !self.have_prev {
            *self = Self {
                have_prev: true,
                prev_ms: s.now_ms,
                prev_speed: s.speed,
                prev_forward: forward,
                prev_vertical: vertical,
                was_air: s.airborne,
                prev_gear: gear_for_speed(s.speed),
                ..Self::default()
            };
            return (0.0, 0.0);
        }
        let mut dt = s.now_ms.saturating_sub(self.prev_ms) as f32 / 1000.0;
        if dt <= 0.0001 || dt > 0.15 {
            dt = 1.0 / 60.0;
        }
        self.prev_ms = s.now_ms;

        let speed = s.speed.max(0.0);
        let slip = lateral.abs().atan2(forward.abs().max(2.5)).to_degrees();
        let raw_long = (forward - self.prev_forward) / dt;
        self.a_long += (raw_long.clamp(-60.0, 60.0) - self.a_long) * 0.25;

        let drop = self.prev_speed - speed;
        if !s.airborne && drop > 5.0 {
            self.impact = Pulse::start(s.now_ms, 250, c.impact_gain * (drop / 20.0).clamp(0.3, 1.0));
        }
        if self.was_air && !s.airborne {
            self.landing = Pulse::start(
                s.now_ms,
                180,
                c.landing_gain * (self.prev_vertical.abs() / 15.0).clamp(0.2, 1.0),
            );
        }
        let gear = gear_for_speed(speed);
        if gear > self.prev_gear && s.throttle > 0.25 {
            self.shift = Pulse::start(s.now_ms, 120, c.shift_gain * s.throttle);
        }
        self.prev_gear = gear;

        let throttle = s.throttle.clamp(0.0, 1.0);
        let brake = s.brake.clamp(0.0, 1.0);

        // Left: a light hum while braking, and ABS pulses.
        let mut lt = 0.0f32;
        if !s.airborne && brake > 0.18 && speed > 3.0 {
            lt = c.brake_gain * brake;
        }
        let abs = !s.airborne
            && brake > c.abs_min_brake
            && speed > 3.0
            && (self.a_long < -c.abs_min_decel || slip > c.abs_min_slip_deg);
        if abs {
            self.abs_phase += TAU * c.abs_freq_hz.max(1.0) * dt;
            if self.abs_phase > TAU {
                self.abs_phase -= TAU;
            }
            lt = lt.max(c.abs_gain * brake * (0.5 + 0.5 * self.abs_phase.sin()));
        }

        // Right: launch slip, drift, upshifts and engine damage.
        let mut rt = 0.0f32;
        if !s.airborne
            && throttle > c.launch_min_throttle
            && speed >= c.launch_min_speed
            && speed < c.launch_max_speed
            && self.a_long > 1.0
        {
            rt = rt.max(c.launch_gain * throttle * ((self.a_long - 1.0) / 5.0).clamp(0.0, 1.0));
        }
        if !s.airborne && speed > c.drift_min_speed && slip > c.drift_min_angle {
            let angle = ((slip - c.drift_min_angle) / (35.0 - c.drift_min_angle).max(1.0)).clamp(0.0, 1.0);
            rt = rt.max(c.drift_gain * angle * (speed / 15.0).clamp(0.0, 1.0));
        }
        if s.engine_health < 0.4 && throttle > 0.1 {
            self.damage_phase += TAU * 9.0 * dt;
            if self.damage_phase > TAU {
                self.damage_phase -= TAU;
            }
            rt = rt.max(
                c.damage_gain * ((0.4 - s.engine_health) / 0.4) * throttle * (0.5 + 0.5 * self.damage_phase.sin()),
            );
        }
        rt = rt.max(self.shift.at(s.now_ms));
        let both = self.impact.at(s.now_ms).max(self.landing.at(s.now_ms));
        lt = lt.max(both);
        rt = rt.max(both);

        self.prev_speed = speed;
        self.prev_forward = forward;
        self.prev_vertical = vertical;
        self.was_air = s.airborne;
        (shape(lt, c), shape(rt, c))
    }
}

/// Gain, a cut-off below 0.02, a floor the motors can be felt at, and the cap.
fn shape(v: f32, c: &Config) -> f32 {
    if v.is_nan() || v <= 0.0 || c.gain <= 0.0 {
        return 0.0;
    }
    let v = v * c.gain;
    if v < 0.02 {
        return 0.0;
    }
    v.max(c.motor_floor).clamp(0.0, c.max_trigger)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn car(ms: u64, speed: f32, forward: f32, lateral: f32, throttle: f32, brake: f32) -> Sample {
        Sample {
            valid: true,
            airborne: false,
            speed,
            local: [lateral, forward, 0.0],
            engine_health: 1.0,
            throttle,
            brake,
            now_ms: ms,
        }
    }

    fn run(samples: &[Sample]) -> Vec<(f32, f32)> {
        let mut e = Engine::default();
        let c = Config::with_gain(1.0);
        samples.iter().map(|s| e.update(s, &c)).collect()
    }

    #[test]
    fn on_foot_and_the_first_reading_are_silent() {
        assert_eq!(run(&[Sample::default()]), [(0.0, 0.0)]);
        assert_eq!(run(&[car(0, 20.0, 20.0, 0.0, 1.0, 0.0)]), [(0.0, 0.0)]);
    }

    #[test]
    fn steady_cruise_is_silent() {
        let s: Vec<_> = (0..60).map(|i| car(i * 16, 20.0, 20.0, 0.0, 0.3, 0.0)).collect();
        assert!(run(&s).iter().all(|&m| m == (0.0, 0.0)));
    }

    #[test]
    fn light_braking_hums_the_left_trigger_only() {
        let s: Vec<_> = (0..10).map(|i| car(i * 16, 20.0, 20.0, 0.0, 0.0, 0.4)).collect();
        let last = *run(&s).last().unwrap();
        // 0.14 x 0.4 is below the floor the motor is felt at, so the floor.
        assert_eq!(last, (0.08, 0.0));
    }

    #[test]
    fn hard_braking_that_slows_the_car_pulses() {
        // 1 m/s lost per 16 ms reading: about 60 m/s² of deceleration.
        let s: Vec<_> =
            (0..40).map(|i| car(i * 16, 30.0 - i as f32, 30.0 - i as f32, 0.0, 0.0, 1.0)).collect();
        let left: Vec<f32> = run(&s).iter().skip(5).map(|m| m.0).collect();
        let (lo, hi) = left.iter().fold((f32::MAX, 0.0f32), |(a, b), &v| (a.min(v), b.max(v)));
        assert!(hi > 0.2 && hi - lo > 0.05, "ABS should pulse: {left:?}");
    }

    #[test]
    fn a_drift_rumbles_the_right_trigger() {
        let s: Vec<_> = (0..10).map(|i| car(i * 16, 15.0, 10.0, 8.0, 0.5, 0.0)).collect();
        let last = *run(&s).last().unwrap();
        assert!(last.1 > 0.2, "{last:?}");
        assert_eq!(last.0, 0.0);
    }

    #[test]
    fn an_impact_pulses_both_and_fades() {
        let mut s: Vec<_> = (0..5).map(|i| car(i * 16, 25.0, 25.0, 0.0, 0.0, 0.0)).collect();
        s.push(car(80, 5.0, 5.0, 0.0, 0.0, 0.0));
        s.push(car(400, 5.0, 5.0, 0.0, 0.0, 0.0));
        let out = run(&s);
        let hit = out[5];
        assert!(hit.0 > 0.5 && hit.1 > 0.5, "{hit:?}");
        assert_eq!(out[6], (0.0, 0.0), "faded after 250 ms");
    }

    #[test]
    fn gain_zero_silences_and_weak_levels_are_cut() {
        let c = Config { gain: 0.0, ..Config::with_gain(1.0) };
        assert_eq!(shape(0.5, &c), 0.0);
        let c = Config::with_gain(1.0);
        assert_eq!(shape(0.01, &c), 0.0);
        assert_eq!(shape(0.03, &c), 0.08, "raised to the floor");
        assert_eq!(shape(2.0, &c), 1.0);
    }

    #[test]
    fn the_test_cycle_covers_every_motor() {
        assert_eq!(test_levels(0), (0.0, 0.0, 1.0, 0.0));
        assert_eq!(test_levels(2_500), (0.0, 0.0, 0.0, 1.0));
        assert_eq!(test_levels(9_000), (1.0, 1.0, 1.0, 1.0));
        assert_eq!(test_levels(11_000), (0.0, 0.0, 0.0, 0.0));
    }
}
