use pengvin_mod::{HostApi, ModCallbacks};

unsafe extern "C" {
    fn lx_pengvin_entry(host: *const HostApi, callbacks: *mut ModCallbacks) -> bool;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pengvin_mod_entry(host: *const HostApi, callbacks: *mut ModCallbacks) -> bool {
    // SAFETY: the loader supplies the ABI arguments, which the native entry validates.
    unsafe { lx_pengvin_entry(host, callbacks) }
}
