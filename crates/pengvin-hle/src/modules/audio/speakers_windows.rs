//! `[audio] speakers = "auto"` on Windows: the channel mask of the default output's mix format,
//! as the title would have been answered by `IAudioClient::GetMixFormat` there.

use std::ffi::c_void;
use std::ptr;

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

const CLSID_MMDEVICE_ENUMERATOR: Guid =
    Guid(0xBCDE_0395, 0xE52F, 0x467C, [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E]);
const IID_IMMDEVICE_ENUMERATOR: Guid =
    Guid(0xA956_64D2, 0x9614, 0x4F35, [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6]);
const IID_IAUDIO_CLIENT: Guid =
    Guid(0x1CB9_AD4C, 0xDBFA, 0x4C32, [0xB1, 0x78, 0xC2, 0xF5, 0x68, 0xA7, 0x03, 0xB2]);

const COINIT_MULTITHREADED: u32 = 0;
const CLSCTX_ALL: u32 = 23;
const E_RENDER: i32 = 0;
const E_CONSOLE: i32 = 0;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, co_init: u32) -> i32;
    fn CoUninitialize();
    fn CoCreateInstance(class: *const Guid, outer: *mut c_void, context: u32, id: *const Guid, out: *mut *mut c_void) -> i32;
    fn CoTaskMemFree(memory: *mut c_void);
}

/// A COM interface, released when it goes.
struct Com(*mut c_void);

impl Com {
    /// # Safety
    /// `T` is the signature of the method in `slot` of this interface.
    unsafe fn method<T: Copy>(&self, slot: usize) -> T {
        // SAFETY: an interface pointer points at its table of functions.
        unsafe {
            let table = *(self.0 as *const *const usize);
            std::mem::transmute_copy(&*table.add(slot))
        }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: slot 2 is IUnknown::Release.
        unsafe {
            let release: unsafe extern "system" fn(*mut c_void) -> u32 = self.method(2);
            release(self.0);
        }
    }
}

fn got(hr: i32, out: *mut c_void, what: &str) -> Result<Com, String> {
    if hr < 0 || out.is_null() {
        return Err(format!("{what} failed: {hr:#x}"));
    }
    Ok(Com(out))
}

/// The default output's channel mask and what to call it in the log.
pub(super) fn default_output() -> Result<(u32, String), String> {
    // SAFETY: COM for this thread, which the caller made for the question; balanced below.
    let initialized = unsafe { CoInitializeEx(ptr::null_mut(), COINIT_MULTITHREADED) } >= 0;
    let answer = mix_format_mask();
    if initialized {
        // SAFETY: every interface was released inside `mix_format_mask`.
        unsafe { CoUninitialize() };
    }
    answer.map(|mask| (mask, "of Windows".to_owned()))
}

fn mix_format_mask() -> Result<u32, String> {
    let mut out: *mut c_void = ptr::null_mut();
    // SAFETY: the documented classes and interfaces, out pointers to locals, and the method slots
    // of IMMDeviceEnumerator (4), IMMDevice (3) and IAudioClient (8).
    unsafe {
        let hr = CoCreateInstance(&CLSID_MMDEVICE_ENUMERATOR, ptr::null_mut(), CLSCTX_ALL, &IID_IMMDEVICE_ENUMERATOR, &mut out);
        let enumerator = got(hr, out, "the device enumerator")?;
        let default_endpoint: unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> i32 =
            enumerator.method(4);
        let mut out = ptr::null_mut();
        let hr = default_endpoint(enumerator.0, E_RENDER, E_CONSOLE, &mut out);
        let device = got(hr, out, "GetDefaultAudioEndpoint")?;
        let activate: unsafe extern "system" fn(*mut c_void, *const Guid, u32, *mut c_void, *mut *mut c_void) -> i32 =
            device.method(3);
        let mut out = ptr::null_mut();
        let hr = activate(device.0, &IID_IAUDIO_CLIENT, CLSCTX_ALL, ptr::null_mut(), &mut out);
        let client = got(hr, out, "Activate(IAudioClient)")?;
        let mix_format: unsafe extern "system" fn(*mut c_void, *mut *mut u8) -> i32 = client.method(8);
        let mut format: *mut u8 = ptr::null_mut();
        let hr = mix_format(client.0, &mut format);
        if hr < 0 || format.is_null() {
            return Err(format!("GetMixFormat failed: {hr:#x}"));
        }
        // WAVEFORMATEX is packed: the tag at 0, the channels at 2, its extension's size at 16;
        // the extensible form has the channel mask at 20.
        let word = |at: usize| format.add(at).cast::<u16>().read_unaligned();
        let (tag, channels, extra) = (word(0), word(2), word(16));
        let mask = if tag == WAVE_FORMAT_EXTENSIBLE && extra >= 22 {
            format.add(20).cast::<u32>().read_unaligned()
        } else {
            0
        };
        CoTaskMemFree(format.cast());
        Ok(match mask {
            0 if channels == 1 => super::SPEAKER_FRONT_CENTER,
            0 => super::STEREO,
            mask => mask,
        })
    }
}
