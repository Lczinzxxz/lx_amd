//! Native Windows event-driven WASAPI shared-mode audio sink.
//!
//! Uses direct COM vtables (`ole32.dll` + `avrt.dll`) with zero external crates:
//! - `CoInitializeEx(COINIT_MULTITHREADED)`
//! - `IMMDeviceEnumerator::GetDefaultAudioEndpoint(eRender, eConsole)`
//! - `IAudioClient::Initialize(AUDCLNT_SHAREMODE_SHARED, EVENTCALLBACK | AUTOCONVERTPCM | SRC_DEFAULT_QUALITY)`
//! - `IAudioRenderClient::GetBuffer` / `ReleaseBuffer`
//! - `AvSetMmThreadCharacteristicsW("Pro Audio")` MMCSS real-time thread boost.

#![cfg(windows)]
#![allow(non_snake_case, dead_code)]

use std::ffi::c_void;
use std::ptr;
use std::time::{Duration, Instant};

use pengvin_linux::winapi;

use super::sink::{AudioBackend, AudioSpec, SinkBackend, SinkError};

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const CLSID_MMDEVICE_ENUMERATOR: Guid = Guid {
    data1: 0xBCDE_0395,
    data2: 0xE52F,
    data3: 0x467C,
    data4: [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E],
};
const IID_IMMDEVICE_ENUMERATOR: Guid = Guid {
    data1: 0xA956_64D2,
    data2: 0x9614,
    data3: 0x4F35,
    data4: [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6],
};
const IID_IAUDIO_CLIENT: Guid = Guid {
    data1: 0x1CB9_AD4C,
    data2: 0xDBFA,
    data3: 0x4C32,
    data4: [0xB1, 0x78, 0xC2, 0xF5, 0x68, 0xA7, 0x03, 0xB2],
};
const IID_IAUDIO_RENDER_CLIENT: Guid = Guid {
    data1: 0xF294_ACFC,
    data2: 0x3146,
    data3: 0x4483,
    data4: [0xA7, 0xBF, 0xAD, 0xDC, 0xA7, 0xC2, 0x60, 0xE2],
};
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: Guid = Guid {
    data1: 0x0000_0003,
    data2: 0x0000,
    data3: 0x0010,
    data4: [0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71],
};

const COINIT_MULTITHREADED: u32 = 0x0;
const CLSCTX_ALL: u32 = 23;
const E_RENDER: i32 = 0;
const E_CONSOLE: i32 = 0;
const AUDCLNT_SHAREMODE_SHARED: i32 = 0;
const AUDCLNT_STREAMFLAGS_EVENTCALLBACK: u32 = 0x0004_0000;
const AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM: u32 = 0x8000_0000;
const AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY: u32 = 0x0800_0000;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const RPC_E_CHANGED_MODE: i32 = 0x8001_0106u32 as i32;

#[repr(C, packed)]
struct WaveFormatExtensible {
    w_format_tag: u16,
    n_channels: u16,
    n_samples_per_sec: u32,
    n_avg_bytes_per_sec: u32,
    n_block_align: u16,
    w_bits_per_sample: u16,
    cb_size: u16,
    w_valid_bits_per_sample: u16,
    dw_channel_mask: u32,
    sub_format: Guid,
}

/// How often the default output is looked at: a stream stays on the device it was opened on.
const DEFAULT_CHECK: Duration = Duration::from_secs(1);
/// A device that frees no room for this long is taken for lost.
const STALLED: Duration = Duration::from_secs(2);

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoTaskMemFree(memory: *mut c_void);
    fn CoInitializeEx(reserved: *mut c_void, co_init: u32) -> i32;
    fn CoCreateInstance(
        rclsid: *const Guid,
        p_unk_outer: *mut c_void,
        cls_context: u32,
        riid: *const Guid,
        ppv: *mut *mut c_void,
    ) -> i32;
}

unsafe extern "system" {
    fn CreateEventW(
        attrs: *mut c_void,
        manual_reset: i32,
        initial_state: i32,
        name: *const u16,
    ) -> *mut c_void;
    fn WaitForSingleObject(handle: *mut c_void, ms: u32) -> u32;
}

#[inline]
unsafe fn vtable_fn<T: Copy>(obj: *mut c_void, slot: usize) -> T {
    // SAFETY: COM interface pointer points to a vtable pointer at offset 0.
    let vtbl = unsafe { *(obj as *const *const usize) };
    let ptr = unsafe { *vtbl.add(slot) };
    unsafe { std::mem::transmute_copy(&ptr) }
}

unsafe fn com_release(obj: *mut c_void) {
    if !obj.is_null() {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 =
            unsafe { vtable_fn(obj, 2) };
        unsafe { release(obj) };
    }
}

/// A COM reference released unless [`Owned::take`]n.
struct Owned(*mut c_void);

impl Owned {
    fn take(mut self) -> *mut c_void {
        std::mem::replace(&mut self.0, ptr::null_mut())
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the one reference this holds, or null.
        unsafe { com_release(self.0) };
    }
}

pub(super) struct WasapiBackend {
    spec: AudioSpec,
    client: *mut c_void,
    render: *mut c_void,
    event: *mut c_void,
    buffer_frames: u32,
    started: bool,
    mmcss_handle: *mut c_void,
    enumerator: *mut c_void,
    device_id: Vec<u16>,
    checked: Instant,
}

/// The default render device, a reference the caller releases.
///
/// # Safety
/// `enumerator` is a live `IMMDeviceEnumerator`.
unsafe fn default_device(enumerator: *mut c_void) -> Result<*mut c_void, i32> {
    // IMMDeviceEnumerator::GetDefaultAudioEndpoint (slot 4)
    let get_default: unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> i32 =
        unsafe { vtable_fn(enumerator, 4) };
    let mut device: *mut c_void = ptr::null_mut();
    let hr = unsafe { get_default(enumerator, E_RENDER, E_CONSOLE, &mut device) };
    if hr < 0 || device.is_null() { Err(hr) } else { Ok(device) }
}

/// The device's endpoint ID string; empty if it gives none.
///
/// # Safety
/// `device` is a live `IMMDevice`.
unsafe fn id_of(device: *mut c_void) -> Vec<u16> {
    // IMMDevice::GetId (slot 5)
    let get_id: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> i32 = unsafe { vtable_fn(device, 5) };
    let mut text: *mut u16 = ptr::null_mut();
    if unsafe { get_id(device, &mut text) } < 0 || text.is_null() {
        return Vec::new();
    }
    let mut id = Vec::new();
    // SAFETY: a NUL-terminated string, freed here as its contract asks.
    unsafe {
        let mut at = text;
        while *at != 0 {
            id.push(*at);
            at = at.add(1);
        }
        CoTaskMemFree(text.cast());
    }
    id
}

// SAFETY: `WasapiBackend` is exclusively owned by the audio sink thread (`Send`).
unsafe impl Send for WasapiBackend {}

impl WasapiBackend {
    pub(super) fn open(spec: AudioSpec) -> Result<Self, SinkError> {
        spec.validate()?;
        // SAFETY: Initialize COM on this thread (ignore RPC_E_CHANGED_MODE if already STA).
        let hr = unsafe { CoInitializeEx(ptr::null_mut(), COINIT_MULTITHREADED) };
        if hr < 0 && hr != RPC_E_CHANGED_MODE {
            return Err(SinkError::OpenFailed(format!("CoInitializeEx failed: {hr:#x}")));
        }

        let mut enumerator: *mut c_void = ptr::null_mut();
        let hr = unsafe {
            CoCreateInstance(
                &CLSID_MMDEVICE_ENUMERATOR,
                ptr::null_mut(),
                CLSCTX_ALL,
                &IID_IMMDEVICE_ENUMERATOR,
                &mut enumerator,
            )
        };
        if hr < 0 || enumerator.is_null() {
            return Err(SinkError::BackendUnavailable("WASAPI IMMDeviceEnumerator"));
        }

        // SAFETY: the enumerator just made.
        let device = match unsafe { default_device(enumerator) } {
            Ok(device) => device,
            Err(hr) => {
                unsafe { com_release(enumerator) };
                return Err(SinkError::OpenFailed(format!(
                    "WASAPI GetDefaultAudioEndpoint failed: {hr:#x}"
                )));
            }
        };
        // SAFETY: the device just given.
        let device_id = unsafe { id_of(device) };
        // Owned from here on, so that every failure below releases it.
        let enumerator = Owned(enumerator);

        // IMMDevice::Activate (slot 3)
        let activate: unsafe extern "system" fn(
            *mut c_void,
            *const Guid,
            u32,
            *mut c_void,
            *mut *mut c_void,
        ) -> i32 = unsafe { vtable_fn(device, 3) };
        let mut client: *mut c_void = ptr::null_mut();
        let hr = unsafe {
            activate(device, &IID_IAUDIO_CLIENT, CLSCTX_ALL, ptr::null_mut(), &mut client)
        };
        unsafe { com_release(device) };
        if hr < 0 || client.is_null() {
            return Err(SinkError::OpenFailed(format!(
                "WASAPI Activate(IAudioClient) failed: {hr:#x}"
            )));
        }

        let block_align = spec.channels * 4;
        let fmt = WaveFormatExtensible {
            w_format_tag: WAVE_FORMAT_EXTENSIBLE,
            n_channels: spec.channels,
            n_samples_per_sec: spec.sample_rate,
            n_avg_bytes_per_sec: spec.sample_rate * u32::from(block_align),
            n_block_align: block_align,
            w_bits_per_sample: 32,
            cb_size: 22,
            w_valid_bits_per_sample: 32,
            dw_channel_mask: spec.channel_mask,
            sub_format: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
        };
        // Buffer duration in 100 ns units (minimum 20 ms for glitch-free shared mode).
        let req_ms = ((u64::from(spec.buffer_frames) * 1000) / u64::from(spec.sample_rate)).max(20);
        let hns_duration = (req_ms * 10_000) as i64;
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

        // IAudioClient::Initialize (slot 3)
        let initialize: unsafe extern "system" fn(
            *mut c_void,
            i32,
            u32,
            i64,
            i64,
            *const WaveFormatExtensible,
            *const Guid,
        ) -> i32 = unsafe { vtable_fn(client, 3) };
        let hr = unsafe {
            initialize(
                client,
                AUDCLNT_SHAREMODE_SHARED,
                flags,
                hns_duration,
                0,
                &fmt,
                ptr::null(),
            )
        };
        if hr < 0 {
            unsafe { com_release(client) };
            return Err(SinkError::OpenFailed(format!(
                "WASAPI IAudioClient::Initialize failed: {hr:#x}"
            )));
        }

        // IAudioClient::GetBufferSize (slot 4)
        let get_buf_size: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32 =
            unsafe { vtable_fn(client, 4) };
        let mut buffer_frames = 0u32;
        let hr = unsafe { get_buf_size(client, &mut buffer_frames) };
        if hr < 0 || buffer_frames == 0 {
            unsafe { com_release(client) };
            return Err(SinkError::OpenFailed(format!(
                "WASAPI GetBufferSize failed: {hr:#x}"
            )));
        }

        let event = unsafe { CreateEventW(ptr::null_mut(), 0, 0, ptr::null()) };
        if event.is_null() {
            unsafe { com_release(client) };
            return Err(SinkError::OpenFailed("CreateEventW failed".to_owned()));
        }
        // IAudioClient::SetEventHandle (slot 13)
        let set_event: unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32 =
            unsafe { vtable_fn(client, 13) };
        let hr = unsafe { set_event(client, event) };
        if hr < 0 {
            unsafe {
                winapi::CloseHandle(event);
                com_release(client);
            }
            return Err(SinkError::OpenFailed(format!(
                "WASAPI SetEventHandle failed: {hr:#x}"
            )));
        }

        // IAudioClient::GetService (slot 14)
        let get_service: unsafe extern "system" fn(
            *mut c_void,
            *const Guid,
            *mut *mut c_void,
        ) -> i32 = unsafe { vtable_fn(client, 14) };
        let mut render: *mut c_void = ptr::null_mut();
        let hr = unsafe { get_service(client, &IID_IAUDIO_RENDER_CLIENT, &mut render) };
        if hr < 0 || render.is_null() {
            unsafe {
                winapi::CloseHandle(event);
                com_release(client);
            }
            return Err(SinkError::OpenFailed(format!(
                "WASAPI GetService(IAudioRenderClient) failed: {hr:#x}"
            )));
        }

        Ok(Self {
            spec,
            client,
            render,
            event,
            buffer_frames,
            started: false,
            mmcss_handle: ptr::null_mut(),
            enumerator: enumerator.take(),
            device_id,
            checked: Instant::now(),
        })
    }

    fn ensure_started(&mut self) -> Result<(), String> {
        if self.started {
            return Ok(());
        }
        // The pump thread joins the multithreaded apartment too.
        // SAFETY: a failure (already in another apartment) changes nothing here.
        let _ = unsafe { CoInitializeEx(ptr::null_mut(), COINIT_MULTITHREADED) };
        // Here, on the pump thread: MMCSS ("Pro Audio") boosts the calling thread.
        if self.mmcss_handle.is_null() {
            self.mmcss_handle = boost_mmcss();
        }
        // IAudioClient::Start (slot 10)
        let start: unsafe extern "system" fn(*mut c_void) -> i32 =
            unsafe { vtable_fn(self.client, 10) };
        let hr = unsafe { start(self.client) };
        if hr < 0 {
            return Err(format!("WASAPI Start failed: {hr:#x}"));
        }
        self.started = true;
        Ok(())
    }

    /// An error once the default output is another device than this stream's, so that the sink
    /// opens the new one.
    fn follow_default(&mut self) -> Result<(), String> {
        if self.checked.elapsed() < DEFAULT_CHECK {
            return Ok(());
        }
        self.checked = Instant::now();
        // SAFETY: the enumerator held since `open`.
        let device = unsafe { default_device(self.enumerator) }
            .map_err(|hr| format!("no default output device: {hr:#x}"))?;
        // SAFETY: the device just given, released here.
        let id = unsafe { id_of(device) };
        unsafe { com_release(device) };
        if !id.is_empty() && id != self.device_id {
            return Err("the default output device changed".to_owned());
        }
        Ok(())
    }
}

struct AvrtFns {
    set_chars: unsafe extern "system" fn(*const u16, *mut u32) -> *mut c_void,
    revert_chars: unsafe extern "system" fn(*mut c_void) -> i32,
}

fn avrt_fns() -> Option<&'static AvrtFns> {
    static AVRT: std::sync::OnceLock<Option<AvrtFns>> = std::sync::OnceLock::new();
    AVRT.get_or_init(|| {
        let wide = winapi::to_wide("avrt.dll");
        // SAFETY: standard Windows MMCSS library; module stays loaded for process lifetime.
        let lib = unsafe { winapi::LoadLibraryW(wide.as_ptr()) };
        if lib.is_null() {
            return None;
        }
        let set_sym =
            unsafe { winapi::GetProcAddress(lib, c"AvSetMmThreadCharacteristicsW".as_ptr().cast()) };
        let revert_sym = unsafe {
            winapi::GetProcAddress(lib, c"AvRevertMmThreadCharacteristics".as_ptr().cast())
        };
        if set_sym.is_null() || revert_sym.is_null() {
            return None;
        }
        Some(AvrtFns {
            set_chars: unsafe { std::mem::transmute_copy(&set_sym) },
            revert_chars: unsafe { std::mem::transmute_copy(&revert_sym) },
        })
    })
    .as_ref()
}

fn boost_mmcss() -> *mut c_void {
    let Some(avrt) = avrt_fns() else {
        return ptr::null_mut();
    };
    let task = winapi::to_wide("Pro Audio");
    let mut idx = 0u32;
    // SAFETY: cached `AvSetMmThreadCharacteristicsW` entry point.
    unsafe { (avrt.set_chars)(task.as_ptr(), &mut idx) }
}

impl AudioBackend for WasapiBackend {
    fn kind(&self) -> SinkBackend {
        SinkBackend::Wasapi
    }

    fn write_period(&mut self, samples: &[f32], frames: usize) -> Result<(), String> {
        self.follow_default()?;
        self.ensure_started()?;
        let channels = usize::from(self.spec.channels);
        let get_padding: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32 =
            unsafe { vtable_fn(self.client, 6) };
        let get_buffer: unsafe extern "system" fn(*mut c_void, u32, *mut *mut u8) -> i32 =
            unsafe { vtable_fn(self.render, 3) };
        let release_buffer: unsafe extern "system" fn(*mut c_void, u32, u32) -> i32 =
            unsafe { vtable_fn(self.render, 4) };

        let mut written = 0usize;
        let mut moved = Instant::now();
        while written < frames {
            let mut padding = 0u32;
            let hr = unsafe { get_padding(self.client, &mut padding) };
            if hr < 0 {
                return Err(format!("WASAPI GetCurrentPadding failed: {hr:#x}"));
            }
            let avail = self.buffer_frames.saturating_sub(padding) as usize;
            if avail == 0 {
                // A removed device answers `AUDCLNT_E_DEVICE_INVALIDATED` above; one that only
                // stops taking data is given up too.
                if moved.elapsed() >= STALLED {
                    return Err("WASAPI device stopped taking data".to_owned());
                }
                // Event-driven sleep with a 100 ms safety timeout.
                unsafe { WaitForSingleObject(self.event, 100) };
                continue;
            }
            let take = avail.min(frames - written);
            let mut dst: *mut u8 = ptr::null_mut();
            let hr = unsafe { get_buffer(self.render, take as u32, &mut dst) };
            if hr < 0 || dst.is_null() {
                return Err(format!("WASAPI GetBuffer failed: {hr:#x}"));
            }
            let sample_count = take * channels;
            let src_start = written * channels;
            if src_start + sample_count <= samples.len() {
                // SAFETY: WASAPI buffer holds `take * channels` IEEE f32 samples.
                unsafe {
                    ptr::copy_nonoverlapping(
                        samples.as_ptr().add(src_start).cast::<u8>(),
                        dst,
                        sample_count * 4,
                    );
                }
            }
            let hr = unsafe { release_buffer(self.render, take as u32, 0) };
            if hr < 0 {
                return Err(format!("WASAPI ReleaseBuffer failed: {hr:#x}"));
            }
            written += take;
            moved = Instant::now();
        }
        Ok(())
    }

    fn flush(&mut self) {
        if self.started {
            // IAudioClient::Stop (slot 11) + Reset (slot 12)
            let stop: unsafe extern "system" fn(*mut c_void) -> i32 =
                unsafe { vtable_fn(self.client, 11) };
            let reset: unsafe extern "system" fn(*mut c_void) -> i32 =
                unsafe { vtable_fn(self.client, 12) };
            unsafe {
                let _ = stop(self.client);
                let _ = reset(self.client);
            }
            self.started = false;
        }
    }
}

impl Drop for WasapiBackend {
    fn drop(&mut self) {
        self.flush();
        if !self.mmcss_handle.is_null()
            && let Some(avrt) = avrt_fns()
        {
            // SAFETY: cached `AvRevertMmThreadCharacteristics` entry point.
            unsafe {
                let _ = (avrt.revert_chars)(self.mmcss_handle);
            }
        }
        unsafe {
            com_release(self.render);
            com_release(self.client);
            com_release(self.enumerator);
            if !self.event.is_null() {
                winapi::CloseHandle(self.event);
            }
        }
    }
}
