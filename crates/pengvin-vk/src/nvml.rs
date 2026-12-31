//! NVIDIA's sensor library (NVML): the card's load, clock, power draw and temperature where NVIDIA's kernel driver has
//! it. Other kernel drivers give them as files.

use std::ffi::{CString, c_int, c_uint, c_void};
use std::path::Path;
use std::sync::OnceLock;

use crate::d3d12x::accounts::Sensors;
use crate::vk::dlssg::{open, symbol};

type Device = *mut c_void;
type Read = unsafe extern "C" fn(Device, *mut c_uint) -> c_int;
type ReadOf = unsafe extern "C" fn(Device, c_uint, *mut c_uint) -> c_int;

/// `nvmlUtilization_t`.
#[repr(C)]
#[derive(Default)]
struct Load {
    card: c_uint,
    memory: c_uint,
}

struct Card {
    device: Device,
    load: unsafe extern "C" fn(Device, *mut Load) -> c_int,
    clock: ReadOf,
    power: Read,
    temperature: ReadOf,
}

// SAFETY: NVML may be called from any thread, and its device handles stay valid.
unsafe impl Send for Card {}
unsafe impl Sync for Card {}

/// NVIDIA's own library. The one opened first answers everyone who asks for it by name, so this comes before the
/// stand-in for the DLSS libraries.
pub(crate) fn library() -> Option<*mut c_void> {
    open(Path::new("libnvidia-ml.so.1")).ok()
}

fn card(pdev: &str) -> Option<Card> {
    let driver = std::fs::read_link(format!("/sys/bus/pci/devices/{pdev}/driver")).ok()?;
    if !driver.ends_with("nvidia") {
        return None;
    }
    let (library, address) = (library()?, CString::new(pdev).ok()?);
    // SAFETY: NVML's exports, with the C signatures of `nvml.h`.
    unsafe {
        let init: unsafe extern "C" fn() -> c_int = symbol(library, c"nvmlInit_v2").ok()?;
        let find: unsafe extern "C" fn(*const std::ffi::c_char, *mut Device) -> c_int =
            symbol(library, c"nvmlDeviceGetHandleByPciBusId_v2").ok()?;
        let mut card = Card {
            device: std::ptr::null_mut(),
            load: symbol(library, c"nvmlDeviceGetUtilizationRates").ok()?,
            clock: symbol(library, c"nvmlDeviceGetClockInfo").ok()?,
            power: symbol(library, c"nvmlDeviceGetPowerUsage").ok()?,
            temperature: symbol(library, c"nvmlDeviceGetTemperature").ok()?,
        };
        (init() == 0 && find(address.as_ptr(), &mut card.device) == 0).then_some(card)
    }
}

pub(crate) fn sensors(pdev: &str) -> Option<Sensors> {
    static CARD: OnceLock<Option<Card>> = OnceLock::new();
    let card = CARD.get_or_init(|| card(pdev)).as_ref()?;
    let read = |ask: &dyn Fn(*mut c_uint) -> c_int| {
        let mut value = 0;
        (ask(&mut value) == 0).then_some(u64::from(value))
    };
    let mut load = Load::default();
    // SAFETY: the library's functions on its own handle, each writing one value.
    unsafe {
        Some(Sensors {
            busy: ((card.load)(card.device, &mut load) == 0).then_some(u64::from(load.card)),
            // NVML_CLOCK_GRAPHICS and NVML_TEMPERATURE_GPU are 0.
            mhz: read(&|to| (card.clock)(card.device, 0, to)),
            microwatts: read(&|to| (card.power)(card.device, to)).map(|mw| mw * 1000),
            celsius: read(&|to| (card.temperature)(card.device, 0, to)),
        })
    }
}
