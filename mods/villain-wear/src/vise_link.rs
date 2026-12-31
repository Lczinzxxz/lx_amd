//! PengVIn backend of the script-thread host (`crate::script_host`).
//!
//! Registers a per-script-thread observer via `host.memory_ext().register_script_observer(...)`
//! rather than patching `SCRIPT_INTERPRET` directly (which `pengvin-loader::script_hook` owns),
//! and invokes natives directly through `host.natives().invoke(...)` using the host's live native
//! table (no external `profiles/natives.1.0.2.1.json` required).

use std::sync::atomic::{AtomicU64, Ordering::*};

pub(crate) use crate::script_host::{attached, configure_skip, current_thread, cutscene_playing, save_loading, MAX_ARGS, MAX_RETURNS};

static OBSERVER_HANDLE: AtomicU64 = AtomicU64::new(0);

fn title_tls_block(_thread: usize) -> Option<usize> {
    let block = crate::host()?.memory().title_tls_block();
    (block >= 0x1_0000).then_some(block)
}

/// Per-script-thread observer callback registered with `host.memory_ext().register_script_observer`.
/// Returns `true` when Villain Wear still needs to observe additional script threads this frame,
/// and `false` once Villain Wear has ticked this frame (or is inactive).
unsafe extern "C" fn on_script_thread(_user: usize, thread: usize, frame: u32) -> bool {
    std::panic::catch_unwind(|| crate::script_host::step(thread, frame, title_tls_block)).unwrap_or(false)
}

pub fn install_native_host(game: usize) {
    let Some(host) = crate::host() else {
        crate::log("vise_link: host unavailable; script observer stays off");
        return;
    };
    crate::script_host::set_base(game);
    match unsafe { host.memory_ext().register_script_observer(on_script_thread, 0) } {
        Some(handle) => {
            OBSERVER_HANDLE.store(handle, Release);
            crate::script_host::set_attached(true);
            crate::log(&format!(
                "vise_link: PengVIn ABI script observer active (handle={handle}, live host natives)"
            ));
            crate::preview_copy::note("vise_attached", "pengvin_abi_observer");
        }
        None => {
            crate::log("vise_link: register_script_observer failed; script host stays off");
        }
    }
}

pub fn shutdown() {
    crate::script_host::set_attached(false);
    let handle = OBSERVER_HANDLE.swap(0, AcqRel);
    if handle != 0 {
        if let Some(host) = crate::host() {
            host.memory_ext().unregister_script_observer(handle);
        }
    }
}

pub fn invoke(hash: u64, args: &[u64]) -> Option<[u64; MAX_RETURNS]> {
    if !attached() || args.len() > MAX_ARGS {
        return None;
    }
    let host = crate::host()?;
    let mut ret = [0u64; MAX_RETURNS];
    let ok = unsafe { host.natives().invoke(hash, args, &mut ret) };
    ok.then_some(ret)
}

pub fn resolve(name: &str) -> Option<u64> {
    crate::host()?.natives().resolve(name)
}
