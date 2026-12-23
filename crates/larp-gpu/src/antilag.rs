//! Radeon Anti-Lag 2 through AMD's D3D12 SDK interface.
//! Adapted from Clancy 2.0.0 (GPL-3.0-or-later) for LX's frame pacers.

use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};
use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows::core::{GUID, HRESULT, Interface, s};

const IID: GUID = GUID::from_u128(0x44085fbe_e839_40c5_bf38_0ebc5ab4d0a6);
const MODE_ON: u32 = 1;
const MODE_OFF: u32 = 2;

#[repr(C)]
struct Update {
    size: u32,
    version: u32,
    mode: u32,
    control: *const u8,
    control_len: u32,
    max_fps: u32,
}

const _: () = assert!(std::mem::size_of::<Update>() == 32);

#[repr(C)]
struct Vtable {
    query_interface: usize,
    add_ref: usize,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    update: unsafe extern "system" fn(*mut c_void, *mut Update) -> HRESULT,
}

struct Driver(*mut c_void);

// SAFETY: all access to the SDK interface is serialized by STATE.
unsafe impl Send for Driver {}

impl Driver {
    fn open(device: &ID3D12Device) -> Result<Self, String> {
        type Create = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;
        // SAFETY: only inspect the D3D12 driver loaded for the Radeon.
        let module = unsafe { GetModuleHandleA(s!("amdxc64.dll")) }.map_err(|error| error.to_string())?;
        // SAFETY: the handle is live while the D3D12 device is in use.
        let factory = unsafe { GetProcAddress(module, s!("AmdExtD3DCreateInterface")) }
            .ok_or_else(|| "the Radeon driver has no Anti-Lag 2 factory".to_owned())?;
        // SAFETY: the factory signature and interface ID are from AMD's SDK. The out pointer is local.
        let create: Create = unsafe { std::mem::transmute(factory) };
        let mut out = std::ptr::null_mut();
        let result = unsafe { create(device.as_raw(), &IID, &mut out) };
        result.ok().map_err(|error| error.to_string())?;
        if out.is_null() {
            return Err("the Radeon driver returned no Anti-Lag 2 interface".to_owned());
        }
        Ok(Self(out))
    }

    fn update(&self, active: bool) -> windows::core::Result<()> {
        let mut input = Update {
            size: std::mem::size_of::<Update>() as u32,
            version: 1,
            mode: if active { MODE_ON } else { MODE_OFF },
            control: std::ptr::null(),
            control_len: 0,
            max_fps: 0,
        };
        // SAFETY: the driver returned one live interface reference. Update owns no input data.
        unsafe { ((*self.0.cast::<*const Vtable>().read()).update)(self.0, &mut input) }.ok()
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        // SAFETY: release the reference the driver gave us once.
        unsafe { ((*self.0.cast::<*const Vtable>().read()).release)(self.0) };
    }
}

struct State {
    driver: Option<Driver>,
    active: bool,
    unavailable: bool,
}

static STATE: Mutex<State> = Mutex::new(State { driver: None, active: false, unavailable: false });

/// Run before the game tick reads input. An enabled frame generator already paces the queue.
pub fn tick_start() {
    static WANTED: OnceLock<bool> = OnceLock::new();
    if !*WANTED.get_or_init(|| std::env::var("LARP_ANTILAG2").is_ok_and(|v| v.trim() == "1")) {
        return;
    }
    let may_run = crate::dlssfg::asked_count() == 0 && !crate::xefg::takes_over();
    let mut state = STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if state.unavailable || (!may_run && !state.active) {
        return;
    }
    if state.driver.is_none() {
        let Some(host) = crate::host::host() else { return };
        if !host.is_amd() {
            state.unavailable = true;
            return;
        }
        match Driver::open(&host.device) {
            Ok(driver) => state.driver = Some(driver),
            Err(reason) => {
                tracing::warn!(%reason, "Anti-Lag 2 unavailable");
                state.unavailable = true;
                return;
            }
        }
    }
    let Some(driver) = &state.driver else { return };
    if let Err(error) = driver.update(may_run) {
        tracing::warn!(%error, "Anti-Lag 2 disabled by the driver");
        state.driver = None;
        state.active = false;
        state.unavailable = true;
    } else if state.active != may_run {
        state.active = may_run;
        tracing::info!(active = may_run, "Anti-Lag 2 state");
    }
}
