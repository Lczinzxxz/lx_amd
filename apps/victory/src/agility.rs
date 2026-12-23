use std::ffi::c_char;

#[repr(transparent)]
pub struct SdkPath(*const c_char);

// SAFETY: the exported pointer is immutable and points to a static C string.
unsafe impl Sync for SdkPath {}

#[unsafe(no_mangle)]
#[used]
pub static D3D12SDKVersion: u32 = 620;

#[unsafe(no_mangle)]
#[used]
pub static D3D12SDKPath: SdkPath = SdkPath(c".\\D3D12\\".as_ptr());
