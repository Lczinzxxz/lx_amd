use std::ffi::c_void;
use std::path::Path;

pub(in crate::vk) const FRAME_GENERATION: usize = 0;
pub(in crate::vk) const SUPER_RESOLUTION: usize = 1;

/// Windows' driver brings NVML itself.
pub(in crate::vk) fn answer<const WHOSE: usize>(_library: *mut c_void, _stand_in: &Path) -> Result<(), String> {
    Ok(())
}
