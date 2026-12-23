//! Contain a supported Windows shader-compiler exception at the driver call.

use std::ffi::c_void;
use std::sync::OnceLock;

use windows::Win32::Foundation::E_POINTER;
use windows::Win32::Graphics::Direct3D12::ID3D12PipelineState;
use windows::core::{Error, GUID, HRESULT, Interface, Result};

pub(super) const DRIVER_FAULT: HRESULT = HRESULT(0xa0041c01_u32 as i32);

#[repr(u32)]
#[derive(Debug)]
pub(super) enum Operation {
    Graphics = 0,
    Compute = 1,
    Stream = 2,
}

unsafe extern "C" {
    fn larp_create_pso_guarded(
        device: *mut c_void,
        operation: u32,
        desc: *const c_void,
        iid: *const GUID,
        state: *mut *mut c_void,
        fault: *mut u32,
    ) -> HRESULT;
}

fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        let setting = std::env::var("LARP_COMPILER_GUARD").unwrap_or_default();
        let enabled = cfg!(target_env = "msvc")
            && !crate::host::on_wine()
            && match setting.trim().to_ascii_lowercase().as_str() {
                "0" | "false" | "off" | "no" => false,
                "1" | "true" | "on" | "yes" => true,
                _ => crate::host::host().is_some_and(|host| host.is_amd()),
            };
        tracing::info!(enabled, "host pipelines: Windows driver exception guard");
        enabled
    })
}

/// The caller must provide the matching D3D12 interface and a live descriptor
/// for the operation. Its borrowed pointers must remain valid for the call.
pub(super) unsafe fn create<D>(
    operation: Operation,
    device: &impl Interface,
    desc: &D,
    unguarded: impl FnOnce() -> Result<ID3D12PipelineState>,
) -> Result<ID3D12PipelineState> {
    if !enabled() {
        return unguarded();
    }
    let mut state = std::ptr::null_mut();
    let mut fault = 0;
    // SAFETY: the caller pairs the COM interface with the descriptor type.
    let result = unsafe {
        larp_create_pso_guarded(
            device.as_raw(),
            operation as u32,
            std::ptr::from_ref(desc).cast(),
            &ID3D12PipelineState::IID,
            &mut state,
            &mut fault,
        )
    };
    if fault != 0 {
        tracing::error!(exception = format_args!("{fault:#010x}"), "host pipelines: driver exception caught");
        return Err(Error::from(DRIVER_FAULT));
    }
    result.ok()?;
    if state.is_null() {
        return Err(Error::from(E_POINTER));
    }
    // SAFETY: success transfers an owned ID3D12PipelineState reference.
    Ok(unsafe { ID3D12PipelineState::from_raw(state) })
}

#[cfg(all(test, target_env = "msvc"))]
#[test]
fn native_handler_catches_a_test_exception() {
    unsafe extern "C" {
        fn larp_test_pso_guard() -> u32;
    }
    assert_eq!(unsafe { larp_test_pso_guard() }, 0xc000001d);
}
