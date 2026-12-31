//! Native DualSense audio transport. USB keeps the existing four-channel Pulse sink.
//! Bluetooth uses Sony 0x36 (Opus + actuators) and 0x32 (actuators only).
//! Packet fields and timing follow the GE-Proton11-17 controller audio bridge.

use std::ffi::c_void;
use std::fs::File;
use std::io::{self, Read};
use std::ptr::NonNull;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{Found, Kind, Library};
use crate::input::pad::{Connection, OutputShared, Plugged, connection, open_audio, write_report};
use crate::input::report::crc32;

pub const BLOCK: usize = 512;
pub const PERIOD: Duration = Duration::from_nanos(10_666_667);
type Encode = unsafe extern "C" fn(*mut c_void, *const f32, i32, *mut u8, i32) -> i32;
type Destroy = unsafe extern "C" fn(*mut c_void);
type Create = unsafe extern "C" fn(i32, i32, i32, *mut i32) -> *mut c_void;
type Control = unsafe extern "C" fn(*mut c_void, i32, ...) -> i32;

/// Makes the voice part of a Bluetooth packet.
struct Opus {
    _lib: Library,
    state: NonNull<c_void>,
    ctl: Control,
    encode: Encode,
    destroy: Destroy,
}

pub enum OpusStatus {
    Ready,
    LibraryUnavailable,
    EncoderFailed,
}

/// Probe the same encoder as playback. Installing a package only helps if the library cannot load.
pub fn opus_status() -> OpusStatus {
    let Ok(lib) = Opus::library() else {
        return OpusStatus::LibraryUnavailable;
    };
    match Opus::create(lib) {
        Ok(_) => OpusStatus::Ready,
        Err(_) => OpusStatus::EncoderFailed,
    }
}

impl Opus {
    fn library() -> io::Result<Library> {
        Library::open(c"libopus.so.0")
    }

    fn open() -> io::Result<Self> {
        Self::create(Self::library()?)
    }

    fn create(lib: Library) -> io::Result<Self> {
        // SAFETY: libopus.so.0 public C ABI. Symbols stay loaded until destroy returns.
        unsafe {
            let create = std::mem::transmute::<*mut c_void, Create>(
                lib.symbol(b"opus_encoder_create\0")?.as_ptr(),
            );
            let ctl = std::mem::transmute::<*mut c_void, Control>(
                lib.symbol(b"opus_encoder_ctl\0")?.as_ptr(),
            );
            let encode = std::mem::transmute::<*mut c_void, Encode>(
                lib.symbol(b"opus_encode_float\0")?.as_ptr(),
            );
            let destroy = std::mem::transmute::<*mut c_void, Destroy>(
                lib.symbol(b"opus_encoder_destroy\0")?.as_ptr(),
            );
            let mut err = 0;
            const APPLICATION_RESTRICTED_LOWDELAY: i32 = 2051;
            let state = NonNull::new(create(48000, 2, APPLICATION_RESTRICTED_LOWDELAY, &mut err))
                .ok_or_else(|| io::Error::other("Opus initialization failed"))?;
            let opus = Self {
                _lib: lib,
                state,
                ctl,
                encode,
                destroy,
            };
            // Restricted low delay, fixed size, 160 kbit/s = 200 bytes per 10 ms.
            const SET_VBR: i32 = 4006;
            const SET_BITRATE: i32 = 4002;
            if err != 0
                || ctl(state.as_ptr(), SET_VBR, 0_i32) != 0
                || ctl(state.as_ptr(), SET_BITRATE, 160000_i32) != 0
            {
                return Err(io::Error::other("Opus audio mode unavailable"));
            }
            Ok(opus)
        }
    }

    /// Whether packets are predicted from the ones before them. An encoder that does not know this
    /// setting plays on without it.
    fn predict(&mut self, on: bool) {
        const SET_PREDICTION_DISABLED: i32 = 4042;
        // SAFETY: OPUS_SET_PREDICTION_DISABLED takes one int.
        unsafe { (self.ctl)(self.state.as_ptr(), SET_PREDICTION_DISABLED, i32::from(!on)) };
    }

    /// Forgets the voices it still holds back.
    fn reset(&mut self) -> io::Result<()> {
        const RESET_STATE: i32 = 4028;
        // SAFETY: OPUS_RESET_STATE takes no additional arguments.
        if unsafe { (self.ctl)(self.state.as_ptr(), RESET_STATE) } != 0 {
            return Err(io::Error::other("could not reset the speaker encoder"));
        }
        // The pad's decoder is not reset with it and predicts from the voice before. So the next
        // packet must not be predicted at all, or a new voice could start too loud or too quiet.
        self.predict(false);
        Ok(())
    }

    /// Fills all of `dest`. An error ends the session.
    fn packet(&mut self, pcm: &[[f32; 4]; BLOCK], dest: &mut [u8]) -> io::Result<()> {
        let stereo = resample(pcm);
        // SAFETY: 480 stereo samples, 48 kHz, output limited to the exact packet slice.
        let len = unsafe {
            (self.encode)(
                self.state.as_ptr(),
                stereo.as_ptr(),
                480,
                dest.as_mut_ptr(),
                dest.len() as i32,
            )
        };
        if len != 200 {
            return Err(io::Error::other("short DualSense Opus packet"));
        }
        self.predict(true);
        Ok(())
    }
}

impl Drop for Opus {
    fn drop(&mut self) {
        // SAFETY: unique live encoder created above, dropped before its library.
        unsafe { (self.destroy)(self.state.as_ptr()) }
    }
}

/// The controller is sent one packet per 512 title frames, and a packet holds one 10 ms Opus frame
/// of 480. So 512 frames become 480, in steps of 16/15 that run on across packets. Its playback
/// clock is not measured here.
fn resample(pcm: &[[f32; 4]; BLOCK]) -> [f32; 960] {
    let mut stereo = [0f32; 960];
    for (frame, pair) in stereo.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let at = frame * BLOCK;
        let i = at / 480;
        let fraction = (at % 480) as f32 / 480.0;
        for c in 0..2 {
            pair[c] = pcm[i][c] * (1. - fraction) + pcm[(i + 1).min(BLOCK - 1)][c] * fraction;
        }
    }
    stereo
}

struct Radio {
    opus: Opus,
    counter: u8,
    /// Speaker packets still to send: a voice block and the silence that drains the encoder after
    /// it.
    tail: u8,
    /// Actuator blocks still to send: the last one that moves and four silent ones to stop on.
    settle: u8,
    blocked: Option<Instant>,
    speaker_ready: bool,
}

impl Radio {
    fn new(opus: Opus) -> Self {
        Self {
            opus,
            counter: 0,
            tail: 0,
            settle: 0,
            blocked: None,
            speaker_ready: false,
        }
    }

    fn route(&mut self, enabled: bool) -> io::Result<()> {
        // The next paced packet shows whether the pad takes voices, and has none in it yet. On mute
        // stop emitting the speaker payload. No route gets the encoder tail of the one before.
        self.speaker_ready = false;
        self.tail = u8::from(enabled);
        self.opus.reset()
    }

    // Keep an established stream through a busy packet. Never publish a new route
    // before its probe succeeds. Retry with fresh samples on the next audio tick.
    fn transmit(
        &mut self,
        pcm: &[[f32; 4]; BLOCK],
        speaker: bool,
        write: impl FnOnce(&mut [u8]) -> io::Result<()>,
    ) -> io::Result<usize> {
        let now = Instant::now();
        let mut out = [0; 398];
        let size = self.pack(pcm, speaker, &mut out)?;
        if size == 0 {
            self.blocked = None;
            return Ok(0);
        }
        match write(&mut out[..size]) {
            Ok(()) => {
                self.blocked = None;
                // Only what was sent is used up. A busy tick leaves a voice's tail and the
                // final stop of the actuators to the next one, each in its own packet type.
                if size == 398 {
                    self.tail -= 1;
                    self.speaker_ready = true;
                }
                self.settle = self.settle.saturating_sub(1);
                self.counter = self.counter.wrapping_add(1);
                Ok(size)
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                if now.duration_since(*self.blocked.get_or_insert(now))
                    >= Duration::from_millis(250)
                {
                    return Err(err);
                }
                // The pad never got what the encoder has taken in here, so the next packet must not
                // build on it. If the route is on, only the encoder starts anew. If it has yet to
                // start, all of it does.
                if size == 398 {
                    if self.speaker_ready {
                        self.opus.reset()?;
                    } else {
                        self.route(true)?;
                    }
                }
                Ok(0)
            }
            Err(err) => Err(err),
        }
    }

    fn pack(
        &mut self,
        pcm: &[[f32; 4]; BLOCK],
        speaker: bool,
        out: &mut [u8; 398],
    ) -> io::Result<usize> {
        let mut actuators = [0u8; 64];
        for (bin, samples) in pcm.as_chunks::<16>().0.iter().enumerate() {
            for c in 0..2 {
                let sum: f32 = samples.iter().map(|p| p[2 + c]).sum();
                actuators[2 * bin + c] = (sum * 8.).clamp(-128., 127.) as i8 as u8;
            }
        }
        if !speaker {
            self.tail = 0;
        } else if pcm.iter().any(|p| p[0] != 0. || p[1] != 0.) {
            self.tail = 16;
        }
        if actuators.iter().any(|&v| v != 0) {
            self.settle = 5;
        }
        if self.tail > 0 {
            out[..13].copy_from_slice(&[
                0x36,
                0,
                0x91,
                7,
                0xfe,
                64,
                64,
                64,
                64,
                64,
                self.counter,
                0x90,
                63,
            ]);
            // Only write audio state. The title still owns triggers and light bar.
            let state = &mut out[13..76];
            state[0] = 0xa0;
            state[1] = 0x80;
            state[5] = 100;
            state[7] = 0x39;
            state[37] = 1;
            out[76..78].copy_from_slice(&[0x92, 64]);
            out[78..142].copy_from_slice(&actuators);
            out[142..144].copy_from_slice(&[0x93, 200]);
            self.opus.packet(pcm, &mut out[144..344])?;
            Ok(398)
        } else if self.settle > 0 {
            out[..10].copy_from_slice(&[0x32, 0, 0x91, 4, 0x66, 48, 48, self.counter, 0x92, 64]);
            out[10..74].copy_from_slice(&actuators);
            Ok(142)
        } else {
            Ok(0)
        }
    }
}

fn jack(report: &[u8], usb: bool) -> Option<bool> {
    match (usb, report) {
        (true, [1, ..]) if report.len() >= 55 => Some(report[54] & 1 != 0),
        (false, [0x31, tag, ..])
            if tag & 15 == 1
                && report.len() == 78
                && crc32(&[&[0xa1], &report[..74]]).to_le_bytes() == report[74..] =>
        {
            Some(report[55] & 1 != 0)
        }
        _ => None,
    }
}

/// The open HID node of a pad and what its reports last said.
/// Reads are independent of evdev, including the touchpad. No grab or system mixer changes.
struct Node {
    // Before the node: once that closes, its place can go to another pad.
    shared: Arc<OutputShared>,
    file: File,
    connection: Connection,
    opened: Instant,
    last: Option<Instant>,
    headphones: bool,
    /// A wired pad took the report that puts it on its speaker.
    on_speaker: bool,
}

impl Node {
    fn open(pad: &Found, plugged: &Plugged, now: Instant) -> io::Result<Self> {
        let (shared, file) = open_audio(pad)?;
        // The name can have gone to another pad like it since the scan.
        if !plugged.still() {
            return Err(io::Error::other(
                "the controller's event node is missing or changed",
            ));
        }
        Ok(Self {
            shared,
            connection: connection(&file)?,
            file,
            opened: now,
            last: None,
            headphones: true,
            on_speaker: false,
        })
    }

    /// Whether the speaker may play: this descriptor's reports are fresh and say no headset is
    /// plugged in.
    fn permit(&mut self, usb: bool, now: Instant) -> io::Result<bool> {
        self.drain_jack(usb, now)?;
        match self.last {
            None if now.duration_since(self.opened) >= Duration::from_millis(500) => Err(
                io::Error::new(io::ErrorKind::TimedOut, "no initial controller report"),
            ),
            Some(last) if now.duration_since(last) > Duration::from_millis(250) => {
                Err(io::Error::other("controller reports stalled"))
            }
            last => Ok(last.is_some() && !self.headphones),
        }
    }

    fn drain_jack(&mut self, usb: bool, now: Instant) -> io::Result<()> {
        let mut input = [0u8; 128];
        for _ in 0..128 {
            match self.file.read(&mut input) {
                Ok(0) => return Err(io::Error::other("controller disconnected")),
                Ok(n) => {
                    if let Some(plugged) = jack(&input[..n], usb) {
                        self.last = Some(now);
                        self.headphones = plugged;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

/// The HID side of a pad's audio. Over Bluetooth it carries all of it, and losing the node ends the
/// session. A wired pad plays through its sound card, and its actuators need nothing from here: HID
/// only tells when voices may use the speaker, so while it fails they stay on the main output and
/// it is tried again.
pub struct Link {
    pad: Found,
    plugged: Plugged,
    node: Option<Node>,
    radio: Option<Radio>,
    enabled: bool,
    /// The wired connection that may still play on its speaker, as it was told here. The pad keeps
    /// that while its node is lost, and one that is plugged in anew starts on its headset jack.
    speaker_on: Option<Connection>,
    /// When a wired pad's node is opened again, and why it was lost.
    retry: Instant,
    lost: String,
}

impl Link {
    pub fn open(pad: &Found, plugged: &Plugged) -> io::Result<Self> {
        let radio = if pad.is_usb() {
            None
        } else {
            Some(Radio::new(Opus::open()?))
        };
        let now = Instant::now();
        let mut link = Self {
            pad: pad.clone(),
            plugged: plugged.clone(),
            node: None,
            radio,
            enabled: false,
            speaker_on: None,
            retry: now,
            lost: String::new(),
        };
        if link.radio.is_some() {
            // No audio until the current descriptor produces a fresh report.
            let mut node = Node::open(pad, plugged, now)?;
            node.permit(false, now)?;
            while node.last.is_none() {
                std::thread::sleep(Duration::from_millis(3));
                node.permit(false, Instant::now())?;
            }
            link.node = Some(node);
        }
        Ok(link)
    }

    pub fn permit(&mut self) -> io::Result<bool> {
        let now = Instant::now();
        let usb = self.radio.is_none();
        if self.node.is_none() {
            if now < self.retry {
                return Ok(false);
            }
            match Node::open(&self.pad, &self.plugged, now) {
                Ok(node) => self.node = Some(node),
                Err(error) => return self.lose(error, now),
            }
        }
        match self.node.as_mut().map(|node| node.permit(usb, now)) {
            Some(Err(error)) => self.lose(error, now),
            Some(Ok(true)) => {
                self.lost.clear();
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// Lets go of a node that failed: for good over Bluetooth, until `retry` on a wired pad.
    fn lose(&mut self, error: io::Error, now: Instant) -> io::Result<bool> {
        if self.radio.is_some() {
            return Err(error);
        }
        self.node = None;
        self.enabled = false;
        self.retry = now + Duration::from_secs(2);
        let why = error.to_string();
        if self.lost != why {
            tracing::info!(%error, "DualSense: USB haptics only, no speaker access");
            self.lost = why;
        }
        Ok(false)
    }

    pub fn route(&mut self, on: bool) -> io::Result<()> {
        if let Some(radio) = &mut self.radio {
            if self.enabled != on {
                radio.route(on)?;
            }
        } else if let Err(error) = self.route_wired(on) {
            return self.lose(error, Instant::now()).map(drop);
        }
        self.enabled = on && self.node.is_some();
        Ok(())
    }

    /// Starts the voices of a Bluetooth pad anew while its route stays on. The encoder forgets the
    /// ones before, and the speaker is ready again once the pad took the next packet. The actuators
    /// go on.
    pub fn restart_voices(&mut self) -> io::Result<()> {
        match &mut self.radio {
            Some(radio) if self.enabled => radio.route(true),
            _ => Ok(()),
        }
    }

    /// Puts a wired pad on its speaker for voices, and back on its headset jack once a headset is
    /// plugged in. Current kernels do the same with the jack. So the speaker stays on when only the
    /// voices stop: turned off here, it would be silent for every other program until the pad is
    /// plugged in again.
    fn route_wired(&mut self, on: bool) -> io::Result<()> {
        let Some(node) = &mut self.node else {
            return Ok(());
        };
        let settled = if on {
            node.on_speaker
        } else {
            // Only a report read from this node says that a headset is there.
            let headset = node.last.is_some() && node.headphones;
            !headset || self.speaker_on != Some(node.connection)
        };
        if settled {
            return Ok(());
        }
        let mut out = [0; 64];
        out[0] = 2;
        out[1] = 0x80;
        if on {
            // Before the write: one that reports a failure may still have reached the pad.
            self.speaker_on = Some(node.connection);
            out[1] |= 0x20;
            out[2] = 0x80;
            out[6] = 100;
            out[8] = 0x30;
            out[38] = 2;
        }
        let size = if self.pad.kind == Kind::DualSenseEdge {
            64
        } else {
            48
        };
        retry_report(|| write_report(&node.file, &out[..size]))?;
        node.on_speaker = on;
        if !on {
            self.speaker_on = None;
        }
        Ok(())
    }

    pub fn send(&mut self, pcm: &[[f32; 4]; BLOCK]) -> io::Result<usize> {
        let (Some(radio), Some(node)) = (&mut self.radio, &self.node) else {
            return Err(io::Error::other("expected Bluetooth"));
        };
        radio.transmit(pcm, self.enabled, |out| {
            retry_report(|| node.shared.send_audio(&node.file, out))
        })
    }

    /// Whether nothing is left to send that brings the actuators to rest.
    pub fn settled(&self) -> bool {
        self.radio.as_ref().is_none_or(|radio| radio.settle == 0)
    }

    pub fn speaker_ready(&self) -> bool {
        self.enabled && self.radio.as_ref().is_none_or(|radio| radio.speaker_ready)
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.route(false);
    }
}

// Reuse the encoded packet on transient contention. Keep the retry budget below one
// audio period and let the existing disconnect path handle sustained backpressure.
fn retry_report(mut write: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    for _ in 0..2 {
        match write() {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(1))
            }
            result => return result,
        }
    }
    write()
}
